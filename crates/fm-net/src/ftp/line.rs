//! One connection for the commands of FTP, and those for the data beside it.

use std::io;
use std::sync::Arc;
use std::time::Instant;

use bytes::{Buf, BytesMut};
use fm_core::{Cause, VPath, VfsError, VfsErrorKind, tune};
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::runtime::reach;
use crate::tls::Trusted;

/// The longest answer. Some servers send a page of welcome.
const ANSWER: usize = 256 << 10;

pub(super) trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// How to turn a connection into one with TLS.
#[derive(Clone)]
pub(super) struct Tls {
    pub trusted: Arc<Trusted>,
    /// The same for all connections, because some servers only take the session of the first one
    /// for the data.
    pub config: Arc<ClientConfig>,
}

impl Tls {
    async fn wrap(&self, host: &str, stream: TcpStream) -> Result<Box<dyn Stream>, VfsError> {
        let name = ServerName::try_from(host.to_owned());
        let name = name.map_err(|_| Cause::NameNotFound.error(VfsErrorKind::Offline))?;
        let connector = TlsConnector::from(Arc::clone(&self.config));
        match connector.connect(name, stream).await {
            Ok(stream) => Ok(Box::new(stream)),
            Err(error) => {
                tracing::debug!(%error, "no secure connection for FTP");
                if let Some(question) = self.trusted.question() {
                    return Err(question.into());
                }
                Err(Cause::Tls.error(VfsErrorKind::Protocol))
            }
        }
    }
}

pub(super) struct Reply {
    pub code: u16,
    /// Without the codes.
    pub text: String,
}

impl Reply {
    pub fn is_good(&self) -> bool {
        (200..300).contains(&self.code)
    }

    /// What a refusal means for a file.
    pub fn error(&self) -> VfsError {
        let text = self.text.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        tracing::debug!(code = self.code, "FTP refuses");
        match self.code {
            // vsftpd names the setting that it is about.
            522 => Cause::Said(self.text.clone()).error(VfsErrorKind::Protocol),
            421 => VfsErrorKind::Busy.into(),
            425 | 426 => VfsErrorKind::ConnectionLost.into(),
            450 => VfsErrorKind::Busy.into(),
            452 | 552 => VfsErrorKind::NoSpace.into(),
            530 | 532 => VfsErrorKind::PermissionDenied.into(),
            500 | 502 | 504 => VfsErrorKind::Unsupported.into(),
            553 if has(&["name"]) => VfsErrorKind::NameNotAllowed.into(),
            _ if has(&["exists"]) => VfsErrorKind::AlreadyExists.into(),
            _ if has(&[
                "no such",
                "not found",
                "not exist",
                "cannot find",
                "can't find",
            ]) =>
            {
                VfsErrorKind::NotFound.into()
            }
            _ if has(&[
                "permission",
                "denied",
                "not allowed",
                "privilege",
                "read-only",
            ]) =>
            {
                VfsErrorKind::PermissionDenied.into()
            }
            550 | 553 if self.text.trim().is_empty() => VfsErrorKind::NotFound.into(),
            _ => Cause::Said(self.text.clone()).error(VfsErrorKind::Other),
        }
    }
}

fn lost(error: &io::Error) -> VfsError {
    tracing::debug!(%error, "a connection for FTP is lost");
    VfsErrorKind::ConnectionLost.into()
}

/// A file that is on its way.
pub(super) struct Open {
    pub path: VPath,
    /// The next byte.
    pub at: u64,
    pub size: u64,
    pub stream: Box<dyn Stream>,
}

pub(super) struct Line {
    stream: Box<dyn Stream>,
    inbox: BytesMut,
    host: String,
    /// For the data, set after the login.
    tls: Option<Tls>,
    /// The server knows `EPSV`.
    is_extended: bool,
    pub open: Option<Open>,
    pub used: Instant,
}

impl Line {
    /// Connects, up to the login. With `tls` nothing goes out before the connection is secure.
    /// `is_direct` is for a port that has TLS from the first byte.
    pub async fn new(
        host: &str,
        port: u16,
        tls: Option<Tls>,
        is_direct: bool,
    ) -> Result<Self, VfsError> {
        let stream = reach(host, port).await?;
        let _ = stream.set_nodelay(true);
        let mut line = Self {
            stream: Box::new(tokio::io::empty()),
            inbox: BytesMut::new(),
            host: host.to_owned(),
            tls: None,
            is_extended: true,
            open: None,
            used: Instant::now(),
        };
        if let Some(tls) = tls.as_ref().filter(|_| is_direct) {
            line.stream = tls.wrap(host, stream).await?;
            line.greet().await?;
        } else if let Some(tls) = &tls {
            // The stream is needed again without its box, so the first words are read by hand.
            let mut plain = stream;
            read_reply(&mut plain, &mut line.inbox)
                .await
                .and_then(greeting)?;
            line.inbox.clear();
            plain
                .write_all(b"AUTH TLS\r\n")
                .await
                .map_err(|e| lost(&e))?;
            let reply = read_reply(&mut plain, &mut line.inbox).await?;
            if reply.code != 234 {
                return Err(Cause::NoFtps.error(VfsErrorKind::Protocol));
            }
            // Anything that came before the handshake could be from somebody else.
            line.inbox.clear();
            line.stream = tls.wrap(host, plain).await?;
        } else {
            line.stream = Box::new(stream);
            line.greet().await?;
        }
        line.tls = tls;
        Ok(line)
    }

    async fn greet(&mut self) -> Result<(), VfsError> {
        greeting(self.reply().await?)
    }

    pub async fn reply(&mut self) -> Result<Reply, VfsError> {
        read_reply(&mut self.stream, &mut self.inbox).await
    }

    /// Sends a command and waits for the answer. `rest` can be the name of a file.
    pub async fn ask(&mut self, command: &str, rest: &[u8]) -> Result<Reply, VfsError> {
        if rest.iter().any(|byte| matches!(byte, b'\r' | b'\n' | 0)) {
            return Err(VfsErrorKind::NameNotAllowed.into());
        }
        let mut text = command.as_bytes().to_vec();
        if !rest.is_empty() {
            text.push(b' ');
            text.extend_from_slice(rest);
        }
        text.extend_from_slice(b"\r\n");
        let sent = async {
            self.stream.write_all(&text).await?;
            self.stream.flush().await
        };
        sent.await.map_err(|error| lost(&error))?;
        self.reply().await
    }

    /// The same for an answer that has to be a yes.
    pub async fn order(&mut self, command: &str, rest: &[u8]) -> Result<Reply, VfsError> {
        let reply = self.ask(command, rest).await?;
        if reply.is_good() {
            Ok(reply)
        } else {
            Err(reply.error())
        }
    }

    /// Whether the data goes over TLS as well.
    pub fn is_secure(&self) -> bool {
        self.tls.is_some()
    }

    /// A second connection, which the next command fills or reads.
    async fn beside(&mut self) -> Result<TcpStream, VfsError> {
        if self.is_extended {
            let reply = self.ask("EPSV", b"").await?;
            let port = reply
                .text
                .split('|')
                .rev()
                .nth(1)
                .and_then(|p| p.parse().ok());
            if let Some(port) = port.filter(|_| reply.code == 229) {
                return reach(&self.host, port).await;
            }
            self.is_extended = false;
        }
        let reply = self.order("PASV", b"").await?;
        let from = reply.text.find(|c: char| c.is_ascii_digit());
        let numbers = &reply.text[from.unwrap_or(0)..];
        let end = numbers.find(|c: char| !c.is_ascii_digit() && c != ',' && c != ' ');
        let numbers = numbers[..end.unwrap_or(numbers.len())].split(',');
        let numbers: Vec<u16> = numbers.filter_map(|n| n.trim().parse().ok()).collect();
        let [.., high, low] = numbers[..] else {
            return Err(VfsErrorKind::Protocol.into());
        };
        // The address in the answer is often the one behind a router, so the known one counts.
        reach(&self.host, (high & 255) << 8 | low & 255).await
    }

    /// Starts a transfer from byte `at` on.
    pub async fn transfer(
        &mut self,
        command: &str,
        rest: &[u8],
        at: u64,
    ) -> Result<Box<dyn Stream>, VfsError> {
        let stream = self.beside().await?;
        if at > 0 {
            let reply = self.ask("REST", at.to_string().as_bytes()).await?;
            if reply.code != 350 {
                return Err(VfsErrorKind::Unsupported.into());
            }
        }
        let reply = self.ask(command, rest).await?;
        if !(100..200).contains(&reply.code) {
            return Err(reply.error());
        }
        match self.tls.clone() {
            Some(tls) => match tls.wrap(&self.host, stream).await {
                Ok(stream) => Ok(stream),
                // The server says why on the first connection.
                Err(error) => {
                    let wait = timeout(tune::CONNECT_SECONDS.seconds(), self.reply());
                    match wait.await {
                        Ok(Ok(reply)) if !reply.is_good() => Err(reply.error()),
                        _ => Err(error),
                    }
                }
            },
            None => Ok(Box::new(stream)),
        }
    }

    /// Ends a file that is not needed to its end. The connection is lost when that takes long.
    pub async fn close(&mut self) -> Result<(), VfsError> {
        let Some(open) = self.open.take() else {
            return Ok(());
        };
        drop(open);
        let reply = timeout(tune::CONNECT_SECONDS.seconds(), self.reply());
        reply.await.map_err(|_| VfsErrorKind::TimedOut)?.map(drop)
    }
}

fn greeting(reply: Reply) -> Result<(), VfsError> {
    match reply.code {
        220 => Ok(()),
        421 => Err(VfsErrorKind::Busy.into()),
        _ => Err(Cause::NotFtp.error(VfsErrorKind::Protocol)),
    }
}

/// An answer is one line, or several of which the last one begins with the same code and a space.
async fn read_reply(
    stream: &mut (impl AsyncRead + Unpin),
    inbox: &mut BytesMut,
) -> Result<Reply, VfsError> {
    let strange = || Cause::NotFtp.error(VfsErrorKind::Protocol);
    let mut code = None;
    let mut text = String::new();
    loop {
        while let Some(end) = inbox.iter().position(|byte| *byte == b'\n') {
            let line = String::from_utf8_lossy(&inbox[..end]).into_owned();
            inbox.advance(end + 1);
            let line = line.trim_end_matches('\r');
            let number = line.get(..3).and_then(|number| number.parse::<u16>().ok());
            let first = match code {
                Some(first) => first,
                None => number.ok_or_else(strange)?,
            };
            code = Some(first);
            let is_own = number == Some(first);
            let rest = if is_own {
                line.get(4..).unwrap_or("")
            } else {
                line
            };
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(rest.trim());
            if is_own && line.as_bytes().get(3) != Some(&b'-') {
                return Ok(Reply { code: first, text });
            }
        }
        if inbox.len() + text.len() > ANSWER {
            return Err(strange());
        }
        match stream.read_buf(inbox).await {
            Ok(0) => return Err(VfsErrorKind::ConnectionLost.into()),
            Ok(_) => {}
            Err(error) => return Err(lost(&error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_answer_can_have_several_lines() {
        let mut text = &b"211-Features:\r\n MLST type*;\r\n211-more\r\n211 End\r\n230 In\r\n"[..];
        let mut inbox = BytesMut::new();
        let reply = read_reply(&mut text, &mut inbox).await.unwrap();
        assert_eq!(
            (reply.code, &*reply.text),
            (211, "Features:\nMLST type*;\nmore\nEnd")
        );
        assert_eq!(read_reply(&mut text, &mut inbox).await.unwrap().code, 230);
        let mut other = &b"SSH-2.0-OpenSSH_9.9\r\n"[..];
        let error = read_reply(&mut other, &mut BytesMut::new()).await;
        let error = error.err().unwrap();
        assert!(matches!(Cause::of(&error), Some(Cause::NotFtp)));
    }
}

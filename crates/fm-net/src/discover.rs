//! Finds servers that announce themselves in the network (multicast DNS, RFC 6762 and 6763).
//!
//! One thread asks every now and then and reads the answers. Nothing is sent to a server itself.

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use fm_config::Protocol;
use socket2::{Domain, Socket, Type};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const PORT: u16 = 5353;
/// Questions after the start, and then again and again after the last one of these.
const ASK: [u64; 4] = [1, 2, 6, 20];
/// A server that has not answered for this long is gone. It is three questions.
const GONE: Duration = Duration::from_secs(65);
const LOOK: Duration = Duration::from_millis(200);
/// Nobody has more servers, and a broken device may send any number of names.
const MOST: usize = 200;

/// The kinds of services that FastMedia can open.
const KINDS: [(&str, Protocol); 8] = [
    ("_webdavs._tcp.local", Protocol::Webdavs),
    ("_webdav._tcp.local", Protocol::Webdav),
    ("_sftp-ssh._tcp.local", Protocol::Sftp),
    ("_copyparty._tcp.local", Protocol::Copyparty),
    ("_smb._tcp.local", Protocol::Smb),
    ("_ftp._tcp.local", Protocol::Ftp),
    // Printers and routers have these too, so they count only when they say what they are.
    ("_https._tcp.local", Protocol::Copypartys),
    ("_http._tcp.local", Protocol::Copyparty),
];

const PTR: u16 = 12;
const TXT: u16 = 16;
const A: u16 = 1;
const SRV: u16 = 33;

/// A server in the network.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Found {
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    /// Without a slash at either end.
    pub folder: String,
}

/// Looks for servers until it is dropped.
pub struct Finder(Arc<AtomicBool>);

impl Drop for Finder {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Finder {
    /// `tell` gets the whole list after each change, on another thread. With `listen` it also hears
    /// what servers tell everybody, for which some systems ask the user about the firewall. Without
    /// it only those are found that answer directly.
    pub fn start(listen: bool, tell: impl Fn(Vec<Found>) + Send + 'static) -> io::Result<Self> {
        let asking = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        asking.set_read_timeout(Some(LOOK))?;
        let listening = if listen {
            listening()
                .inspect_err(|error| tracing::debug!(%error, "cannot hear what servers announce"))
                .ok()
        } else {
            None
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        thread::Builder::new()
            .name("discover".into())
            .spawn(move || work(&asking, listening.as_ref(), &stopped, &tell))?;
        Ok(Self(stop))
    }
}

/// The port that all of these programs on one computer share.
fn listening() -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    socket.set_reuse_address(true)?;
    #[cfg(unix)]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    socket.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED)?;
    // The network that leads to the internet can be another one than the usual one for groups.
    if let Some(own) = own_address() {
        // It may be the same.
        let _ = socket.join_multicast_v4(&GROUP, &own);
    }
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// Sends nothing: this only looks up which way it would go.
fn own_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(own) => Some(*own.ip()),
        SocketAddr::V6(_) => None,
    }
}

fn work(
    asking: &UdpSocket,
    listening: Option<&UdpSocket>,
    stop: &AtomicBool,
    tell: &dyn Fn(Vec<Found>),
) {
    let to = SocketAddrV4::new(GROUP, PORT);
    // The bit asks for an answer to this address alone.
    let (direct, open) = (question(true), question(false));
    let mut network = Network::default();
    let mut shown = Vec::new();
    let (mut asked, mut next) = (0, Instant::now());
    let mut buffer = vec![0; 9000];
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= next {
            let wait = ASK.get(asked).or(ASK.last()).copied().unwrap_or(20);
            asked += 1;
            next = now + Duration::from_secs(wait);
            // Without a network there is nobody to ask.
            let _ = asking.send_to(&direct, to);
            if let Some(socket) = listening {
                let _ = socket.send_to(&open, to);
            }
        }
        if let Ok((len, _)) = asking.recv_from(&mut buffer) {
            network.hear(&buffer[..len], now);
        }
        while let Some(Ok((len, _))) = listening.map(|socket| socket.recv_from(&mut buffer)) {
            network.hear(&buffer[..len], now);
        }
        network.forget(now);
        let found = network.servers();
        if found != shown {
            shown.clone_from(&found);
            tell(found);
        }
    }
}

fn question(directly: bool) -> Vec<u8> {
    let mut bytes = vec![0, 0, 0, 0, 0, KINDS.len() as u8, 0, 0, 0, 0, 0, 0];
    for (kind, _) in KINDS {
        for part in kind.split('.') {
            bytes.push(part.len() as u8);
            bytes.extend_from_slice(part.as_bytes());
        }
        let class = if directly { 0x80 } else { 0 };
        bytes.extend([0, 0, PTR as u8, class, 1]);
    }
    bytes
}

/// What the answers have said so far. The names are in small letters, except the first ones.
#[derive(Default)]
struct Network {
    /// By the full name of the service.
    services: HashMap<String, Service>,
    addresses: HashMap<String, Ipv4Addr>,
}

struct Service {
    /// As its owner writes it.
    name: String,
    protocol: Protocol,
    /// Whether it says itself that it is a copyparty.
    is_plain_web: bool,
    target: Option<(String, u16)>,
    folder: String,
    heard: Instant,
}

impl Network {
    fn hear(&mut self, packet: &[u8], now: Instant) {
        let records = read(packet).unwrap_or_default();
        // Names first, because the others belong to them.
        for record in &records {
            let Data::Name(service) = &record.data else {
                continue;
            };
            let Some((kind, protocol)) = KINDS
                .iter()
                .find(|(kind, _)| record.name.eq_ignore_ascii_case(kind))
            else {
                continue;
            };
            let key = service.to_lowercase();
            let Some(name) = service.get(..service.len().saturating_sub(kind.len() + 1)) else {
                continue;
            };
            if record.is_end {
                self.services.remove(&key);
            } else if let Some(known) = self.services.get_mut(&key) {
                known.heard = now;
            } else if self.services.len() < MOST {
                let service = Service {
                    name: name.to_owned(),
                    protocol: *protocol,
                    is_plain_web: kind.starts_with("_http"),
                    target: None,
                    folder: String::new(),
                    heard: now,
                };
                self.services.insert(key, service);
            }
        }
        for record in records {
            let key = record.name.to_lowercase();
            match record.data {
                Data::Address(ip) if self.addresses.len() < 4 * MOST => {
                    self.addresses.insert(key, ip);
                }
                Data::Server(host, port) => {
                    if record.is_end {
                        self.services.remove(&key);
                    } else if let Some(service) = self.services.get_mut(&key) {
                        service.target = Some((host.to_lowercase(), port));
                        service.heard = now;
                    }
                }
                Data::Texts(texts) => {
                    if let Some(service) = self.services.get_mut(&key) {
                        let path = texts.iter().find_map(|text| text.strip_prefix("path="));
                        let path = path.unwrap_or_default().trim_matches('/');
                        path.clone_into(&mut service.folder);
                    }
                }
                _ => {}
            }
        }
    }

    fn forget(&mut self, now: Instant) {
        self.services
            .retain(|_, service| now.duration_since(service.heard) < GONE);
    }

    /// Each server once, sorted by name.
    fn servers(&self) -> Vec<Found> {
        let mut all: Vec<(usize, Found)> = Vec::new();
        for service in self.services.values() {
            let Some((target, port)) = &service.target else {
                continue;
            };
            // copyparty names its services after itself: `nas-c-webdav`.
            let (name, is_party) = match service.name.split_once("-c-") {
                Some((name, _)) => (name, true),
                None => (&*service.name, false),
            };
            if service.is_plain_web && !is_party {
                continue;
            }
            let protocol = match service.protocol {
                Protocol::Webdav if is_party => Protocol::Copyparty,
                Protocol::Webdavs if is_party => Protocol::Copypartys,
                protocol => protocol,
            };
            // The computers with Linux often cannot find a name that ends with `.local`.
            let address = self.addresses.get(target).map(Ipv4Addr::to_string);
            let host = match address {
                Some(address) if cfg!(target_os = "linux") => address,
                _ => target.trim_end_matches('.').to_owned(),
            };
            let rank = KINDS.iter().position(|(_, kind)| *kind == protocol);
            let found = Found {
                name: name.to_owned(),
                protocol,
                host,
                port: *port,
                folder: service.folder.clone(),
            };
            all.push((rank.unwrap_or_default(), found));
        }
        all.sort_by(|(a, one), (b, two)| {
            let key = |found: &Found| (found.name.to_lowercase(), found.host.clone(), found.port);
            key(one).cmp(&key(two)).then(a.cmp(b))
        });
        // One port can have several services.
        all.dedup_by(|(_, one), (_, two)| one.host == two.host && one.port == two.port);
        all.into_iter().map(|(_, found)| found).collect()
    }
}

struct Record {
    name: String,
    /// The service says goodbye.
    is_end: bool,
    data: Data,
}

enum Data {
    Name(String),
    Server(String, u16),
    Address(Ipv4Addr),
    Texts(Vec<String>),
}

/// The records of an answer. `None` when it is broken or a question.
fn read(packet: &[u8]) -> Option<Vec<Record>> {
    let number = |at: usize| Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]));
    if number(2)? & 0x8000 == 0 {
        return None;
    }
    let mut at = 12;
    for _ in 0..number(4)? {
        at = name(packet, at)?.1 + 4;
    }
    let count = usize::from(number(6)?) + usize::from(number(8)?) + usize::from(number(10)?);
    let mut records = Vec::new();
    for _ in 0..count {
        let (own, start) = name(packet, at)?;
        let kind = number(start)?;
        let is_end = number(start + 4)? == 0 && number(start + 6)? == 0;
        let from = start + 10;
        let data = packet.get(from..from + usize::from(number(start + 8)?))?;
        at = from + data.len();
        let data = match kind {
            PTR => Data::Name(name(packet, from)?.0),
            SRV => Data::Server(name(packet, from + 6)?.0, number(from + 4)?),
            A => {
                let octets: [u8; 4] = data.try_into().ok()?;
                Data::Address(octets.into())
            }
            TXT => {
                let mut texts = Vec::new();
                let mut rest = data;
                while let Some((len, more)) = rest.split_first() {
                    let text = more.get(..usize::from(*len))?;
                    texts.push(String::from_utf8_lossy(text).into_owned());
                    rest = &more[text.len()..];
                }
                Data::Texts(texts)
            }
            _ => continue,
        };
        records.push(Record {
            name: own,
            is_end,
            data,
        });
    }
    Some(records)
}

/// A name with dots, and where the bytes after it begin. A part of a name can stand elsewhere in the
/// packet.
fn name(packet: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    // A loop of links would never end.
    for _ in 0..128 {
        let len = usize::from(*packet.get(at)?);
        match len >> 6 {
            0 if len == 0 => return Some((name, end.unwrap_or(at + 1))),
            0 => {
                let part = packet.get(at + 1..at + 1 + len)?;
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(&String::from_utf8_lossy(part));
                at += 1 + len;
            }
            3 => {
                let low = usize::from(*packet.get(at + 1)?);
                end.get_or_insert(at + 2);
                at = (len & 0x3f) << 8 | low;
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(name: &str) -> Vec<u8> {
        let mut bytes = Vec::new();
        for part in name.split('.') {
            bytes.push(part.len() as u8);
            bytes.extend_from_slice(part.as_bytes());
        }
        bytes.push(0);
        bytes
    }

    fn answer(ttl: u8, records: &[(Vec<u8>, u16, Vec<u8>)]) -> Vec<u8> {
        let mut bytes = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
        for (name, kind, data) in records {
            bytes.extend_from_slice(name);
            bytes.extend([0, *kind as u8, 0, 1, 0, 0, 0, ttl, 0, data.len() as u8]);
            bytes.extend_from_slice(data);
        }
        bytes
    }

    #[test]
    fn a_service_comes_and_goes() {
        let service = "My nas-c-webdav._webdav._tcp.local";
        let server = [&[0, 0, 0, 0, 0x0f, 0x53][..], &written("nas.local")].concat();
        let records = |ttl| {
            // The second name is a link to the data of the first record.
            let from = 12 + written("_webdav._tcp.local").len() + 10;
            let link = vec![0xc0, from as u8];
            answer(
                ttl,
                &[
                    (written("_webdav._tcp.local"), PTR, written(service)),
                    (link.clone(), SRV, server.clone()),
                    (link, TXT, b"\x03u=u\x0dpath=/photos/".to_vec()),
                    (written("NAS.local"), A, vec![10, 0, 0, 5]),
                    (
                        written("_http._tcp.local"),
                        PTR,
                        written("Printer._http._tcp.local"),
                    ),
                    (written("Printer._http._tcp.local"), SRV, server.clone()),
                ],
            )
        };
        let mut network = Network::default();
        let now = Instant::now();
        network.hear(&records(120), now);
        let host = if cfg!(target_os = "linux") {
            "10.0.0.5"
        } else {
            "nas.local"
        };
        let nas = Found {
            name: "My nas".into(),
            protocol: Protocol::Copyparty,
            host: host.into(),
            port: 3923,
            folder: "photos".into(),
        };
        assert_eq!(network.servers(), std::slice::from_ref(&nas));
        network.hear(&records(0), now);
        assert_eq!(network.servers(), []);
        network.hear(&records(120), now);
        network.forget(now + Duration::from_secs(60));
        assert_eq!(network.servers(), [nas]);
        network.forget(now + Duration::from_secs(70));
        assert_eq!(network.servers(), []);
    }

    #[test]
    fn broken_packets_are_nothing() {
        let good = answer(9, &[(written("a.local"), PTR, written("b.local"))]);
        for len in 0..good.len() {
            assert!(read(&good[..len]).is_none(), "{len}");
        }
        assert!(read(&question(true)).is_none());
        // A name that links to itself.
        let mut packet = answer(9, &[]);
        packet[7] = 1;
        packet.extend([0xc0, 12, 0, 12, 0, 1, 0, 0, 0, 1, 0, 0]);
        assert!(read(&packet).is_none());
    }
}

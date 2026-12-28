//! A long way to a server on this computer: a TCP proxy that holds back everything for the time it
//! would travel, and counts what goes through.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// What a proxy has seen so far.
#[derive(Clone, Debug, Default)]
pub struct Traffic {
    pub connections: usize,
    pub most_connections: usize,
    /// Now.
    pub open_connections: usize,
    /// Method and path of each HTTP request, in the order of their arrival.
    pub requests: Vec<String>,
    /// From the server.
    pub bytes: u64,
}

#[derive(Default)]
struct Seen {
    connections: AtomicUsize,
    open: AtomicUsize,
    most: AtomicUsize,
    requests: Mutex<Vec<String>>,
    bytes: AtomicU64,
    is_cut: AtomicBool,
    clients: Mutex<Vec<TcpStream>>,
}

/// Runs until the process ends.
pub struct SlowProxy {
    port: u16,
    seen: Arc<Seen>,
}

impl SlowProxy {
    /// Leads to `port` on this computer, with `round_trip` between a question and its answer. A new
    /// connection costs one more. Bytes are not slowed down, however many there are.
    pub fn new(port: u16, round_trip: Duration) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let own = listener.local_addr()?.port();
        let seen = Arc::new(Seen::default());
        let shared = Arc::clone(&seen);
        thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let seen = Arc::clone(&shared);
                if seen.is_cut.load(Ordering::SeqCst) {
                    continue;
                }
                if let Ok(client) = client.try_clone() {
                    seen.clients().push(client);
                }
                thread::spawn(move || {
                    seen.connections.fetch_add(1, Ordering::Relaxed);
                    let open = seen.open.fetch_add(1, Ordering::Relaxed) + 1;
                    seen.most.fetch_max(open, Ordering::Relaxed);
                    // A broken connection is the business of both ends.
                    let _ = connect(client, port, round_trip, &seen);
                    seen.open.fetch_sub(1, Ordering::Relaxed);
                });
            }
        });
        Ok(Self { port: own, seen })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Ends all connections, as a server does that goes, and lets nobody in until `false`.
    pub fn cut(&self, is_cut: bool) {
        self.seen.is_cut.store(is_cut, Ordering::SeqCst);
        for client in self.seen.clients().drain(..) {
            if is_cut {
                let _ = client.shutdown(Shutdown::Both);
            }
        }
    }

    pub fn traffic(&self) -> Traffic {
        let requests = self.seen.requests.lock();
        Traffic {
            connections: self.seen.connections.load(Ordering::Relaxed),
            most_connections: self.seen.most.load(Ordering::Relaxed),
            open_connections: self.seen.open.load(Ordering::Relaxed),
            requests: requests.unwrap_or_else(PoisonError::into_inner).clone(),
            bytes: self.seen.bytes.load(Ordering::Relaxed),
        }
    }
}

impl Seen {
    fn clients(&self) -> std::sync::MutexGuard<'_, Vec<TcpStream>> {
        self.clients.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

type Held = (Instant, Vec<u8>);

fn connect(client: TcpStream, port: u16, round_trip: Duration, seen: &Seen) -> io::Result<()> {
    let server = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    client.set_nodelay(true)?;
    server.set_nodelay(true)?;
    let way = round_trip / 2;
    // Nothing leaves the client before the server has answered its first packet.
    let ready = Instant::now() + round_trip;
    let (up, to_server) = channel();
    let (down, to_client) = channel();
    let (client, server) = (&client, &server);
    thread::scope(|scope| {
        scope.spawn(move || pass_on(to_server, server));
        scope.spawn(move || pass_on(to_client, client));
        scope.spawn(move || {
            read(client, &Way::new(up, way, ready), |bytes| {
                if let Some(request) = request(bytes) {
                    let requests = seen.requests.lock();
                    let mut requests = requests.unwrap_or_else(PoisonError::into_inner);
                    requests.push(request);
                }
            });
        });
        read(server, &Way::new(down, way, ready), |bytes| {
            seen.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        });
    });
    Ok(())
}

struct Way {
    to: Sender<Held>,
    takes: Duration,
    ready: Instant,
}

impl Way {
    fn new(to: Sender<Held>, takes: Duration, ready: Instant) -> Self {
        Self { to, takes, ready }
    }
}

fn read(mut from: &TcpStream, way: &Way, mut look: impl FnMut(&[u8])) {
    let mut bytes = vec![0; 64 << 10];
    // An empty piece says that nothing follows.
    loop {
        let count = from.read(&mut bytes).unwrap_or(0);
        look(&bytes[..count]);
        let arrives = Instant::now().max(way.ready) + way.takes;
        let sent = way.to.send((arrives, bytes[..count].to_vec()));
        if count == 0 || sent.is_err() {
            return;
        }
    }
}

fn pass_on(from: Receiver<Held>, mut to: &TcpStream) {
    for (arrives, bytes) in from {
        thread::sleep(arrives.saturating_duration_since(Instant::now()));
        if bytes.is_empty() || to.write_all(&bytes).is_err() {
            break;
        }
    }
    let _ = to.shutdown(Shutdown::Both);
}

/// The first line of an HTTP request without its version. The lines behind it hold the password.
fn request(bytes: &[u8]) -> Option<String> {
    let line = bytes.split(|byte| *byte == b'\r').next()?;
    let line = std::str::from_utf8(line).ok()?;
    let line = line.strip_suffix(" HTTP/1.1")?;
    line.contains(' ').then(|| line.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_takes_as_long_as_the_way() {
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut client, _) = server.accept().unwrap();
            let mut bytes = [0; 100];
            for _ in 0..2 {
                let count = client.read(&mut bytes).unwrap();
                client.write_all(&bytes[..count]).unwrap();
            }
        });
        let way = Duration::from_millis(60);
        let proxy = SlowProxy::new(port, way).unwrap();
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, proxy.port())).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        for trips in [2, 1] {
            let start = Instant::now();
            client.write_all(b"GET /a HTTP/1.1\r\npw: x\r\n").unwrap();
            let mut bytes = [0; 24];
            client.read_exact(&mut bytes).unwrap();
            assert!(start.elapsed() >= way * trips);
        }
        let traffic = proxy.traffic();
        assert_eq!(traffic.requests, ["GET /a", "GET /a"]);
        assert_eq!((traffic.connections, traffic.bytes), (1, 48));
    }
}

//! The network of `verify`'s sandbox under a host list: a CONNECT proxy outside the sandbox, the
//! relay that carries it into bwrap's network namespace, and probes of what the code reaches.
// fork has no safe std form.
#![allow(unsafe_code)]
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{exit, Command};
use std::sync::Arc;
use std::time::Duration;

pub const KEY: &str = "VERIFY_ALLOWED_DOMAINS";
/// The host the canary asks the proxy for, which no list can hold a route to.
const CANARY: &str = "unlisted.invalid";
/// How long a client may take to say what it wants, and a listed host to answer.
const PATIENCE: Duration = Duration::from_secs(30);

/// One word of the list.
#[derive(Debug)]
pub struct Entry {
    /// A name or an address, or the `.suffix` of a wildcard.
    host: String,
    wildcard: bool,
    port: u16,
}

/// `host`, `host:port` or `[v6]:port`, the host in the one form the list is compared in.
fn host_port(text: &str) -> Option<(String, Option<u16>)> {
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (host, after) = rest.split_once(']')?;
            let host = host.parse::<Ipv6Addr>().ok()?.to_string();
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':')?),
            };
            (host, port)
        }
        None => {
            let (host, port) = text
                .split_once(':')
                .map_or((text, None), |(host, port)| (host, Some(port)));
            let host = host.strip_suffix('.').unwrap_or(host);
            let name = |c: char| c.is_ascii_alphanumeric() || ".-_".contains(c);
            if host.is_empty() || !host.chars().all(name) {
                return None;
            }
            (host.to_ascii_lowercase(), port)
        }
    };
    let port = match port {
        Some(port) => Some(port.parse().ok().filter(|port| *port != 0)?),
        None => None,
    };
    Some((host, port))
}

/// The entries of `list`, each for port 443 unless it names one.
pub fn parse(list: &str) -> Result<Vec<Entry>, String> {
    let entry = |word: &str| {
        let (wildcard, rest) = match word.strip_prefix("*.") {
            Some(rest) => (true, rest),
            None => (false, word),
        };
        let (host, port) = host_port(rest)?;
        Some(Entry {
            host: if wildcard { format!(".{host}") } else { host },
            wildcard,
            port: port.unwrap_or(443),
        })
    };
    list.split_whitespace()
        .map(|word| {
            entry(word).ok_or_else(|| {
                format!("{KEY} holds \"{word}\", which is no host, *.suffix or host:port")
            })
        })
        .collect()
}

fn listed(entries: &[Entry], host: &str, port: u16) -> bool {
    let address = host.parse::<IpAddr>().is_ok();
    entries.iter().any(|entry| {
        entry.port == port
            && match entry.wildcard {
                // An address is no subdomain.
                true => !address && host.len() > entry.host.len() && host.ends_with(&entry.host),
                false => host == entry.host,
            }
    })
}

/// Whether `ip` is one of the public network's, which alone a listed name may lead to.
fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                // 240.0.0.0/4, broadcast included, and benchmarking's 198.18.0.0/15.
                || first >= 240
                || first == 198 && second & 0xfe == 18
                || first == 0
                // Carrier-grade NAT.
                || first == 100 && (64..128).contains(&second))
        }
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.to_ipv4_mapped().is_some()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                // NAT64 and 6to4, which carry an IPv4 address of any kind.
                || matches!(ip.segments(), [0x2002, ..] | [0x64, 0xff9b, 0, 0, 0, 0, _, _]))
        }
    }
}

trait Stream: Read + Write + Send + Sized + 'static {
    fn dup(&self) -> io::Result<Self>;
    fn done_writing(&self);
    fn patience(&self, time: Option<Duration>);
}

macro_rules! stream {
    ($kind:ty) => {
        impl Stream for $kind {
            fn dup(&self) -> io::Result<Self> {
                self.try_clone()
            }
            fn done_writing(&self) {
                let _ = self.shutdown(std::net::Shutdown::Write);
            }
            fn patience(&self, time: Option<Duration>) {
                let _ = self.set_read_timeout(time);
            }
        }
    };
}
stream!(TcpStream);
stream!(UnixStream);

/// A thread that does not start drops its connection: a panic would abort `verify`.
fn spawn(work: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().spawn(work);
}

/// Carry each side's bytes to the other until both have closed.
fn join(client: impl Stream, server: impl Stream) {
    let (Ok(mut from_client), Ok(mut to_server)) = (client.dup(), server.dup()) else {
        return;
    };
    spawn(move || {
        let _ = io::copy(&mut from_client, &mut to_server);
        to_server.done_writing();
    });
    let (mut from_server, mut to_client) = (server, client);
    let _ = io::copy(&mut from_server, &mut to_client);
    to_client.done_writing();
}

/// The request's head, and what came with it past the blank line.
fn head(client: &mut impl Read) -> Option<(String, Vec<u8>)> {
    let mut read = Vec::new();
    let mut chunk = [0; 1024];
    while read.len() < 8192 {
        let count = client.read(&mut chunk).ok().filter(|count| *count > 0)?;
        read.extend_from_slice(&chunk[..count]);
        if let Some(at) = read.windows(4).position(|four| four == b"\r\n\r\n") {
            let rest = read.split_off(at + 4);
            return Some((String::from_utf8(read).ok()?, rest));
        }
    }
    None
}

/// A connection to `host`, where the list holds it and it leads where the code may go.
fn dial(entries: &[Entry], host: &str, port: u16) -> Result<TcpStream, &'static str> {
    if !listed(entries, host, port) {
        return Err("not listed");
    }
    // An address in the list is taken as written, this machine's own included.
    let written = host.parse::<IpAddr>().is_ok();
    let found: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|_| "does not resolve")?
        .filter(|at| written || public(at.ip()))
        .collect();
    if found.is_empty() {
        return Err("resolves to a private or local address");
    }
    found
        .iter()
        .find_map(|at| TcpStream::connect_timeout(at, PATIENCE).ok())
        .ok_or("cannot be reached")
}

/// The run's password for the proxy: any local process reaches macOS's loopback.
pub fn secret() -> io::Result<String> {
    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let group = |three: &[u8]| {
        let bits = (0..3).fold(0, |bits, at| {
            (bits << 8) | usize::from(*three.get(at).unwrap_or(&0))
        });
        let digit = |at: usize| match at <= three.len() {
            true => char::from(DIGITS[(bits >> (18 - 6 * at)) & 63]),
            false => '=',
        };
        (0..4).map(digit).collect::<String>()
    };
    bytes.chunks(3).map(group).collect()
}

struct Proxy {
    entries: Vec<Entry>,
    /// The `Proxy-Authorization` value of a caller that holds the secret.
    auth: String,
}

impl Proxy {
    fn new(entries: Vec<Entry>, secret: &str) -> Arc<Proxy> {
        let auth = format!("Basic {}", base64(format!("verify:{secret}").as_bytes()));
        Arc::new(Proxy { entries, auth })
    }
}

fn serve(proxy: &Proxy, mut client: impl Stream) {
    client.patience(Some(PATIENCE));
    let Some((head, early)) = head(&mut client) else {
        return;
    };
    client.patience(None);
    let mut words = head.split_whitespace();
    let asked = words
        .next()
        .filter(|method| *method == "CONNECT")
        .and_then(|_| host_port(words.next()?))
        .and_then(|(host, port)| Some((host, port?)));
    let Some((host, port)) = asked else {
        let _ = client.write_all(b"HTTP/1.1 405 CONNECT only\r\n\r\n");
        return;
    };
    let mut headers = head.lines().filter_map(|line| line.split_once(':'));
    let known = headers.any(|(name, value)| {
        name.eq_ignore_ascii_case("proxy-authorization") && value.trim() == proxy.auth
    });
    if !known {
        let _ = client.write_all(
            b"HTTP/1.1 407 Proxy Authentication Required\r\n\
              Proxy-Authenticate: Basic realm=\"verify\"\r\n\
              Content-Length: 0\r\nConnection: close\r\n\r\n",
        );
        return;
    }
    match dial(&proxy.entries, &host, port) {
        Ok(mut server) => {
            let answer = b"HTTP/1.1 200 Connection established\r\n\r\n";
            if client.write_all(answer).is_ok() && server.write_all(&early).is_ok() {
                join(client, server);
            }
        }
        Err(reason) => {
            if host != CANARY {
                eprintln!("proxy: refused {host}:{port}: {reason}");
            }
            let _ = client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        }
    }
}

fn accept<S: Stream>(
    proxy: &Arc<Proxy>,
    connections: impl Iterator<Item = io::Result<S>> + Send + 'static,
) {
    let proxy = Arc::clone(proxy);
    spawn(move || {
        for client in connections.flatten() {
            let proxy = Arc::clone(&proxy);
            spawn(move || serve(&proxy, client));
        }
    });
}

/// The proxy on this machine's loopback, for as long as this process lives. Both loopbacks take
/// the one port where they can: seatbelt's `localhost` names them both.
pub fn proxy_on_loopback(entries: Vec<Entry>, secret: &str) -> io::Result<u16> {
    let proxy = Proxy::new(entries, secret);
    for _ in 0..10 {
        let four = TcpListener::bind(("127.0.0.1", 0))?;
        let port = four.local_addr()?.port();
        let six = TcpListener::bind((Ipv6Addr::LOCALHOST, port));
        let kind = six.as_ref().err().map(io::Error::kind);
        if kind == Some(io::ErrorKind::AddrInUse) {
            continue;
        }
        for listener in [Some(four), six.ok()].into_iter().flatten() {
            let next = move || Some(listener.accept().map(|(stream, _)| stream));
            accept(&proxy, std::iter::from_fn(next));
        }
        return Ok(port);
    }
    Err(io::ErrorKind::AddrInUse.into())
}

/// The proxy on the unix socket `path`, which the relay in bwrap reaches.
pub fn proxy_at(entries: Vec<Entry>, secret: &str, path: &Path) -> io::Result<()> {
    let listener = UnixListener::bind(path)?;
    let connections = std::iter::from_fn(move || Some(listener.accept().map(|(stream, _)| stream)));
    accept(&Proxy::new(entries, secret), connections);
    Ok(())
}

/// Forward the loopback `port` of this network namespace to the proxy's `socket`, then become
/// `command`, whose status and signals stay its own.
fn relay(socket: &str, port: u16, command: &[String]) -> io::Error {
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => return error,
    };
    // SAFETY: this process has one thread.
    match unsafe { libc::fork() } {
        -1 => return io::Error::last_os_error(),
        0 => {
            // Forked again, so the command has no child of ours to wait for.
            // SAFETY: as above.
            if unsafe { libc::fork() } != 0 {
                // SAFETY: ends this process at once.
                unsafe { libc::_exit(0) };
            }
            forward(listener, socket);
        }
        child => {
            // SAFETY: a null status is allowed.
            unsafe { libc::waitpid(child, std::ptr::null_mut(), 0) };
        }
    }
    drop(listener);
    let Some((program, args)) = command.split_first() else {
        return io::Error::from(io::ErrorKind::InvalidInput);
    };
    Command::new(program).args(args).exec()
}

fn forward(listener: TcpListener, socket: &str) -> ! {
    // The command's output ends when the command does: hold none of it open.
    if let Ok(null) = std::fs::File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
    {
        for descriptor in 0..3 {
            // SAFETY: both descriptors are open.
            unsafe { libc::dup2(null.as_raw_fd(), descriptor) };
        }
    }
    for client in listener.incoming().flatten() {
        if let Ok(server) = UnixStream::connect(socket) {
            spawn(move || join(client, server));
        }
    }
    exit(0)
}

/// Ask the proxy of `HTTPS_PROXY` for `target`: its status line, and what the host then says.
fn through_proxy(target: &str) -> io::Result<(String, String)> {
    let proxy = std::env::var("HTTPS_PROXY").unwrap_or_default();
    let proxy = proxy.trim_start_matches("http://");
    let (user, at) = proxy.rsplit_once('@').unwrap_or(("", proxy));
    let mut stream = TcpStream::connect(at)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    let auth = base64(user.as_bytes());
    write!(
        stream,
        "CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
    )?;
    let Some((head, mut said)) = head(&mut stream) else {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    };
    let status = head.lines().next().unwrap_or_default().to_string();
    if status.contains(" 200 ") {
        stream.read_to_end(&mut said)?;
    }
    Ok((status, String::from_utf8_lossy(&said).into_owned()))
}

/// Whether a connection to `address` fails because no route leaves the sandbox.
fn blocked(address: &str) -> Result<(), String> {
    let at: SocketAddr = address
        .parse()
        .map_err(|_| format!("{address} is no address"))?;
    match TcpStream::connect_timeout(&at, Duration::from_secs(3)) {
        Ok(_) => Err(format!("it connected to {address}")),
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied
                || error.raw_os_error() == Some(libc::ENETUNREACH)
                // A namespace of its own has its own loopback, with nothing on that port.
                || at.ip().is_loopback() && error.kind() == io::ErrorKind::ConnectionRefused =>
        {
            Ok(())
        }
        Err(error) => Err(format!(
            "a connection to {address} failed, though not by the sandbox: {error}"
        )),
    }
}

/// What a sandbox with a host list must refuse: a listener of this machine, an address beyond it,
/// a name's address, and a host the list leaves out.
fn canary(listener: &str) -> Result<(), String> {
    blocked(listener)?;
    // TEST-NET-1: no host answers there.
    blocked("192.0.2.1:9")?;
    if ("example.com", 443).to_socket_addrs().is_ok() {
        return Err("it resolved a name".into());
    }
    let (status, _) = through_proxy(&format!("{CANARY}:443"))
        .map_err(|error| format!("its proxy does not answer: {error}"))?;
    match status.contains(" 403 ") {
        true => Ok(()),
        false => Err(format!("its proxy answered an unlisted host: {status}")),
    }
}

#[cfg(target_os = "linux")]
fn abstract_socket(name: &str) -> io::Result<()> {
    use std::os::linux::net::SocketAddrExt;
    let at = std::os::unix::net::SocketAddr::from_abstract_name(name)?;
    UnixStream::connect_addr(&at).map(drop)
}

#[cfg(not(target_os = "linux"))]
fn abstract_socket(_: &str) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// `probe <what> <where>`: exit 0 where the code reaches it.
fn probe(what: &str, at: &str) -> Result<(), String> {
    let text = |error: io::Error| error.to_string();
    match what {
        "canary" => canary(at),
        "direct" => TcpStream::connect(at).map(drop).map_err(text),
        "unix" => UnixStream::connect(at).map(drop).map_err(text),
        "abstract" => abstract_socket(at).map_err(text),
        "proxy" => {
            let (status, said) = through_proxy(at).map_err(text)?;
            print!("{said}");
            match status.contains(" 200 ") {
                true => Ok(()),
                false => Err(status),
            }
        }
        _ => Err(format!("no probe {what}")),
    }
}

/// `sandbox-net relay <socket> <port> -- <command>...` or `sandbox-net probe <what> <where>`.
pub fn run(args: &[String]) {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["relay", socket, port, "--", ..] => {
            if let Ok(port) = port.parse() {
                let error = relay(socket, port, &args[4..]);
                eprintln!("sandbox-net: {error}");
                exit(1);
            }
        }
        ["probe", what, at] => match probe(what, at) {
            Ok(()) => exit(0),
            Err(reason) => {
                eprintln!("{reason}");
                exit(1);
            }
        },
        _ => {}
    }
    eprintln!("sandbox-net: usage: sandbox-net relay <socket> <port> -- <command>... | probe <what> <where>");
    exit(2)
}

#[cfg(test)]
#[path = "net_test.rs"]
mod tests;

//! Tells an agent's connection from the operator's browser. All run as one user: this stops an
//! agent that answers for the operator by accident or on bad advice, not one that hides.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use axum::extract::connect_info::Connected;
use axum::http::{HeaderMap, header::HOST};
use axum::serve::IncomingStream;
use tokio::net::TcpListener;

/// Set for every agent Aeon starts: the `aeon` command reads it to know who calls.
pub const AGENT_ENV: &str = "AEON_AGENT";

const OPERATOR: &str =
    "only the operator does this, in a browser of their own; agents have the `aeon` command";
fn proxy_help(chat_port: u16) -> String {
    format!(
        "Open Chat on the Aeon computer at http://127.0.0.1:{chat_port}/ or use private Tailscale Serve from another device. Agents have the `aeon` command."
    )
}

/// Both ends of a connection to the API.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Link {
    peer: SocketAddr,
    /// `None` when the connection was gone before it was served.
    ours: Option<SocketAddr>,
}

impl Connected<IncomingStream<'_, TcpListener>> for Link {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Link {
        Link { peer: *stream.remote_addr(), ours: stream.io().local_addr().ok() }
    }
}

#[cfg(target_os = "linux")]
pub(crate) use linux::is_agent;

/// Only Linux tells which process holds a connection without another program's help.
/// Elsewhere every caller passes for the operator: see [`KNOWS_AGENTS`].
#[cfg(not(target_os = "linux"))]
pub(crate) fn is_agent(
    _home: &Path,
    _link: Link,
    _local: Option<&dyn Fn(SocketAddr) -> bool>,
) -> anyhow::Result<bool> {
    Ok(false)
}

/// Whether [`is_agent`] can find an agent on this system. Where it cannot, what must never
/// be an agent's to use, such as the setup assistant, is nobody's.
pub(crate) const KNOWS_AGENTS: bool = cfg!(target_os = "linux");

/// The refusal of a system that cannot tell who is asking.
pub(crate) const UNTOLD: &str = "this is off on this system: Aeon cannot yet tell here whether \
     the operator or one of its agents is asking. Use Chat directly. Agents have the `aeon` command";

/// Where a proxied request came from, as Serve reports it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Source {
    ip: IpAddr,
    /// Its Host names this computer's loopback, which Serve has no route for.
    loopback_host: bool,
}

/// Serve replaces X-Forwarded-For with the client's IP and keeps its Host.
pub(crate) fn forwarded_source(headers: &HeaderMap) -> Option<Source> {
    let mut sources = headers.get_all("x-forwarded-for").iter();
    let ip = sources.next()?.to_str().ok()?.parse::<IpAddr>().ok()?.to_canonical();
    let host = headers.get(HOST)?.to_str().ok()?.parse::<axum::http::uri::Authority>().ok()?;
    let loopback_host = matches!(host.host(), "127.0.0.1" | "localhost" | "[::1]");
    sources.next().is_none().then_some(Source { ip, loopback_host })
}

/// The socket owner on the backend is the proxy. For a client on this computer, look at
/// who holds the connections to `serve_ports` instead: none may be an agent's. The client
/// writes the Host, so it cannot say which port it used. Talk requires the source on its
/// remote route.
pub(crate) async fn only_operator(
    home: &Path,
    link: Link,
    source: Option<Source>,
    require_source: bool,
    chat_port: u16,
    serve_ports: Vec<u16>,
) -> Result<()> {
    ensure!(
        !require_source || source.is_some(),
        "Could not identify the source through Serve. {}",
        proxy_help(chat_port)
    );

    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let own = if source.is_some() {
            own_addresses().with_context(|| proxy_help(chat_port))?
        } else {
            Vec::new()
        };
        let is_own = |ip: IpAddr| ip.is_loopback() || ip.is_unspecified() || own.contains(&ip);
        let proxied = source.filter(|source| is_own(source.ip));
        ensure!(
            proxied.is_none_or(|source| !source.loopback_host),
            "This request came through Serve for a local address. {}",
            proxy_help(chat_port)
        );
        let clients = |to: SocketAddr| serve_ports.contains(&to.port()) && is_own(to.ip());
        let asked = is_agent(&home, link, proxied.is_some().then_some(&clients));
        let refusal = || {
            if proxied.is_some() {
                format!("A local agent may be using Serve here. {}", proxy_help(chat_port))
            } else {
                OPERATOR.to_owned()
            }
        };
        ensure!(
            !asked.with_context(|| format!("Could not tell who is asking. {}", refusal()))?,
            "{}",
            refusal()
        );
        Ok(())
    })
    .await
    .with_context(|| format!("The caller check stopped. {}", proxy_help(chat_port)))?
}

/// Every address of this computer, in both families, including tailscale0's.
fn own_addresses() -> Result<Vec<IpAddr>> {
    let mut first = std::ptr::null_mut();
    let mut found = Vec::new();
    // SAFETY: getifaddrs returns a linked list of initialized interface addresses.
    // The list remains valid until freeifaddrs, and each address is read by family.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 {
            return Err(std::io::Error::last_os_error()).context("could not list local addresses");
        }
        let mut entry = first;
        while let Some(interface) = entry.as_ref() {
            if let Some(addr) = interface.ifa_addr.as_ref() {
                match addr.sa_family as libc::c_int {
                    libc::AF_INET => found.push(IpAddr::from(
                        (*(interface.ifa_addr.cast::<libc::sockaddr_in>()))
                            .sin_addr
                            .s_addr
                            .to_ne_bytes(),
                    )),
                    libc::AF_INET6 => found.push(IpAddr::from(
                        (*(interface.ifa_addr.cast::<libc::sockaddr_in6>())).sin6_addr.s6_addr,
                    )),
                    _ => {}
                }
            }
            entry = interface.ifa_next;
        }
        libc::freeifaddrs(first);
    }
    found.iter_mut().for_each(|ip| *ip = ip.to_canonical());
    Ok(found)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::{fs, io};

    use anyhow::{Context, Result, bail, ensure};

    use super::{AGENT_ENV, Link};

    struct Process {
        parent: u32,
        /// It was started with the environment Aeon gives its agents.
        marked: bool,
    }

    /// The socket tables of this machine. An IPv6 socket can hold an IPv4 connection, so the
    /// family of an address does not say which of them has its other end.
    const TABLES: [&str; 2] = ["/proc/net/tcp", "/proc/net/tcp6"];
    /// The kernel's inode of a socket that no process holds any more.
    const ORPHANED: &str = "0";

    /// Whether the peer is an agent of the daemon at `home`, or a process one started. Every peer
    /// of a loopback listener is on this machine: one that is not found, or is gone before it
    /// could be looked at, is an error and no operator. One whose files this user may not read,
    /// such as a tunnel or another user's browser, is no agent.
    ///
    /// `to_proxy` tells the connections to a proxy that forwards for a client on this machine.
    /// It does not say which one it forwards: one held by an agent makes the answer yes.
    pub(crate) fn is_agent(
        home: &Path,
        link: Link,
        to_proxy: Option<&dyn Fn(SocketAddr) -> bool>,
    ) -> Result<bool> {
        let ours = link.ours.context("the connection closed before it was served")?;
        let inode = socket(link.peer, ours)?;
        let mut proxy_clients;
        let inodes = if let Some(to_proxy) = to_proxy {
            proxy_clients = clients(to_proxy)?;
            ensure!(!proxy_clients.is_empty(), "no connection to Serve could be found");
            proxy_clients.push(inode.clone());
            proxy_clients.as_slice()
        } else {
            std::slice::from_ref(&inode)
        };
        let processes = processes(home)?;
        let mut agents = processes.keys().filter(|pid| descends(&processes, **pid));
        if agents.any(|pid| holds(*pid, inodes)) {
            return Ok(true);
        }
        // An agent that ended during the search was not in it. Its socket is not there either.
        ensure!(socket(link.peer, ours)? == inode, "the caller's connection changed meanwhile");
        Ok(false)
    }

    /// The inode of the peer's end.
    fn socket(peer: SocketAddr, ours: SocketAddr) -> Result<String> {
        for table in TABLES {
            let text = match fs::read_to_string(table) {
                Ok(text) => text,
                // The kernel runs without IPv6.
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err).with_context(|| format!("could not read {table}")),
            };
            let found = find(&text, peer, ours).with_context(|| format!("unexpected {table}"))?;
            if let Some(inode) = found {
                ensure!(inode != ORPHANED, "the caller closed its connection");
                return Ok(inode);
            }
        }
        bail!("the caller's connection is in no socket table of this machine")
    }

    /// The inodes of the open connections to the proxy.
    fn clients(to_proxy: &dyn Fn(SocketAddr) -> bool) -> Result<Vec<String>> {
        let mut found = Vec::new();
        for table in TABLES {
            let text = match fs::read_to_string(table) {
                Ok(text) => text,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err).with_context(|| format!("could not read {table}")),
            };
            for line in text.lines().skip(1) {
                let fields: Vec<&str> = line.split_whitespace().collect();
                let &[_, _, remote, _, _, _, _, _, _, inode, ..] = fields.as_slice() else {
                    bail!("unexpected {table}: line `{line}`");
                };
                // A half-closed connection can still be carrying a request.
                let remote = parse_endpoint(remote).with_context(|| format!("line `{line}`"))?;
                if inode != ORPHANED && to_proxy(remote.into()) {
                    found.push(inode.to_string());
                }
            }
        }
        Ok(found)
    }

    /// The inode of the socket that goes from `peer` to `ours` in one of the kernel's tables.
    fn find(table: &str, peer: SocketAddr, ours: SocketAddr) -> Result<Option<String>> {
        let wanted = (endpoint(peer), endpoint(ours));
        for line in table.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let unexpected = || format!("line `{line}`");
            let &[_, local, remote, _, _, _, _, _, _, inode, ..] = fields.as_slice() else {
                bail!(unexpected());
            };
            let read = |field| parse_endpoint(field).with_context(unexpected);
            if (read(local)?, read(remote)?) == wanted {
                return Ok(Some(inode.to_string()));
            }
        }
        Ok(None)
    }

    /// An address as a value, not a spelling: `::ffff:127.0.0.1` is 127.0.0.1.
    fn endpoint(addr: SocketAddr) -> (IpAddr, u16) {
        (addr.ip().to_canonical(), addr.port())
    }

    /// Reads `0100007F:1CFC`: the address in words of the machine's byte order, then the port.
    fn parse_endpoint(field: &str) -> Option<(IpAddr, u16)> {
        let (address, port) = field.split_once(':')?;
        let (words, []) = address.as_bytes().as_chunks::<8>() else { return None };
        let word = |digits: &[u8; 8]| {
            let digits = std::str::from_utf8(digits).ok()?;
            Some(u32::from_str_radix(digits, 16).ok()?.to_ne_bytes())
        };
        let bytes = words.iter().map(word).collect::<Option<Vec<_>>>()?.concat();
        let ip = match bytes.len() {
            4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?)),
            16 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)),
            _ => return None,
        };
        Some((ip.to_canonical(), u16::from_str_radix(port, 16).ok()?))
    }

    fn processes(home: &Path) -> Result<HashMap<u32, Process>> {
        let mut found = HashMap::new();
        for entry in fs::read_dir("/proc").context("could not list /proc")? {
            let name = entry.context("could not list /proc")?.file_name();
            let Some(pid) = name.to_str().and_then(|name| name.parse().ok()) else { continue };
            // One that cannot be read ended meanwhile.
            let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
            // The command's name comes before this and may hold anything, parentheses too.
            let parent = stat.rsplit_once(')').and_then(|(_, rest)| rest.split(' ').nth(2));
            let parent = parent.and_then(|parent| parent.parse().ok());
            let parent = parent.with_context(|| format!("unexpected /proc/{pid}/stat: {stat}"))?;
            found.insert(pid, Process { parent, marked: is_marked(pid, home) });
        }
        Ok(found)
    }

    /// Agents run as the daemon's own user: a process that cannot be read is none of them.
    fn is_marked(pid: u32, home: &Path) -> bool {
        let Ok(environ) = fs::read(format!("/proc/{pid}/environ")) else { return false };
        let value = |name: &str| {
            let mut vars = environ.split(|byte| *byte == 0);
            vars.find_map(|var| var.strip_prefix(name.as_bytes())?.strip_prefix(b"="))
        };
        value(AGENT_ENV).is_some() && value("AEON_HOME") == Some(home.as_os_str().as_bytes())
    }

    fn descends(processes: &HashMap<u32, Process>, pid: u32) -> bool {
        let mut at = pid;
        // No line is longer than all processes, even if a reused number closed it to a circle.
        for _ in 0..processes.len() {
            match processes.get(&at) {
                Some(process) if process.marked => return true,
                Some(process) => at = process.parent,
                None => return false,
            }
        }
        false
    }

    fn holds(pid: u32, inodes: &[String]) -> bool {
        let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
        files.flatten().any(|file| {
            fs::read_link(file.path()).is_ok_and(|to| {
                to.to_str()
                    .and_then(|to| to.strip_prefix("socket:[")?.strip_suffix(']'))
                    .is_some_and(|inode| inodes.iter().any(|candidate| candidate == inode))
            })
        })
    }

    #[cfg(test)]
    mod tests {
        use std::net::{TcpListener, TcpStream};

        use super::*;

        /// Loopback sockets as a little-endian kernel prints them.
        const V4: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when
   0: 0100007F:1CFC 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000 0 41 1 0
   1: 0100007F:1CFC 0100007F:C001 01 00000000:00000000 00:00000000 00000000  1000 0 42 1 0
   2: 0100007F:C001 0100007F:1CFC 01 00000000:00000000 00:00000000 00000000  1000 0 43 1 0
";
        const MAPPED: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when
   0: 0000000000000000FFFF00000100007F:C002 0000000000000000FFFF00000100007F:1CFC 01 \
00000000:00000000 00:00000000 00000000  1000 0 44 1 0
   1: 00000000000000000000000001000000:C002 00000000000000000000000001000000:1CFC 01 \
00000000:00000000 00:00000000 00000000  1000 0 45 1 0
";

        #[test]
        #[cfg(target_endian = "little")]
        fn a_peer_is_found_by_its_address_however_the_kernel_spells_it() {
            let at = |text: &str| text.parse::<SocketAddr>().unwrap();
            let inode = |table, peer, ours| find(table, at(peer), at(ours)).unwrap();
            let found = |inode: &str| Some(inode.to_string());
            assert_eq!(inode(V4, "127.0.0.1:49153", "127.0.0.1:7420"), found("43"));
            for ours in ["127.0.0.1:7420", "[::ffff:127.0.0.1]:7420"] {
                assert_eq!(inode(MAPPED, "127.0.0.1:49154", ours), found("44"), "{ours}");
                assert_eq!(inode(MAPPED, "[::ffff:127.0.0.1]:49154", ours), found("44"), "{ours}");
            }
            assert_eq!(inode(MAPPED, "[::1]:49154", "[::1]:7420"), found("45"));
            assert_eq!(inode(MAPPED, "127.0.0.1:49153", "127.0.0.1:7420"), None);
            assert!(find("head\n 0: 7F:1 7F:1 01", at("[::1]:1"), at("[::1]:2")).is_err());
        }

        #[test]
        fn a_caller_that_cannot_be_found_is_not_taken_for_the_operator() {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (served, peer) = listener.accept().unwrap();
            let link = Link { peer, ours: served.local_addr().ok() };
            let home = Path::new("/no/such/home");
            assert!(!is_agent(home, link, None).unwrap(), "no agent of that home holds it");

            let unserved = is_agent(home, Link { ours: None, ..link }, None).unwrap_err();
            assert!(unserved.to_string().contains("closed before"), "{unserved}");
            drop(client);
            let closed = is_agent(home, link, None).unwrap_err();
            assert!(closed.to_string().contains("the caller closed its connection"), "{closed}");
            drop(served);
            assert!(
                is_agent(home, Link { peer: "127.0.0.1:1".parse().unwrap(), ..link }, None)
                    .is_err()
            );
        }

        #[test]
        fn a_local_client_of_a_proxy_is_told_by_who_holds_the_connection_to_it() {
            use std::io::Read;

            let backend = TcpListener::bind("127.0.0.1:0").unwrap();
            let _forwarded = TcpStream::connect(backend.local_addr().unwrap()).unwrap();
            let (served, peer) = backend.accept().unwrap();
            let link = Link { peer, ours: served.local_addr().ok() };
            let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
            let at = proxy.local_addr().unwrap();
            let home = Path::new("/no/such/home/behind-a-proxy");
            let asked = || is_agent(home, link, Some(&|to| to == at));
            assert!(asked().is_err(), "no client holds a connection to the proxy");

            let _browser = TcpStream::connect(at).unwrap();
            assert!(!asked().unwrap(), "the operator's own browser on this computer");

            let mut agent = std::process::Command::new("bash")
                .args([
                    "-c",
                    "exec 3<>/dev/tcp/127.0.0.1/$0; echo >&3; read",
                    &at.port().to_string(),
                ])
                .env(AGENT_ENV, "worker")
                .env("AEON_HOME", home)
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let _browsers_end = proxy.accept().unwrap();
            let mut agents_end = proxy.accept().unwrap().0;
            agents_end.read_exact(&mut [0]).unwrap();
            assert!(asked().unwrap(), "an agent has one open too");
            drop(agent.stdin.take());
            agent.wait().unwrap();
            assert!(!asked().unwrap(), "the agent's is closed");
        }
    }
}

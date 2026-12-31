//! Tells an agent's connection from the operator's browser. All run as one user: this stops an
//! agent that answers for the operator by accident or on bad advice, not one that hides.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use axum::extract::connect_info::Connected;
use axum::http::HeaderMap;
use axum::serve::IncomingStream;
use tokio::net::TcpListener;

/// Set for every agent Aeon starts: the `aeon` command reads it to know who calls.
pub const AGENT_ENV: &str = "AEON_AGENT";

const OPERATOR: &str =
    "only the operator does this, in a browser of their own; agents have the `aeon` command";
const PROXY: &str = "Open Aeon on the computer at its loopback address, or on another device \
    through private Tailscale Serve. Agents have the `aeon` command.";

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
pub(crate) fn is_agent(_home: &std::path::Path, _link: Link) -> anyhow::Result<bool> {
    Ok(false)
}

/// Whether [`is_agent`] can find an agent on this system. Where it cannot, what must never
/// be an agent's to use, such as the setup assistant, is nobody's.
pub(crate) const KNOWS_AGENTS: bool = cfg!(target_os = "linux");

/// The refusal of a system that cannot tell who is asking.
pub(crate) const UNTOLD: &str = "this is off on this system: Aeon cannot yet tell here whether \
     the operator or one of its agents is asking";

/// Serve replaces X-Forwarded-For with the client's IP.
pub(crate) fn forwarded_source(headers: &HeaderMap) -> Option<IpAddr> {
    let mut sources = headers.get_all("x-forwarded-for").iter();
    sources
        .next()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<IpAddr>().ok())
        .filter(|_| sources.next().is_none())
}

/// The socket owner on the backend is the proxy, so we cannot distinguish a
/// local browser from a local agent there. Send local callers to the loopback
/// address where we can tell. Talk requires the source on its remote route.
pub(crate) async fn only_operator(
    home: &Path,
    link: Link,
    source: Option<IpAddr>,
    require_source: bool,
) -> Result<()> {
    ensure!(!require_source || source.is_some(), "{PROXY}");

    let home = home.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if let Some(source) = source {
            ensure!(!local_address(source)?, "{PROXY}");
        }
        ensure!(!is_agent(&home, link).context("could not tell who is asking")?, "{OPERATOR}");
        Ok(())
    })
    .await
    .context("the check stopped")?
}

/// Include both address families and all local interfaces, including tailscale0.
fn local_address(source: IpAddr) -> Result<bool> {
    let source = source.to_canonical();
    if source.is_loopback() || source.is_unspecified() {
        return Ok(true);
    }
    let mut first = std::ptr::null_mut();
    // SAFETY: getifaddrs returns a linked list of initialized interface addresses.
    // The list remains valid until freeifaddrs, and each address is read by family.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 {
            return Err(std::io::Error::last_os_error()).context(PROXY);
        }
        let mut entry = first;
        let mut local = false;
        while let Some(interface) = entry.as_ref() {
            if let Some(addr) = interface.ifa_addr.as_ref() {
                let ip = match addr.sa_family as libc::c_int {
                    libc::AF_INET => Some(IpAddr::from(
                        (*(interface.ifa_addr.cast::<libc::sockaddr_in>()))
                            .sin_addr
                            .s_addr
                            .to_ne_bytes(),
                    )),
                    libc::AF_INET6 => Some(IpAddr::from(
                        (*(interface.ifa_addr.cast::<libc::sockaddr_in6>())).sin6_addr.s6_addr,
                    )),
                    _ => None,
                };
                if ip.is_some_and(|ip| ip.to_canonical() == source) {
                    local = true;
                    break;
                }
            }
            entry = interface.ifa_next;
        }
        libc::freeifaddrs(first);
        Ok(local)
    }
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
    pub(crate) fn is_agent(home: &Path, link: Link) -> Result<bool> {
        let ours = link.ours.context("the connection closed before it was served")?;
        let inode = socket(link.peer, ours)?;
        let processes = processes(home)?;
        let mut agents = processes.keys().filter(|pid| descends(&processes, **pid));
        if agents.any(|pid| holds(*pid, &inode)) {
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

    fn holds(pid: u32, inode: &str) -> bool {
        let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd")) else { return false };
        let socket = format!("socket:[{inode}]");
        files.flatten().any(|file| {
            fs::read_link(file.path()).is_ok_and(|to| to.as_os_str() == socket.as_str())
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
            assert!(!is_agent(home, link).unwrap(), "no agent of that home holds it");

            let unserved = is_agent(home, Link { ours: None, ..link }).unwrap_err();
            assert!(unserved.to_string().contains("closed before"), "{unserved}");
            drop(client);
            let closed = is_agent(home, link).unwrap_err();
            assert!(closed.to_string().contains("the caller closed its connection"), "{closed}");
            drop(served);
            assert!(is_agent(home, Link { peer: "127.0.0.1:1".parse().unwrap(), ..link }).is_err());
        }
    }
}

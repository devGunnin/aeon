//! Who is at the other end of a connection. The operator decides in a browser; agents have the
//! `aeon` command, which knows what each of them may do. All run as one user, so this keeps an
//! agent from answering for the operator by accident or on bad advice, not one that hides.

use std::net::SocketAddr;

use axum::extract::connect_info::Connected;
use axum::serve::IncomingStream;
use tokio::net::TcpListener;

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
#[cfg(not(target_os = "linux"))]
pub(crate) fn is_agent(_home: &std::path::Path, _link: Link) -> anyhow::Result<bool> {
    Ok(false)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs;
    use std::net::SocketAddr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::{Context, Result};

    use super::Link;
    use crate::orchestrator::AGENT_ENV;

    struct Process {
        parent: u32,
        /// It was started with the environment Aeon gives its agents.
        marked: bool,
    }

    /// Whether the peer is an agent of the daemon at `home`, or a process one started. A peer
    /// that cannot be told, such as a tunnel or another user's browser, is none.
    pub(crate) fn is_agent(home: &Path, link: Link) -> Result<bool> {
        let Some(ours) = link.ours else { return Ok(false) };
        let Some(inode) = socket(link.peer, ours)? else { return Ok(false) };
        let processes = processes(home)?;
        let mut agents = processes.keys().filter(|pid| descends(&processes, **pid));
        Ok(agents.any(|pid| holds(*pid, &inode)))
    }

    /// The inode of the peer's end, if it is on this machine.
    fn socket(peer: SocketAddr, ours: SocketAddr) -> Result<Option<String>> {
        let table = if peer.is_ipv4() { "/proc/net/tcp" } else { "/proc/net/tcp6" };
        let text = fs::read_to_string(table).with_context(|| format!("could not read {table}"))?;
        let (local, remote) = (kernel_form(peer), kernel_form(ours));
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let inode = fields.get(9).with_context(|| format!("unexpected {table}: {line}"))?;
            if (fields[1], fields[2]) == (local.as_str(), remote.as_str()) {
                return Ok(Some((*inode).to_string()));
            }
        }
        Ok(None)
    }

    /// An address as the kernel prints it: words in the machine's byte order, then the port.
    fn kernel_form(addr: SocketAddr) -> String {
        let bytes = match addr {
            SocketAddr::V4(addr) => addr.ip().octets().to_vec(),
            SocketAddr::V6(addr) => addr.ip().octets().to_vec(),
        };
        let (words, _) = bytes.as_chunks::<4>();
        let words = words.iter().map(|word| format!("{:08X}", u32::from_ne_bytes(*word)));
        format!("{}:{:04X}", words.collect::<String>(), addr.port())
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
        use super::kernel_form;

        #[test]
        #[cfg(target_endian = "little")]
        fn addresses_are_written_as_the_kernel_does() {
            assert_eq!(kernel_form("127.0.0.1:7420".parse().unwrap()), "0100007F:1CFC");
            let v6 = "00000000000000000000000001000000:0050";
            assert_eq!(kernel_form("[::1]:80".parse().unwrap()), v6);
        }
    }
}

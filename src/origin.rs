//! Exact HTTP origins allowed through a reverse proxy.

use std::net::{IpAddr, Ipv6Addr};

use anyhow::{Context, Result, ensure};

pub(crate) const SETTING: &str = "allow_origin";
/// Where a proxy serves agent files. Always another origin than the app's own.
pub(crate) const ASSET_SETTING: &str = "asset_origin";

#[derive(Debug, Clone)]
pub struct AllowedOrigin {
    scheme: String,
    authority: String,
}

impl AllowedOrigin {
    pub fn parse(value: &str) -> Result<Self> {
        let invalid = || format!("invalid origin `{value}`; expected http(s)://host[:port]");
        let (scheme, authority) = value.split_once("://").with_context(invalid)?;
        ensure!(matches!(scheme, "http" | "https"), "{}", invalid());
        let (host, suffix) = host_and_suffix(authority).with_context(invalid)?;
        let host_ok = match host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
            Some(v6) => v6.parse::<Ipv6Addr>().is_ok(),
            None => {
                !host.is_empty()
                    && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            }
        };
        ensure!(host_ok, "{}", invalid());
        ensure!(
            suffix.is_empty()
                || suffix.strip_prefix(':').is_some_and(|port| {
                    port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
                }),
            "{}",
            invalid()
        );
        Ok(Self { scheme: scheme.into(), authority: authority.into() })
    }

    pub(crate) fn parse_list(value: &str) -> Result<Vec<Self>> {
        let value = value.trim();
        if value.is_empty() {
            return Ok(Vec::new());
        }
        value.split(',').map(|origin| Self::parse(origin.trim())).collect()
    }

    pub(crate) fn matches_host(&self, authority: &str) -> bool {
        self.authority.eq_ignore_ascii_case(authority)
    }

    pub(crate) fn matches(&self, scheme: &str, authority: &str) -> bool {
        self.scheme == scheme && self.matches_host(authority)
    }

    /// Whether a browser would treat both as one origin.
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.scheme == other.scheme
            && is_same_host(self.host_name(), other.host_name())
            && self.port() == other.port()
    }

    pub(crate) fn port(&self) -> u16 {
        let default = if self.scheme == "https" { 443 } else { 80 };
        port_of(&self.authority).unwrap_or(default)
    }

    pub(crate) fn host_name(&self) -> &str {
        host_name(&self.authority)
    }

    pub(crate) fn websocket_source(&self) -> String {
        let scheme = if self.scheme == "https" { "wss" } else { "ws" };
        format!("{scheme}://{}", self.authority)
    }
}

impl std::fmt::Display for AllowedOrigin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}://{}", self.scheme, self.authority)
    }
}

/// True for a loopback host with an optional numeric port.
pub(crate) fn is_loopback_host(authority: &str) -> bool {
    let Some((host, suffix)) = host_and_suffix(authority) else { return false };
    let port_ok = suffix.is_empty()
        || suffix
            .strip_prefix(':')
            .is_some_and(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()));
    port_ok && matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

/// An address has more than one spelling, and a browser knows them all.
fn is_same_host(one: &str, other: &str) -> bool {
    let address = |host: &str| {
        let host = host.strip_prefix('[').and_then(|host| host.strip_suffix(']')).unwrap_or(host);
        host.parse::<IpAddr>().ok().map(|ip| ip.to_canonical())
    };
    match (address(one), address(other)) {
        (Some(one), Some(other)) => one == other,
        _ => one.eq_ignore_ascii_case(other),
    }
}

pub(crate) fn host_name(authority: &str) -> &str {
    host_and_suffix(authority).map_or(authority, |(host, _)| host)
}

pub(crate) fn port_of(authority: &str) -> Option<u16> {
    let (_, suffix) = host_and_suffix(authority)?;
    suffix.strip_prefix(':')?.parse().ok()
}

fn host_and_suffix(authority: &str) -> Option<(&str, &str)> {
    let end = if authority.starts_with('[') {
        authority.find(']')? + 1
    } else {
        authority.find(':').unwrap_or(authority.len())
    };
    Some(authority.split_at(end))
}

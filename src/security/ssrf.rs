use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use thiserror::Error;
use tokio::net::lookup_host;

#[derive(Debug, Error)]
pub enum SsrfError {
    #[error("empty broker host")]
    EmptyHost,
    #[error("invalid broker port")]
    InvalidPort,
    #[error("dns resolution failed")]
    DnsFailed,
    #[error("blocked destination ip range")]
    BlockedIpRange,
    #[error("port not permitted for loopback broker")]
    BlockedLocalPort,
}

#[derive(Clone, Debug)]
pub struct SsrfPolicy {
    pub allow_localhost: bool,
    pub allowed_local_ports: Vec<u16>,
}

impl SsrfPolicy {
    pub fn from_allow_localhost(allow_localhost: bool) -> Self {
        Self {
            allow_localhost,
            allowed_local_ports: vec![1883, 8883],
        }
    }
}

#[derive(Clone, Debug)]
pub struct VerifiedEndpoint {
    pub addr: SocketAddr,
    pub sni_host: String,
}

pub async fn verify_broker_endpoint(
    host: &str,
    port: u16,
    policy: &SsrfPolicy,
) -> Result<VerifiedEndpoint, SsrfError> {
    let clean_host = host.trim();
    if clean_host.is_empty() {
        return Err(SsrfError::EmptyHost);
    }
    if port == 0 {
        return Err(SsrfError::InvalidPort);
    }

    let addrs = lookup_host((clean_host, port))
        .await
        .map_err(|_| SsrfError::DnsFailed)?;

    let mut chosen: Option<SocketAddr> = None;
    for addr in addrs {
        validate_socket_addr(&addr, policy)?;
        if chosen.is_none() {
            chosen = Some(addr);
        }
    }

    match chosen {
        Some(addr) => Ok(VerifiedEndpoint {
            addr,
            sni_host: clean_host.to_owned(),
        }),
        None => Err(SsrfError::DnsFailed),
    }
}

pub fn validate_socket_addr(addr: &SocketAddr, policy: &SsrfPolicy) -> Result<(), SsrfError> {
    if is_always_blocked_ip(addr.ip()) {
        return Err(SsrfError::BlockedIpRange);
    }
    if addr.ip().is_loopback() {
        if !policy.allow_localhost {
            return Err(SsrfError::BlockedIpRange);
        }
        if !policy.allowed_local_ports.contains(&addr.port()) {
            return Err(SsrfError::BlockedLocalPort);
        }
    }
    Ok(())
}

pub fn is_always_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let oct = ip.octets();
    let is_cgnat_or_alibaba_meta = oct[0] == 100 && (oct[1] & 0b1100_0000) == 64;
    ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || is_cgnat_or_alibaba_meta
        || oct == [169, 254, 169, 254]
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }
    let seg0 = ip.segments()[0];
    let is_link_local = (seg0 & 0xffc0) == 0xfe80;
    ip.is_unspecified() || ip.is_multicast() || is_link_local
}

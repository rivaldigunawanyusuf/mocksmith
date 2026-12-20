//! SSRF guard for the drift verifier: scheme, port, DNS resolution, and IP range checks.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::redirect::Policy;
use thiserror::Error;
use url::Url;

#[derive(Debug, Error)]
pub enum TargetError {
    #[error("target URL is not valid: {0}")]
    InvalidUrl(String),
    #[error("target URL is not allowed: {0}")]
    Disallowed(String),
    #[error("target resolves to a blocked address: {0}")]
    BlockedAddress(String),
    #[error("target could not be resolved: {0}")]
    Resolve(String),
    #[error("HTTP client could not be built: {0}")]
    Client(String),
}

/// Validates the target URL shape and returns the parsed URL.
pub fn validate_target_url(raw: &str, allow_private_targets: bool) -> Result<Url, TargetError> {
    let url =
        Url::parse(raw.trim()).map_err(|_| TargetError::InvalidUrl("not a URL".to_owned()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(TargetError::Disallowed(
            "userinfo is not allowed in the target URL".to_owned(),
        ));
    }
    match url.scheme() {
        "https" => {}
        "http" if allow_private_targets => {}
        "http" => {
            return Err(TargetError::Disallowed(
                "only https targets are allowed".to_owned(),
            ));
        }
        other => {
            return Err(TargetError::Disallowed(format!(
                "scheme {other} is not allowed"
            )));
        }
    }
    if url.host_str().is_none() {
        return Err(TargetError::InvalidUrl("target URL has no host".to_owned()));
    }
    if let Some(port) = url.port()
        && !(port == 80 || port == 443 || port >= 1024)
    {
        return Err(TargetError::Disallowed(format!(
            "port {port} is not allowed"
        )));
    }
    Ok(url)
}

/// True when the address is in a private, loopback, link-local, reserved, or metadata range.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    let blocked: [([u8; 4], u32); 11] = [
        ([0, 0, 0, 0], 8),
        ([10, 0, 0, 0], 8),
        ([100, 64, 0, 0], 10),
        ([127, 0, 0, 0], 8),
        ([169, 254, 0, 0], 16),
        ([172, 16, 0, 0], 12),
        ([192, 0, 0, 0], 24),
        ([192, 168, 0, 0], 16),
        ([198, 18, 0, 0], 15),
        ([224, 0, 0, 0], 4),
        ([240, 0, 0, 0], 4),
    ];
    blocked
        .iter()
        .any(|(network, prefix)| in_v4_range(ip, *network, *prefix))
}

fn in_v4_range(ip: Ipv4Addr, network: [u8; 4], prefix: u32) -> bool {
    let ip_bits = u32::from(ip);
    let network_bits = u32::from(Ipv4Addr::from(network));
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    (ip_bits & mask) == (network_bits & mask)
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if ip == Ipv6Addr::UNSPECIFIED || ip == Ipv6Addr::LOCALHOST {
        return true;
    }
    let segments = ip.segments();
    if (segments[0] & 0xfe00) == 0xfc00 {
        return true; // fc00::/7 unique local
    }
    if (segments[0] & 0xffc0) == 0xfe80 {
        return true; // fe80::/10 link local
    }
    if (segments[0] & 0xff00) == 0xff00 {
        return true; // ff00::/8 multicast
    }
    if segments[0] == 0x2001 && segments[1] == 0x0db8 {
        return true; // 2001:db8::/32 documentation
    }
    // IPv4-mapped ::ffff:0:0/96
    if segments[0] == 0
        && segments[1] == 0
        && segments[2] == 0
        && segments[3] == 0
        && segments[4] == 0
        && segments[5] == 0xffff
    {
        let v4 = Ipv4Addr::new(
            (segments[6] >> 8) as u8,
            segments[6] as u8,
            (segments[7] >> 8) as u8,
            segments[7] as u8,
        );
        return is_blocked_v4(v4);
    }
    // NAT64 64:ff9b::/96
    if segments[0] == 0x0064
        && segments[1] == 0xff9b
        && segments[2] == 0
        && segments[3] == 0
        && segments[4] == 0
        && segments[5] == 0
    {
        let v4 = Ipv4Addr::new(
            (segments[6] >> 8) as u8,
            segments[6] as u8,
            (segments[7] >> 8) as u8,
            segments[7] as u8,
        );
        return is_blocked_v4(v4);
    }
    false
}

/// Resolves the host and rejects any blocked address unless private targets are allowed.
pub async fn resolve_target(
    url: &Url,
    allow_private_targets: bool,
) -> Result<Vec<SocketAddr>, TargetError> {
    let host = url
        .host_str()
        .ok_or_else(|| TargetError::InvalidUrl("target URL has no host".to_owned()))?;
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|error| TargetError::Resolve(error.to_string()))?
        .collect();
    if addrs.is_empty() {
        return Err(TargetError::Resolve(format!("no addresses for {host}")));
    }
    if !allow_private_targets {
        for addr in &addrs {
            if is_blocked_ip(addr.ip()) {
                return Err(TargetError::BlockedAddress(addr.ip().to_string()));
            }
        }
    }
    Ok(addrs)
}

/// Builds a client pinned to the vetted addresses, with redirects disabled and no proxy.
pub fn pinned_client(url: &Url, addrs: &[SocketAddr]) -> Result<reqwest::Client, TargetError> {
    let host = url
        .host_str()
        .ok_or_else(|| TargetError::InvalidUrl("target URL has no host".to_owned()))?;
    reqwest::Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .user_agent("mocksmith-drift/0.1")
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .resolve_to_addrs(host, addrs)
        .build()
        .map_err(|error| TargetError::Client(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_private_metadata_and_reserved_addresses() {
        for blocked in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.5",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "::",
            "::1",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
            "::ffff:169.254.169.254",
            "::ffff:127.0.0.1",
            "64:ff9b::a9fe:a9fe",
        ] {
            let ip: IpAddr = blocked.parse().expect("ip");
            assert!(is_blocked_ip(ip), "{blocked} should be blocked");
        }
    }

    #[test]
    fn allows_public_addresses() {
        for allowed in [
            "8.8.8.8",
            "1.1.1.1",
            "93.184.216.34",
            "172.32.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
        ] {
            let ip: IpAddr = allowed.parse().expect("ip");
            assert!(!is_blocked_ip(ip), "{allowed} should be allowed");
        }
    }

    #[test]
    fn validates_target_url_shape() {
        assert!(validate_target_url("https://api.example.com/v1", false).is_ok());
        assert!(validate_target_url("https://api.example.com:8443/v1", false).is_ok());
        assert!(validate_target_url("http://127.0.0.1:8080", false).is_err());
        assert!(validate_target_url("http://127.0.0.1:8080", true).is_ok());
        assert!(validate_target_url("https://user:pass@example.com", false).is_err());
        assert!(validate_target_url("https://example.com:22", false).is_err());
        assert!(validate_target_url("ftp://example.com", false).is_err());
        assert!(validate_target_url("not a url", false).is_err());
    }

    #[tokio::test]
    async fn resolve_rejects_metadata_ip_literal() {
        let url = validate_target_url("https://169.254.169.254/latest", false).expect("shape ok");
        let error = resolve_target(&url, false).await.expect_err("blocked");
        assert!(matches!(error, TargetError::BlockedAddress(_)));
        let url = validate_target_url("http://127.0.0.1:8080", true).expect("shape ok");
        let addrs = resolve_target(&url, true).await.expect("allowed");
        assert!(addrs.iter().any(|addr| addr.ip().is_loopback()));
    }
}

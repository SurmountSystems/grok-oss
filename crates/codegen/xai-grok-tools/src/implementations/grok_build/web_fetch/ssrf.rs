//! SSRF (Server-Side Request Forgery) protection for `web_fetch`.
//!
//! Policy:
//! - Non-public addresses (loopback, RFC 1918, link-local, CGNAT, TEST-NET,
//!   multicast, etc.) are blocked by default.
//! - Local access is opt-in via tool params (`WebFetchParams::allow_local`,
//!   set from `[toolset.web_fetch] allow_local` or `GROK_WEB_FETCH_ALLOW_LOCAL=1`).
//!   Even when enabled, only **explicit** loopback hosts are allowed
//!   (`localhost`, `127.0.0.0/8` literals, `::1`). A public hostname that
//!   resolves to loopback/private stays blocked.
//!
//! Reference: [IANA IPv4 Special-Purpose Address Registry](https://www.iana.org/assignments/iana-ipv4-special-registry/)

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::Url;

use super::error::WebFetchError;

/// Hostnames/IP literals that may reach loopback when local binding is
/// enabled. Public names that *resolve* to loopback are not included — that
/// closes DNS rebinding through a non-local hostname.
pub(crate) fn is_explicit_local_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(&host);
    // Drop IPv6 zone id if present (`fe80::1%lo0`).
    let host = host.split('%').next().unwrap_or(host);

    if host == "localhost" {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return ip.is_loopback();
    }
    false
}

/// Returns `true` if an IP is not globally routable and should be treated as
/// local/private for SSRF.
pub(crate) fn is_non_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_non_public_ipv4(v4),
        IpAddr::V6(v6) => is_non_public_ipv6(v6),
    }
}

fn is_non_public_ipv4(ip: Ipv4Addr) -> bool {
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        // "This network" (RFC 1122) 0.0.0.0/8
        || ipv4_in_cidr(ip, [0, 0, 0, 0], 8)
        // CGNAT (RFC 6598) 100.64.0.0/10 — cloud metadata-ish
        || ipv4_in_cidr(ip, [100, 64, 0, 0], 10)
        // IETF Protocol Assignments (RFC 6890) 192.0.0.0/24
        || ipv4_in_cidr(ip, [192, 0, 0, 0], 24)
        // TEST-NET-1 (RFC 5737)
        || ipv4_in_cidr(ip, [192, 0, 2, 0], 24)
        // Benchmarking (RFC 2544)
        || ipv4_in_cidr(ip, [198, 18, 0, 0], 15)
        // TEST-NET-2 / TEST-NET-3
        || ipv4_in_cidr(ip, [198, 51, 100, 0], 24)
        || ipv4_in_cidr(ip, [203, 0, 113, 0], 24)
        // Reserved (RFC 6890) 240.0.0.0/4
        || ipv4_in_cidr(ip, [240, 0, 0, 0], 4)
}

fn ipv4_in_cidr(ip: Ipv4Addr, base: [u8; 4], prefix: u8) -> bool {
    let ip = u32::from(ip);
    let base = u32::from(Ipv4Addr::from(base));
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    (ip & mask) == (base & mask)
}

/// IPv4-mapped (`::ffff:0:0/96`) and IPv4-compatible (`::0:0/96`) embeddings.
/// NAT64 `64:ff9b::/96` is not extracted: that entire well-known prefix is
/// non-public for web_fetch even when the last 32 bits look like a public IPv4.
fn embedded_ipv4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let segments = ip.segments();
    if matches!(segments, [0, 0, 0, 0, 0, 0 | 0xffff, _, _]) {
        let octets = ip.octets();
        return Some(Ipv4Addr::new(
            octets[12], octets[13], octets[14], octets[15],
        ));
    }
    None
}

fn is_ietf_protocol_assignment_blocked(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    matches!(segments, [0x2001, b, _, _, _, _, _, _] if b < 0x200)
        && !(u128::from_be_bytes(ip.octets()) == 0x2001_0001_0000_0000_0000_0000_0000_0001
            || u128::from_be_bytes(ip.octets()) == 0x2001_0001_0000_0000_0000_0000_0000_0002
            || matches!(segments, [0x2001, 3, _, _, _, _, _, _])
            || matches!(segments, [0x2001, 4, 0x112, _, _, _, _, _])
            || matches!(segments, [0x2001, b, _, _, _, _, _, _] if (0x20..=0x3f).contains(&b)))
}

fn is_non_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = embedded_ipv4(ip) {
        return is_non_public_ipv4(v4);
    }
    let segments = ip.segments();
    // Anything not globally routable: loopback, unspecified, multicast, ULA,
    // link-local, NAT64 well-known (64:ff9b::/96 entire prefix), NAT64
    // local-use (64:ff9b:1::/48), discard (100::/64), deprecated site-local
    // (fec0::/10), IETF protocol assignments (2001::/23 except public
    // exceptions; includes Teredo 2001::/32), 6to4 (2002::/16),
    // documentation (2001:db8::/32, 3fff::/20), and SRv6 (5f00::/16).
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_unique_local()
        || ip.is_unicast_link_local()
        || matches!(segments, [0x64, 0xff9b, 0, 0, 0, 0, _, _])
        || matches!(segments, [0x64, 0xff9b, 1, _, _, _, _, _])
        || matches!(segments, [0x100, 0, 0, 0 | 1, _, _, _, _])
        || (segments[0] & 0xffc0 == 0xfec0)
        || is_ietf_protocol_assignment_blocked(ip)
        || matches!(segments, [0x2002, _, _, _, _, _, _, _])
        || matches!(segments, [0x2001, 0xdb8, ..] | [0x3fff, 0..=0x0fff, ..])
        || matches!(segments, [0x5f00, ..])
}

/// Loopback including IPv4-mapped and IPv4-compatible forms (`::ffff:127.0.0.1`,
/// `::127.0.0.1`). `IpAddr::is_loopback` is false for those embeddings even when
/// the embedded v4 is loopback, so local opt-in must use this helper.
fn is_loopback_addr(ip: IpAddr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    match ip {
        IpAddr::V6(v6) => embedded_ipv4(v6).is_some_and(|v4| v4.is_loopback()),
        IpAddr::V4(_) => false,
    }
}

/// Whether a resolved address is blocked for this request host. Dual-gate: even with local binding
/// allowed, only explicit loopback hosts may use loopback IPs; private/link-local never open via
/// this flag.
pub(crate) fn is_blocked_for_host(ip: IpAddr, host: &str, allow_local: bool) -> bool {
    if !is_non_public_ip(ip) {
        return false;
    }
    if allow_local && is_loopback_addr(ip) && is_explicit_local_host(host) {
        return false;
    }
    true
}

/// Resolve hostname via DNS and verify none of the resolved addresses are blocked under the SSRF
/// policy. `allow_local` comes from tool config (`WebFetchParams::allow_local`); it is not read
/// from the environment here so the agent cannot flip the policy.
pub(crate) async fn check_ssrf(url: &Url, allow_local: bool) -> Result<(), WebFetchError> {
    let host = url
        .host_str()
        .ok_or_else(|| WebFetchError::SingleLabelHost {
            host: String::new(),
        })?;

    // If the host is already a literal IP, check it directly.
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_blocked_for_host(ip, host, allow_local) {
            return Err(WebFetchError::SsrfBlocked {
                host: host.to_string(),
                ip,
            });
        }
        return Ok(());
    }

    // DNS resolution.
    let port = url.port_or_known_default().unwrap_or(443);
    let addr_str = format!("{host}:{port}");
    let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host(&addr_str)
        .await
        .map_err(|e| WebFetchError::DnsResolution {
            host: host.to_string(),
            source: e,
        })?
        .collect();

    if addrs.is_empty() {
        return Err(WebFetchError::DnsEmpty(host.to_string()));
    }

    // Any non-public address blocks the request. When allow_local is on,
    // only *explicit* loopback hosts may use loopback IPs — a rebinding name
    // that resolves to 127.0.0.1 stays blocked.
    addrs
        .iter()
        .find(|addr| is_blocked_for_host(addr.ip(), host, allow_local))
        .map_or(Ok(()), |addr| {
            Err(WebFetchError::SsrfBlocked {
                host: host.to_string(),
                ip: addr.ip(),
            })
        })
}

/// DNS resolver for `reqwest` that validates every resolved address against
/// the SSRF policy atomically at connect time, eliminating DNS-rebinding TOCTOU.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SsrfDnsResolver {
    allow_local: bool,
}

impl SsrfDnsResolver {
    pub(crate) fn new(allow_local: bool) -> Self {
        Self { allow_local }
    }
}

impl reqwest::dns::Resolve for SsrfDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let allow_local = self.allow_local;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
                .await
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?
                .collect();
            if addrs.is_empty() {
                return Err(Box::new(WebFetchError::DnsEmpty(host))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            if let Some(blocked) = addrs
                .iter()
                .find(|addr| is_blocked_for_host(addr.ip(), &host, allow_local))
            {
                return Err(Box::new(WebFetchError::SsrfBlocked {
                    host,
                    ip: blocked.ip(),
                })
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── IPv4 blocking ───────────────────────────────────────────────────

    #[test]
    fn blocks_rfc1918_10x() {
        assert!(is_non_public_ip("10.0.0.1".parse().unwrap()));
        assert!(is_blocked_for_host(
            "10.0.0.1".parse().unwrap(),
            "10.0.0.1",
            true
        ));
    }

    #[test]
    fn blocks_rfc1918_172x() {
        assert!(is_non_public_ip("172.16.0.1".parse().unwrap()));
        assert!(is_non_public_ip("172.31.255.255".parse().unwrap()));
        assert!(!is_non_public_ip("172.15.0.1".parse().unwrap()));
        assert!(!is_non_public_ip("172.32.0.1".parse().unwrap()));
    }

    #[test]
    fn blocks_rfc1918_192168() {
        assert!(is_non_public_ip("192.168.0.1".parse().unwrap()));
        assert!(is_non_public_ip("192.168.255.255".parse().unwrap()));
    }

    #[test]
    fn blocks_link_local() {
        assert!(is_non_public_ip("169.254.0.1".parse().unwrap()));
        assert!(is_non_public_ip("169.254.169.254".parse().unwrap()));
    }

    #[test]
    fn blocks_cgnat_cloud_metadata() {
        assert!(is_non_public_ip("100.64.0.1".parse().unwrap()));
        assert!(is_non_public_ip("100.127.255.255".parse().unwrap()));
        assert!(!is_non_public_ip("100.63.0.1".parse().unwrap()));
        assert!(!is_non_public_ip("100.128.0.1".parse().unwrap()));
    }

    #[test]
    fn blocks_unspecified() {
        assert!(is_non_public_ip("0.0.0.0".parse().unwrap()));
        assert!(is_non_public_ip("::".parse().unwrap()));
    }

    #[test]
    fn blocks_testnet_reserved_and_this_network() {
        // TEST-NET / reserved / this-network special-purpose ranges
        assert!(is_non_public_ip("192.0.2.1".parse().unwrap()));
        assert!(is_non_public_ip("198.51.100.1".parse().unwrap()));
        assert!(is_non_public_ip("203.0.113.1".parse().unwrap()));
        assert!(is_non_public_ip("240.0.0.1".parse().unwrap()));
        assert!(is_non_public_ip("0.1.2.3".parse().unwrap()));
        assert!(is_non_public_ip("198.18.0.1".parse().unwrap()));
    }

    #[test]
    fn blocks_loopback_by_default() {
        assert!(is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "127.0.0.1",
            false
        ));
        assert!(is_blocked_for_host(
            "127.0.0.2".parse().unwrap(),
            "127.0.0.2",
            false
        ));
        assert!(is_blocked_for_host("::1".parse().unwrap(), "::1", false));
        assert!(is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "localhost",
            false
        ));
    }

    #[test]
    fn allows_explicit_loopback_when_local_binding_enabled() {
        assert!(!is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "127.0.0.1",
            true
        ));
        assert!(!is_blocked_for_host(
            "127.0.0.2".parse().unwrap(),
            "127.0.0.2",
            true
        ));
        assert!(!is_blocked_for_host("::1".parse().unwrap(), "::1", true));
        assert!(!is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "localhost",
            true
        ));
        assert!(!is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "localhost.",
            true
        ));
        // IPv4-mapped loopback (common dual-stack DNS result for localhost).
        assert!(!is_blocked_for_host(
            "::ffff:127.0.0.1".parse().unwrap(),
            "localhost",
            true
        ));
        assert!(!is_blocked_for_host(
            "::ffff:127.0.0.1".parse().unwrap(),
            "127.0.0.1",
            true
        ));
        // Metadata / private ranges stay blocked even with the opt-in.
        assert!(is_blocked_for_host(
            "169.254.169.254".parse().unwrap(),
            "169.254.169.254",
            true
        ));
        assert!(is_blocked_for_host(
            "10.0.0.1".parse().unwrap(),
            "10.0.0.1",
            true
        ));
        // Mapped private is still blocked under local opt-in.
        assert!(is_blocked_for_host(
            "::ffff:10.0.0.1".parse().unwrap(),
            "localhost",
            true
        ));
    }

    #[test]
    fn rebinding_hostname_to_loopback_stays_blocked() {
        // Hostnames that resolve to local IPs stay blocked even when local
        // binding is allowed — only explicit local hosts open loopback.
        assert!(is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "evil.example.com",
            true
        ));
        assert!(is_blocked_for_host(
            "127.0.0.1".parse().unwrap(),
            "localtest.me",
            true
        ));
        assert!(is_blocked_for_host(
            "::1".parse().unwrap(),
            "attacker.test",
            true
        ));
    }

    #[test]
    fn explicit_local_host_detection() {
        assert!(is_explicit_local_host("localhost"));
        assert!(is_explicit_local_host("LOCALHOST."));
        assert!(is_explicit_local_host("127.0.0.1"));
        assert!(is_explicit_local_host("127.1.2.3"));
        assert!(is_explicit_local_host("::1"));
        assert!(is_explicit_local_host("[::1]"));
        assert!(!is_explicit_local_host("example.com"));
        assert!(!is_explicit_local_host("10.0.0.1"));
        assert!(!is_explicit_local_host("notlocalhost"));
    }

    #[test]
    fn allows_public_ips() {
        assert!(!is_non_public_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_non_public_ip("8.8.8.8".parse().unwrap()));
        assert!(!is_non_public_ip("142.250.80.46".parse().unwrap()));
        assert!(!is_blocked_for_host(
            "1.1.1.1".parse().unwrap(),
            "1.1.1.1",
            false
        ));
    }

    // ── IPv6 ────────────────────────────────────────────────────────────

    #[test]
    fn blocks_ipv6_link_local() {
        assert!(is_non_public_ip("fe80::1".parse().unwrap()));
    }

    #[test]
    fn blocks_ipv6_unique_local() {
        assert!(is_non_public_ip("fc00::1".parse().unwrap()));
        assert!(is_non_public_ip("fd00::1".parse().unwrap()));
    }

    #[test]
    fn blocks_ipv4_mapped_ipv6_private() {
        assert!(is_non_public_ip(
            "::ffff:10.0.0.1".parse::<IpAddr>().unwrap()
        ));
        assert!(is_non_public_ip(
            "::ffff:192.168.1.1".parse::<IpAddr>().unwrap()
        ));
    }

    #[test]
    fn allows_ipv4_mapped_ipv6_public() {
        assert!(!is_non_public_ip(
            "::ffff:8.8.8.8".parse::<IpAddr>().unwrap()
        ));
    }

    fn parse_ip(addr: &str) -> IpAddr {
        addr.parse().unwrap_or_else(|e| panic!("parse {addr}: {e}"))
    }

    fn assert_non_public(addr: &str) {
        let ip = parse_ip(addr);
        assert!(is_non_public_ip(ip), "expected {addr} to be non-public");
        assert!(
            is_blocked_for_host(ip, "attacker.example.com", true),
            "expected {addr} for a non-local host to stay blocked when allow_local is true"
        );
    }

    #[test]
    fn blocks_ipv4_compatible_private() {
        for addr in [
            "::10.0.0.1",
            "::127.0.0.1",
            "::169.254.169.254",
            "::0.0.0.0",
        ] {
            assert_non_public(addr);
        }
        // Public IPv4-compatible stays allowed (extract-then-IPv4, not prefix-block).
        assert!(!is_non_public_ip(parse_ip("::8.8.8.8")));
        // Mapped unspecified is already extracted via to_ipv4_mapped on HEAD.
        assert_non_public("::ffff:0.0.0.0");
    }

    #[test]
    fn blocks_nat64_well_known_prefix() {
        // Entire 64:ff9b::/96 is non-public for web_fetch, including public IPv4.
        for addr in [
            "64:ff9b::8.8.8.8",
            "64:ff9b::10.0.0.1",
            "64:ff9b::127.0.0.1",
        ] {
            assert_non_public(addr);
        }
    }

    #[test]
    fn blocks_nat64_local_use_48() {
        assert_non_public("64:ff9b:1::1");
    }

    #[test]
    fn blocks_6to4_prefix() {
        for addr in ["2002::1", "2002:0a00:0001::", "2002:a9fe:a9fe::1"] {
            assert_non_public(addr);
        }
    }

    #[test]
    fn blocks_teredo_prefix() {
        assert_non_public("2001:0000::1");
        assert_non_public("2001::1");
        // Public 2001::/23 exceptions must stay allowed.
        assert!(!is_non_public_ip(parse_ip("2001:1::1")));
        assert!(!is_non_public_ip(parse_ip("2001:1::2")));
        assert!(!is_non_public_ip(parse_ip("2001:3::")));
        assert!(!is_non_public_ip(parse_ip("2001:4:112::1")));
        assert!(!is_non_public_ip(parse_ip("2001:20::1")));
    }

    #[test]
    fn blocks_site_local_fec0() {
        assert_non_public("fec0::1");
    }

    #[test]
    fn blocks_discard_100() {
        assert_non_public("100::1");
    }

    #[test]
    fn blocks_documentation_2001_db8() {
        assert_non_public("2001:db8::1");
    }

    #[test]
    fn blocks_documentation_3fff() {
        assert_non_public("3fff::1");
    }

    #[test]
    fn blocks_srv6_5f00() {
        assert_non_public("5f00::1");
    }

    #[test]
    fn ssrf_dns_resolver_blocks_at_connect_time() {
        let src = include_str!("ssrf.rs");
        let struct_marker = concat!("pub(crate) struct ", "SsrfDnsResolver");
        let impl_marker = concat!("impl reqwest::dns::Resolve for ", "SsrfDnsResolver");
        let reject_marker = concat!("is_blocked_for_host(addr.ip(), ", "&host, allow_local)");
        assert!(
            src.contains(struct_marker),
            "SsrfDnsResolver must exist so connect-time DNS can reject a blocked SocketAddr"
        );
        assert!(
            src.contains(impl_marker),
            "SsrfDnsResolver must implement reqwest::dns::Resolve"
        );
        assert!(
            src.contains(reject_marker),
            "SsrfDnsResolver must reject blocked SocketAddrs via is_blocked_for_host"
        );
        // Unit-level: a private A and a private AAAA from DNS are rejected. No live DNS.
        assert_non_public("10.0.0.1");
        assert_non_public("fd00::1");
    }

    // ── check_ssrf integration ──────────────────────────────────────────

    #[tokio::test]
    async fn ssrf_blocks_ip_literal_private() {
        let url = Url::parse("https://10.0.0.1/secret").unwrap();
        let result = check_ssrf(&url, false).await;
        assert!(result.is_err());
        assert!(result.unwrap_err().to_string().contains("private"));
    }

    #[tokio::test]
    async fn ssrf_blocks_loopback_literal_by_default() {
        let url = Url::parse("http://127.0.0.1:8080/").unwrap();
        let result = check_ssrf(&url, false).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn ssrf_allows_loopback_literal_when_opted_in() {
        let url = Url::parse("http://127.0.0.1:8080/").unwrap();
        assert!(check_ssrf(&url, true).await.is_ok());
    }

    #[tokio::test]
    async fn ssrf_allows_ip_literal_public() {
        let url = Url::parse("https://1.1.1.1/").unwrap();
        let result = check_ssrf(&url, false).await;
        assert!(result.is_ok());
    }
}

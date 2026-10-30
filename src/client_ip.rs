use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use axum::http::HeaderMap;

/// 取「真实客户端 IP」的唯一入口。
///
/// 家机部署在 nginx 反代之后，所有请求的直连对端都是 `127.0.0.1`；如果直接用
/// `ConnectInfo<SocketAddr>`，全站会共用一个令牌桶——正常用户被误伤、攻击者也不被单独限制。
///
/// 规则：
/// - 只有直连对端是回环地址（`127.0.0.0/8`、`::1`、IPv4-mapped 形式）时才信任 `X-Forwarded-For`；
/// - 取 XFF 的**最后一跳**：nginx 的 `$proxy_add_x_forwarded_for` 把真实对端追加在末尾，
///   客户端自己塞进去的前缀伪造不了这一跳；
/// - XFF 缺失、无法解析、或对端不是回环地址时，一律用 `ConnectInfo` 的地址；
///   完全没有 `ConnectInfo` 时退化为 `127.0.0.1`，绝不无条件信任代理头。
/// 中间件解析出的真实客户端 IP，放进请求扩展供 handler 复用：
/// 限流分桶与按 IP 计算的逐日 uuid 必须来自同一个解析结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub IpAddr);

pub fn resolve(peer: Option<SocketAddr>, headers: &HeaderMap) -> IpAddr {
    let Some(peer) = peer else { return IpAddr::V4(Ipv4Addr::LOCALHOST); };
    let peer_ip = normalize(peer.ip());
    if !is_loopback(peer_ip) {
        return peer_ip;
    }
    forwarded_ip(headers).unwrap_or(peer_ip)
}

/// IPv4-mapped IPv6（`::ffff:127.0.0.1`）先折回 IPv4，回环判断与分桶才一致。
fn normalize(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        ip => ip,
    }
}

fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback() || v6 == Ipv6Addr::UNSPECIFIED,
    }
}

/// XFF 的最后一跳；解析失败就当没有这一行。
fn forwarded_ip(headers: &HeaderMap) -> Option<IpAddr> {
    let raw = headers.get_all("x-forwarded-for").iter().next_back()?;
    let raw = raw.to_str().ok()?;
    let last = raw.rsplit(',').map(str::trim).find(|hop| !hop.is_empty())?;
    let last = last.trim_matches('"');
    parse_hop(last).map(normalize)
}

fn parse_hop(hop: &str) -> Option<IpAddr> {
    if let Ok(ip) = hop.parse::<IpAddr>() { return Some(ip); }
    // 少数代理会带端口（`1.2.3.4:5678` / `[::1]:5678`）。
    if let Ok(address) = hop.parse::<SocketAddr>() { return Some(address.ip()); }
    if let Ok(v6) = hop.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() { return Some(v6); }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn peer(address: &str) -> Option<SocketAddr> {
        Some(address.parse().unwrap())
    }

    fn headers(values: &[&str]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for value in values { map.append("x-forwarded-for", HeaderValue::from_str(value).unwrap()); }
        map
    }

    #[test]
    fn direct_peer_is_used_when_no_proxy() {
        let ip = resolve(peer("203.0.113.9:4000"), &HeaderMap::new());
        assert_eq!(ip.to_string(), "203.0.113.9");
    }

    #[test]
    fn non_loopback_peer_never_trusts_forwarded_header() {
        let ip = resolve(peer("203.0.113.9:4000"), &headers(&["1.2.3.4"]));
        assert_eq!(ip.to_string(), "203.0.113.9");
    }

    #[test]
    fn loopback_peer_takes_last_hop_ignoring_spoofed_prefix() {
        // 客户端伪造 "1.2.3.4"，nginx 追加真实对端 —— 只认最后一跳。
        let ip = resolve(peer("127.0.0.1:50000"), &headers(&["1.2.3.4, 198.51.100.7"]));
        assert_eq!(ip.to_string(), "198.51.100.7");
    }

    #[test]
    fn loopback_peer_without_header_falls_back_to_peer() {
        let ip = resolve(peer("127.0.0.1:50000"), &HeaderMap::new());
        assert_eq!(ip.to_string(), "127.0.0.1");
    }

    #[test]
    fn unparsable_header_falls_back_to_peer() {
        let ip = resolve(peer("127.0.0.1:50000"), &headers(&["not-an-ip"]));
        assert_eq!(ip.to_string(), "127.0.0.1");
    }

    #[test]
    fn ipv4_mapped_loopback_counts_as_proxy() {
        let ip = resolve(peer("[::ffff:127.0.0.1]:50000"), &headers(&["198.51.100.7"]));
        assert_eq!(ip.to_string(), "198.51.100.7");
    }

    #[test]
    fn hop_with_port_and_multiple_headers() {
        let ip = resolve(peer("[::1]:50000"), &headers(&["1.2.3.4", "198.51.100.7:4444"]));
        assert_eq!(ip.to_string(), "198.51.100.7");
    }

    #[test]
    fn missing_connect_info_stays_local() {
        assert_eq!(resolve(None, &headers(&["198.51.100.7"])).to_string(), "127.0.0.1");
    }
}

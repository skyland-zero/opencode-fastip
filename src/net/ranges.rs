//! Cloudflare 边缘网段与候选地址生成。

/// Cloudflare IPv4 候选段（扩展池）。
///
/// 基线来自官方公布的段（`https://www.cloudflare.com/ips-v4`），但社区主流工具
/// （XIU2/CloudflareSpeedTest 的 `ip.txt`）用的是更贴近实际在用的扩展列表：
/// - `104.16.0.0/12` 覆盖官方 `/13` + `/14` 之外的 `104.28–104.31`；
/// - `172.64.*` 细分，再补上 `172.65/66/67.0.0/16`。
///
/// 这里采用同一份扩展列表，仍按 `sample_candidates` 的规则采样。
pub const CF_RANGES: &[&str] = &[
    "173.245.48.0/20",
    "103.21.244.0/22",
    "103.22.200.0/22",
    "103.31.4.0/22",
    "141.101.64.0/18",
    "108.162.192.0/18",
    "190.93.240.0/20",
    "188.114.96.0/20",
    "197.234.240.0/22",
    "198.41.128.0/17",
    "162.158.0.0/15",
    "104.16.0.0/12",
    "172.64.0.0/17",
    "172.64.128.0/18",
    "172.64.192.0/19",
    "172.64.224.0/22",
    "172.64.229.0/24",
    "172.64.230.0/23",
    "172.64.232.0/21",
    "172.64.240.0/21",
    "172.64.248.0/21",
    "172.65.0.0/16",
    "172.66.0.0/16",
    "172.67.0.0/16",
    "131.0.72.0/22",
];

/// 一个 CIDR 段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub base: u32,
    pub prefix: u8,
}

impl Cidr {
    /// 解析 `a.b.c.d/n`。
    pub fn parse(s: &str) -> Option<Self> {
        let (ip, prefix) = s.split_once('/')?;
        let base = parse_ipv4(ip)?;
        let prefix: u8 = prefix.parse().ok()?;
        if prefix > 32 {
            return None;
        }
        // 归一到网络地址
        let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
        Some(Self {
            base: base & mask,
            prefix,
        })
    }

    /// 段内地址数。
    pub fn size(&self) -> u64 {
        1u64 << (32 - self.prefix as u32)
    }

    /// 取第 `n` 个地址。
    pub fn nth(&self, n: u64) -> u32 {
        self.base.wrapping_add(n as u32)
    }
}

/// 解析点分十进制 IPv4。
pub fn parse_ipv4(s: &str) -> Option<u32> {
    let mut parts = s.split('.');
    let mut v: u32 = 0;
    for _ in 0..4 {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 3 {
            return None;
        }
        let n: u32 = p.parse().ok()?;
        if n > 255 {
            return None;
        }
        v = (v << 8) | n;
    }
    if parts.next().is_some() {
        return None;
    }
    Some(v)
}

/// 格式化成点分十进制。
pub fn format_ipv4(v: u32) -> String {
    format!(
        "{}.{}.{}.{}",
        (v >> 24) & 0xff,
        (v >> 16) & 0xff,
        (v >> 8) & 0xff,
        v & 0xff
    )
}

/// 每个 /24 取一个代表地址（末位 `host`，默认 `.1`）。
///
/// 采样规则（与原型 `cfscan.ps1` 一致）：
/// - `/24` 及更小的段：只取一个代表
/// - `/23` … `/21`（段内 < 2048 地址）：每 `/24` 取一个
/// - `/20` 及更大：每 8 个 `/24`（2048 地址）取一个
///
/// 依据：同一个 `/24` 内的地址几乎总落在同一个 Cloudflare PoP，不必逐个测。
/// 全量 25 段共 **768** 个候选（实测约 10–20 秒扫完）。
pub fn sample_candidates(ranges: &[&str], host: u8) -> Vec<String> {
    let mut out = Vec::new();
    for r in ranges {
        let Some(cidr) = Cidr::parse(r) else { continue };
        let size = cidr.size();
        let step: u64 = if cidr.prefix >= 24 {
            size
        } else if size >= 2048 {
            2048
        } else {
            256
        };
        let mut n = 0u64;
        while n < size {
            out.push(format_ipv4(cidr.nth(n) | host as u32));
            n += step;
        }
    }
    out
}

/// 默认候选集：全部 25 段，每 /24 一个。
pub fn default_candidates() -> Vec<String> {
    sample_candidates(CF_RANGES, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cidr() {
        let c = Cidr::parse("104.16.0.0/13").unwrap();
        assert_eq!(c.prefix, 13);
        assert_eq!(c.size(), 524_288);
        assert_eq!(format_ipv4(c.base), "104.16.0.0");
    }

    #[test]
    fn normalizes_to_network_address() {
        let c = Cidr::parse("104.18.32.7/20").unwrap();
        assert_eq!(format_ipv4(c.base), "104.18.32.0");
    }

    #[test]
    fn rejects_bad_cidr() {
        for s in ["104.16.0.0", "104.16.0.0/33", "104.16.0.999/13", "x/8"] {
            assert!(Cidr::parse(s).is_none(), "{s} 应被拒绝");
        }
    }

    #[test]
    fn parses_ipv4_roundtrip() {
        for s in ["0.0.0.0", "104.18.32.1", "255.255.255.255"] {
            let v = parse_ipv4(s).unwrap();
            assert_eq!(format_ipv4(v), s);
        }
        for s in ["1.2.3", "1.2.3.4.5", "1.2.3.256", ""] {
            assert!(parse_ipv4(s).is_none(), "{s} 应被拒绝");
        }
    }

    #[test]
    fn all_builtin_ranges_parse() {
        for r in CF_RANGES {
            assert!(Cidr::parse(r).is_some(), "{r} 解析失败");
        }
    }

    #[test]
    fn candidate_count_is_768() {
        // 扩展池 25 段，采样规则与 PowerShell 原型（cfscan.ps1）一致
        assert_eq!(default_candidates().len(), 768);
    }

    #[test]
    fn extended_ranges_are_covered() {
        let c = default_candidates();
        assert!(c.contains(&"104.28.0.1".to_string()));
        assert!(c.contains(&"172.65.0.1".to_string()));
        assert!(c.contains(&"172.66.0.1".to_string()));
        assert!(c.contains(&"172.67.0.1".to_string()));
    }

    #[test]
    fn big_ranges_are_thinned_out() {
        // /13 共 2048 个 /24，只取 256 个
        assert_eq!(sample_candidates(&["104.16.0.0/13"], 1).len(), 256);
        // /22 共 4 个 /24，全取
        assert_eq!(sample_candidates(&["103.21.244.0/22"], 1).len(), 4);
        // /20 共 16 个 /24，取 2 个
        assert_eq!(sample_candidates(&["173.245.48.0/20"], 1).len(), 2);
    }

    #[test]
    fn candidates_are_unique_and_end_in_host_byte() {
        let c = default_candidates();
        let mut sorted = c.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), c.len(), "有重复候选");
        assert!(c.iter().all(|ip| ip.ends_with(".1")));
    }

    #[test]
    fn small_prefix_takes_one_address() {
        let v = sample_candidates(&["1.2.3.0/25"], 1);
        assert_eq!(v, vec!["1.2.3.1".to_string()]);
    }
}

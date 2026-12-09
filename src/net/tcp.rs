//! TCP 建连计时（粗筛）。

use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// 一次 TCP 探测的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpProbe {
    /// 建连耗时（毫秒）。
    pub ms: u32,
}

/// 连一次 `ip:443`，返回耗时。
///
/// 失败（拒绝、超时、不可达）返回 `None`——粗筛阶段这些都等价于"淘汰"，
/// 不需要区分原因。
pub fn probe(ip: Ipv4Addr, port: u16, timeout: Duration) -> Option<TcpProbe> {
    let addr = SocketAddr::from((ip, port));
    let t0 = Instant::now();
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(s) => {
            let ms = t0.elapsed().as_millis().min(u32::MAX as u128) as u32;
            // 立刻关掉，不占用连接
            drop(s);
            Some(TcpProbe { ms })
        }
        Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 连本机一个几乎肯定没人听的端口：应立即失败而不是挂住。
    #[test]
    fn refused_port_returns_none() {
        let ip = Ipv4Addr::LOCALHOST;
        let r = probe(ip, 1, Duration::from_millis(300));
        assert!(r.is_none(), "1 端口不该有人监听");
    }

    /// 不可路由地址也必须在超时上限内返回（不能挂死）。
    ///
    /// 注意：有的运营商/路由器会对 TEST-NET 直接回 RST，所以这里不要求
    /// 一定是 `None`，只要求**耗时受 timeout 约束**。
    #[test]
    fn probe_respects_timeout_bound() {
        let ip = Ipv4Addr::new(192, 0, 2, 1); // TEST-NET-1，按 RFC 5737 不可路由
        let t0 = Instant::now();
        let _ = probe(ip, 443, Duration::from_millis(250));
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "应受 timeout 约束，实际 {elapsed:?}"
        );
    }
}

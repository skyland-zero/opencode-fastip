//! 真实网络验证（默认跳过）。
//!
//! ```powershell
//! cargo test --test live_probe -- --ignored --nocapture
//! ```
//!
//! 需要能访问 Cloudflare。
//!
//! ⚠️ **注意**：如果本机开着代理 / VPN，所有 IP 都会落到代理出口的 PoP
//! （实测：开代理后 `104.18.32.1` 从 SIN 变成 NRT，`loc` 从 CN 变成 JP，
//! 因为出口是东京的 54.250.180.180）。所以断言不能写死机房。

use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use nsh_app_opencode_fastip::net::{client_config, default_candidates, parse_ipv4, tcp, tls};
use nsh_app_opencode_fastip::probe::{self, ProbeConfig};

const SNI: &str = "opencode.ai";
const PATH: &str = "/cdn-cgi/trace";

fn ip(s: &str) -> Ipv4Addr {
    Ipv4Addr::from(parse_ipv4(s).expect("合法 IP"))
}

#[test]
#[ignore = "需要真实网络"]
fn tls_probe_reports_colo_for_known_ip() {
    let cfg = client_config();
    let r = tls::probe(
        ip("104.18.32.1"),
        SNI,
        PATH,
        &cfg,
        Duration::from_secs(5),
    )
    .expect("应能完成握手与请求");

    println!(
        "104.18.32.1 -> status={} colo={:?} connect={}ms tls={}ms ttfb={}ms total={}ms loc={:?} exit={:?}",
        r.status, r.trace.colo, r.connect_ms, r.tls_ms, r.ttfb_ms, r.total_ms, r.trace.loc, r.trace.ip
    );

    assert_eq!(r.status, 200);
    // 机房取决于当前路由（直连 vs 代理），不能写死
    assert!(r.trace.is_valid(), "必须拿到 colo");
    assert_eq!(r.trace.colo.as_ref().unwrap().len(), 3);
    // 分开计时才有意义：TLS 一定在 TCP 之后
    assert!(r.tls_ms >= r.connect_ms.saturating_sub(5));
    assert!(r.ttfb_ms >= r.tls_ms);
    assert!(r.total_ms >= r.ttfb_ms);
}

/// 同一组 IP 在不同路由下可能落不同机房；这个测试把事实打印出来，
/// 并验证“出口 IP / 国家码”这两个字段确实能拿到（后续用来判断代理）。
#[test]
#[ignore = "需要真实网络"]
fn trace_exposes_exit_ip_and_country() {
    let cfg = client_config();
    let r = tls::probe(ip("104.18.32.1"), SNI, PATH, &cfg, Duration::from_secs(5))
        .expect("应能完成请求");

    println!(
        "出口 ip={:?} loc={:?} colo={:?} tls={}ms",
        r.trace.ip, r.trace.loc, r.trace.colo, r.tls_ms
    );

    assert!(r.trace.ip.is_some(), "trace 应包含客户端 IP");
    assert!(r.trace.loc.is_some(), "trace 应包含国家码");

    // 连通性极好（个位数 connect）通常意味着本地有 TUN/透明代理
    if r.connect_ms < 10 {
        println!("⚠ connect={}ms，可能经过本地代理", r.connect_ms);
    }
}

#[test]
#[ignore = "需要真实网络"]
fn two_ips_can_land_in_different_colos() {
    let cfg = client_config();
    let mut seen = Vec::new();
    for s in ["104.18.32.1", "104.18.11.66"] {
        match tls::probe(ip(s), SNI, PATH, &cfg, Duration::from_secs(5)) {
            Ok(r) => {
                println!("{s} -> colo={:?} tls={}ms", r.trace.colo, r.tls_ms);
                seen.push(r.trace.colo.unwrap_or_default());
            }
            Err(e) => println!("{s} -> 失败: {e}"),
        }
    }
    assert!(!seen.is_empty(), "至少一个应成功");
}

#[test]
#[ignore = "需要真实网络"]
fn coarse_sweep_is_fast_enough() {
    let candidates = default_candidates();
    println!("候选数: {}", candidates.len());
    assert_eq!(candidates.len(), 762);

    // 只取前 64 个做示范，验证并发/超时行为
    let sample: Vec<Ipv4Addr> = candidates
        .iter()
        .take(64)
        .filter_map(|s| parse_ipv4(s).map(Ipv4Addr::from))
        .collect();

    let t0 = Instant::now();
    let mut ok = 0;
    let mut handles = Vec::new();
    for ip in sample {
        handles.push(std::thread::spawn(move || {
            tcp::probe(ip, 443, Duration::from_millis(800)).is_some()
        }));
    }
    for h in handles {
        if h.join().unwrap_or(false) {
            ok += 1;
        }
    }
    let elapsed = t0.elapsed();
    println!("64 个并发 TCP 粗筛: 可达 {ok}，耗时 {elapsed:?}");
    assert!(elapsed < Duration::from_secs(10), "粗筛太慢: {elapsed:?}");
}

/// 完整流水线（762 候选 → 粗筛 → 精测 → 合格），打印报告。
#[test]
#[ignore = "需要真实网络，耗时约 10–40s"]
fn full_pipeline_runs() {
    let cfg = ProbeConfig::default();
    let t0 = Instant::now();
    let report = probe::run(&cfg);
    let total = t0.elapsed();

    println!(
        "\n候选 {} → 可达 {} → 精测 {} → 拿到 colo {} → 合格 {}",
        report.candidates,
        report.reachable,
        report.fine_attempted,
        report.fine_ok,
        report.samples.len()
    );
    println!(
        "粗筛 {:?} / 精测 {:?} / 合计 {:?}",
        report.coarse_elapsed, report.fine_elapsed, total
    );
    println!("机房分布: {:?}", report.colo_histogram);

    println!("\n前 10 名:");
    for s in report.samples.iter().take(10) {
        println!(
            "  {:<15} {:<4} tcp={:<4} ttfb={:<4} 抖动={:<4} 分={:<4} 出口={}",
            s.ip,
            s.colo,
            s.tcp_ms,
            s.ttfb_ms,
            s.jitter_ms,
            s.score_ms(),
            s.exit_summary()
        );
    }

    if let Some(best) = report.best() {
        if best.looks_proxied() {
            println!(
                "\n⚠ 出口是 {}，检测到代理/VPN：hosts 优选在代理开启时基本无效",
                best.exit_summary()
            );
        }
    }

    assert!(report.reachable > 0, "一个候选都不可达，检查网络");
    assert!(
        total < Duration::from_secs(180),
        "整轮太慢: {total:?}"
    );
}

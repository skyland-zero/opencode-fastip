//! 两段式探测流水线：粗筛 → 精测 → 合格。

pub mod pool;
pub mod sample;
pub mod select;

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::net::{self, ProbeError, TlsProbe, client_config, parse_ipv4, tcp, tls};
pub use sample::Sample;

/// 探测参数。
#[derive(Debug, Clone)]
pub struct ProbeConfig {
    /// 用哪个域名问 colo（SNI 与 Host）。
    pub sni: String,
    /// 问哪条路径。
    pub path: String,
    /// 粗筛超时。
    pub coarse_timeout: Duration,
    /// 精测超时。
    pub fine_timeout: Duration,
    /// worker 数。
    pub workers: usize,
    /// 进入精测的候选数。
    ///
    /// 40 → 64 的依据（M1 实测）：40 个里只有 13 个能拿到 colo（32%），
    /// 提到 64 后合格候选翻倍，代价是精测多花约 4 秒。
    pub fine_top_k: usize,
    /// 允许的机房（空 = 不限）。
    pub colos: Vec<String>,
    /// 精测耗时上限，超过视为不合格。
    pub max_tls_ms: u32,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            sni: "opencode.ai".to_string(),
            path: "/cdn-cgi/trace".to_string(),
            coarse_timeout: Duration::from_millis(800),
            fine_timeout: Duration::from_secs(5),
            workers: pool::DEFAULT_WORKERS,
            fine_top_k: 64,
            colos: Vec::new(),
            max_tls_ms: 400,
        }
    }
}

/// 一轮探测的完整报告（含被淘汰的原因统计，便于日志页展示）。
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// 候选总数。
    pub candidates: usize,
    /// TCP 可达数。
    pub reachable: usize,
    /// 进入精测数。
    pub fine_attempted: usize,
    /// 精测成功（拿到 colo）数。
    pub fine_ok: usize,
    /// 合格（机房允许 + 延迟达标）的样本，按 tls 升序。
    pub samples: Vec<Sample>,
    /// 各机房出现次数。
    pub colo_histogram: Vec<(String, usize)>,
    /// 粗筛耗时。
    pub coarse_elapsed: Duration,
    /// 精测耗时。
    pub fine_elapsed: Duration,
}

impl Report {
    /// 最好的一条（机房优先级交给 `decide`，这里只按 tls）。
    pub fn best(&self) -> Option<&Sample> {
        self.samples.first()
    }
}

/// 跑一轮探测。
pub fn run(cfg: &ProbeConfig) -> Report {
    run_with_candidates(cfg, net::default_candidates())
}

/// 用指定候选跑一轮（便于测试与"只测这几个 IP"的手动模式）。
pub fn run_with_candidates(cfg: &ProbeConfig, candidates: Vec<String>) -> Report {
    let mut report = Report {
        candidates: candidates.len(),
        ..Default::default()
    };

    // ---------- Stage 1：TCP 粗筛 ----------
    let t0 = Instant::now();
    let ips: Vec<Ipv4Addr> = candidates
        .iter()
        .filter_map(|s| parse_ipv4(s).map(Ipv4Addr::from))
        .collect();

    let timeout = cfg.coarse_timeout;
    let coarse = pool::map(ips, cfg.workers, move |ip| {
        (ip, tcp::probe(ip, 443, timeout))
    });
    report.coarse_elapsed = t0.elapsed();

    let mut alive: Vec<(Ipv4Addr, u32)> = coarse
        .into_iter()
        .filter_map(|(ip, r)| r.map(|p| (ip, p.ms)))
        .collect();
    report.reachable = alive.len();

    // 选精测候选：有区分度取最快，无区分度（如走代理）则跨网段均匀抽
    let top = select::select_fine_candidates(&alive, cfg.fine_top_k);
    alive.clear();
    report.fine_attempted = top.len();

    // ---------- Stage 2：TLS 精测 ----------
    let t1 = Instant::now();
    let cfg_tls = client_config();
    let sni = cfg.sni.clone();
    let path = cfg.path.clone();
    let fine_timeout = cfg.fine_timeout;
    let workers = cfg.workers;

    let fine = pool::map(top, workers, move |(ip, tcp_ms)| {
        let r = tls::probe(ip, &sni, &path, &cfg_tls, fine_timeout);
        (ip, tcp_ms, r)
    });
    report.fine_elapsed = t1.elapsed();

    // ---------- Stage 3：合格性 ----------
    let mut histogram: Vec<(String, usize)> = Vec::new();
    for (ip, tcp_ms, result) in fine {
        let Ok(TlsProbe {
            tls_ms,
            status,
            trace,
            ..
        }) = result
        else {
            continue;
        };
        if status != 200 {
            continue;
        }
        let Some(colo) = trace.colo.clone() else {
            continue;
        };
        report.fine_ok += 1;

        match histogram.iter_mut().find(|(c, _)| *c == colo) {
            Some((_, n)) => *n += 1,
            None => histogram.push((colo.clone(), 1)),
        }

        // 机房过滤
        if !cfg.colos.is_empty() && !cfg.colos.iter().any(|c| c.eq_ignore_ascii_case(&colo)) {
            continue;
        }
        // 延迟上限
        if tls_ms > cfg.max_tls_ms {
            continue;
        }

        report.samples.push(Sample {
            ip: ip.to_string(),
            colo,
            tcp_ms,
            tls_ms,
            loc: trace.loc,
            exit_ip: trace.ip,
            samples: 1,
        });
    }

    report.samples.sort_by_key(|s| s.tls_ms);
    histogram.sort_by(|a, b| b.1.cmp(&a.1));
    report.colo_histogram = histogram;
    report
}

/// 把精测失败原因归类，供日志页展示（`ProbeError` 不实现 Clone 的替代）。
pub fn describe_error(e: &ProbeError) -> &'static str {
    match e {
        ProbeError::Connect(_) => "连接失败",
        ProbeError::Tls(_) => "TLS 配置错误",
        ProbeError::Io(_) => "握手/读写失败",
        ProbeError::BadResponse => "响应非法",
        ProbeError::NoColo => "无 colo",
    }
}

/// 让 `Arc` 配置在闭包里可用（`pool::map` 要求 `'static`）。
#[allow(dead_code)]
fn _assert_arc(_: Arc<()>) {}

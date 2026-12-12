//! 两段式探测流水线：粗筛 → 精测 → 合格。

pub mod pool;
pub mod sample;
pub mod select;

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::net::{self, HttpRequest, ProbeError, TlsProbe, client_config, parse_ipv4, tcp, tls};
pub use sample::{Sample, ema, jitter, median};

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
    /// HTTP 首字节耗时上限（EMA），超过视为不合格。
    pub max_ttfb_ms: u32,
    /// 每个候选跑几轮精测。
    pub rounds: u8,
    /// EMA 权重。
    pub ema_alpha: f64,
    /// 抖动（TTFB 极差）上限。
    pub max_jitter_ms: u32,
    /// OpenCode Go key（来自 gateway.json）。空 = 不做 API 探测。
    pub api_key: String,
    /// 端到端校验用的免费模型。
    pub api_model: String,
    /// 前 N 名做 `/models` 探测；0 = 关闭。
    pub api_top_k: usize,
    /// 每个候选跑几轮 API 探测。
    pub api_rounds: u8,
}

/// 探测进度回调（在探测线程里调用，UI 信号可跨线程写）。
pub type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync + 'static>;

/// 探测阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProgressStage {
    /// TCP 粗筛。
    #[default]
    Coarse,
    /// TLS + trace 精测。
    Fine,
    /// 前 N 名的 `/inference/go/v1/models` 探测。
    ApiModels,
    /// 最终 IP 的免费模型 chat 校验。
    ApiChat,
    /// 全部完成。
    Done,
}

impl ProgressStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Coarse => "TCP 粗筛",
            Self::Fine => "TLS 精测",
            Self::ApiModels => "API 延迟",
            Self::ApiChat => "模型校验",
            Self::Done => "完成",
        }
    }
}

/// 一条进度事件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Progress {
    pub stage: ProgressStage,
    /// 本阶段已完成数。
    pub done: usize,
    /// 本阶段总数。
    pub total: usize,
    /// 当前 IP（并发阶段是刚完成的那个）。
    pub ip: String,
    /// 补充说明（耗时 / 失败原因）。
    pub detail: String,
}

impl Progress {
    /// 0..100 的百分比。还没拿到总数时算 0%，不要显示成已完成。
    pub fn pct(&self) -> u32 {
        if self.total == 0 {
            return 0;
        }
        ((self.done.min(self.total) * 100) / self.total) as u32
    }
}

/// 前 N 名的一个 API 探测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiResult {
    pub ip: String,
    /// `/inference/go/v1/models` 的 TTFB 中位数（毫秒）。
    pub models_ms: Option<u32>,
    pub models_status: Option<u16>,
    /// 免费模型 chat 的首字节（毫秒）。
    pub chat_ms: Option<u32>,
    pub chat_status: Option<u16>,
    pub chat_model: String,
    /// 403 等区域限制只打标记，不影响延迟排序。
    pub note: String,
}

impl ApiResult {
    /// 参与排序的额外分数；失败的候选给一个惩罚值。
    pub fn sort_ms(&self) -> u32 {
        self.models_ms.unwrap_or(2_000)
    }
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
            max_ttfb_ms: 400,
            rounds: 3,
            ema_alpha: 0.4,
            max_jitter_ms: 150,
            api_key: String::new(),
            api_model: "subq-savant-1.4-free".to_string(),
            api_top_k: 5,
            api_rounds: 2,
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
    /// 合格（机房允许 + TTFB/抖动达标）的样本，按综合分升序。
    pub samples: Vec<Sample>,
    /// 精测成功但没过门槛（机房/延迟/抖动）的样本：当前绑定的 IP 若这一轮
    /// 劣化到被过滤，它的观测值要靠这里回送给决策器，否则当前分数永远停在旧值。
    pub observed: Vec<Sample>,
    /// 各机房出现次数。
    pub colo_histogram: Vec<(String, usize)>,
    /// 粗筛耗时。
    pub coarse_elapsed: Duration,
    /// 精测耗时。
    pub fine_elapsed: Duration,
    /// 前 N 名的真实 API 延迟探测结果。
    pub api: Vec<ApiResult>,
    /// API 阶段耗时。
    pub api_elapsed: Duration,
}

impl Report {
    /// 最好的一条（机房优先级交给 `decide`，这里按综合分）。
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
    run_with_progress(cfg, candidates, Arc::new(|_| {}))
}

/// 带进度回调跑一轮；回调会在探测线程里被调用。
pub fn run_with_progress(
    cfg: &ProbeConfig,
    candidates: Vec<String>,
    on_progress: ProgressFn,
) -> Report {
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
    let coarse_total = ips.len();
    let coarse_done = Arc::new(AtomicUsize::new(0));
    let progress_coarse = Arc::clone(&on_progress);
    let coarse = pool::map(ips, cfg.workers, move |ip| {
        let r = tcp::probe(ip, 443, timeout);
        let done = coarse_done.fetch_add(1, Ordering::Relaxed) + 1;
        let detail = match &r {
            Some(p) => format!("TCP {} ms", p.ms),
            None => "TCP 超时".to_string(),
        };
        progress_coarse(Progress {
            stage: ProgressStage::Coarse,
            done,
            total: coarse_total,
            ip: ip.to_string(),
            detail,
        });
        (ip, r)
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
    let rounds = cfg.rounds.max(1);

    // Stage 2 一轮里对每个候选重复 `rounds` 次：单次握手会受瞬时拥塞影响，
    // 多轮才能拿到可用的 TTFB 中位数 / 抖动 / EMA。
    let fine_total = top.len();
    let fine_done = Arc::new(AtomicUsize::new(0));
    let progress_fine = Arc::clone(&on_progress);
    let fine = pool::map(top, workers, move |(ip, tcp_ms)| {
        let mut ok: Vec<TlsProbe> = Vec::new();
        for _ in 0..rounds {
            if let Ok(r) = tls::probe(ip, &sni, &path, &cfg_tls, fine_timeout)
                && r.status == 200
                && r.trace.colo.is_some()
            {
                ok.push(r);
            }
        }
        let detail = if ok.is_empty() {
            "精测失败".to_string()
        } else {
            let ttfb = median(&ok.iter().map(|r| r.ttfb_ms).collect::<Vec<_>>()).unwrap_or(0);
            format!("TTFB {ttfb} ms · {}/{} 轮", ok.len(), rounds)
        };
        let done = fine_done.fetch_add(1, Ordering::Relaxed) + 1;
        progress_fine(Progress {
            stage: ProgressStage::Fine,
            done,
            total: fine_total,
            ip: ip.to_string(),
            detail,
        });
        (ip, tcp_ms, ok)
    });
    report.fine_elapsed = t1.elapsed();

    // ---------- Stage 3：多轮聚合 + 合格性 ----------
    let required = (rounds as usize + 1) / 2; // 至少过半轮成功
    let mut histogram: Vec<(String, usize)> = Vec::new();
    for (ip, tcp_ms, rounds_ok) in fine {
        if rounds_ok.len() < required {
            continue;
        }

        // 以出现次数最多的 colo 为准（Anycast 偶尔会漂到别的机房）
        let mut by_colo: Vec<(String, usize)> = Vec::new();
        for r in &rounds_ok {
            let colo = r.trace.colo.as_deref().unwrap_or("");
            match by_colo.iter_mut().find(|(c, _)| c == colo) {
                Some((_, n)) => *n += 1,
                None => by_colo.push((colo.to_string(), 1)),
            }
        }
        let colo = by_colo
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .map(|(c, _)| c)
            .unwrap_or_default();
        let same: Vec<&TlsProbe> = rounds_ok
            .iter()
            .filter(|r| r.trace.colo.as_deref() == Some(colo.as_str()))
            .collect();
        if same.len() < required {
            continue;
        }

        let ttfb_values: Vec<u32> = same.iter().map(|r| r.ttfb_ms).collect();
        let tls_values: Vec<u32> = same.iter().map(|r| r.tls_ms).collect();
        let ttfb_ms = median(&ttfb_values).unwrap_or(0);
        let tls_ms = median(&tls_values).unwrap_or(0);
        let jitter_ms = jitter(&ttfb_values);
        let ema_ms = ema(&ttfb_values, cfg.ema_alpha);
        report.fine_ok += 1;

        match histogram.iter_mut().find(|(c, _)| *c == colo) {
            Some((_, n)) => *n += 1,
            None => histogram.push((colo.clone(), 1)),
        }

        let sample = Sample {
            ip: ip.to_string(),
            colo: colo.clone(),
            tcp_ms,
            tls_ms,
            ttfb_ms,
            jitter_ms,
            ema_ms,
            loc: same[0].trace.loc.clone(),
            exit_ip: same[0].trace.ip.clone(),
            samples: same.len() as u8,
            api_ms: None,
            chat_ms: None,
        };

        // 机房过滤
        if !cfg.colos.is_empty() && !cfg.colos.iter().any(|c| c.eq_ignore_ascii_case(&colo)) {
            report.observed.push(sample);
            continue;
        }
        // 延迟 / 抖动门槛：用平滑后的 TTFB，不拿 TLS 握手代替首字节
        if ema_ms > cfg.max_ttfb_ms || jitter_ms > cfg.max_jitter_ms {
            report.observed.push(sample);
            continue;
        }

        report.samples.push(sample);
    }

    report.samples.sort_by_key(|s| (s.score_ms(), s.ema_ms));
    histogram.sort_by(|a, b| b.1.cmp(&a.1));
    report.colo_histogram = histogram;

    // ---------- Stage 4：前 N 名真实 API 延迟 ----------
    if !cfg.api_key.trim().is_empty() && cfg.api_top_k > 0 && !report.samples.is_empty() {
        let t2 = Instant::now();
        let picked: Vec<Sample> = report.samples.iter().take(cfg.api_top_k).cloned().collect();
        let api_cfg = client_config();
        let api_cfg_chat = Arc::clone(&api_cfg);
        let sni = cfg.sni.clone();
        let key = cfg.api_key.clone();
        let api_rounds = cfg.api_rounds.max(1);
        let fine_timeout = cfg.fine_timeout;
        let models_total = picked.len();
        let models_done = Arc::new(AtomicUsize::new(0));
        let progress_models = Arc::clone(&on_progress);

        // 只测 `/models`：真实上游路径 + 鉴权，但不掺模型排队/推理的噪声。
        let models = pool::map(picked.clone(), workers.min(models_total), move |s| {
            let mut times = Vec::new();
            let mut status = None;
            let mut error = None;
            if let Some(ip) = parse_ipv4(&s.ip).map(Ipv4Addr::from) {
                for _ in 0..api_rounds {
                    let req = HttpRequest {
                        method: "GET".into(),
                        path: "/inference/go/v1/models".into(),
                        headers: vec![("Authorization".into(), format!("Bearer {key}"))],
                        body: String::new(),
                    };
                    match tls::request(ip, &sni, &req, &api_cfg, fine_timeout) {
                        Ok(r) => {
                            // 403 等区域限制也照记 TTFB：网络路径是真的测到了。
                            times.push(r.ttfb_ms);
                            status = Some(r.status);
                        }
                        Err(e) => error = Some(describe_error(&e).to_string()),
                    }
                }
            }
            let ms = median(&times);
            let detail = ms.map(|v| format!("API {v} ms")).unwrap_or_else(|| error.clone().unwrap_or_else(|| "API 失败".into()));
            let done = models_done.fetch_add(1, Ordering::Relaxed) + 1;
            progress_models(Progress {
                stage: ProgressStage::ApiModels,
                done,
                total: models_total,
                ip: s.ip.clone(),
                detail,
            });
            (s.ip, status, ms, error)
        });

        let mut by_ip: BTreeMap<String, ApiResult> = BTreeMap::new();
        for (ip, status, ms, error) in models {
            let note = match status {
                Some(403) => "区域限制 · 延迟已计入".to_string(),
                Some(c) if c != 200 => format!("HTTP {c} · 延迟已计入"),
                None => error.unwrap_or_else(|| "API 失败".to_string()),
                _ => String::new(),
            };
            by_ip.insert(
                ip.clone(),
                ApiResult {
                    ip,
                    models_ms: ms,
                    models_status: status,
                    chat_ms: None,
                    chat_status: None,
                    chat_model: String::new(),
                    note,
                },
            );
        }

        // 前 N 名都跑一次免费模型 chat：统一口径，参与排序的候选都有模型层数据。
        let chat_total = picked.len();
        let chat_done = Arc::new(AtomicUsize::new(0));
        let progress_chat = Arc::clone(&on_progress);
        let chat_cfg = Arc::clone(&api_cfg_chat);
        let chat_sni = cfg.sni.clone();
        let chat_key = cfg.api_key.clone();
        let chat_model = cfg.api_model.clone();
        let chats = pool::map(picked.clone(), workers.min(chat_total), move |s| {
            let model = chat_model.clone();
            let body = serde_json::json!({
                "model": model,
                "messages": [{ "role": "user", "content": "Reply OK" }],
                "max_tokens": 64,
                "stream": false,
            })
            .to_string();
            let req = HttpRequest {
                method: "POST".into(),
                path: "/inference/go/openai/v1/chat/completions".into(),
                headers: vec![
                    ("Authorization".into(), format!("Bearer {chat_key}")),
                    ("Content-Type".into(), "application/json".into()),
                    (
                        "x-opencode-session".into(),
                        format!("fastip-{}-{}", now_ms(), s.ip),
                    ),
                ],
                body,
            };
            let mut ms = None;
            let mut status = None;
            let mut note = String::new();
            let detail = match parse_ipv4(&s.ip).map(Ipv4Addr::from) {
                Some(addr) => match tls::request(addr, &chat_sni, &req, &chat_cfg, fine_timeout) {
                    Ok(r) => {
                        ms = Some(r.ttfb_ms);
                        status = Some(r.status);
                        if r.status == 403 {
                            note = "模型区域限制 · 延迟已计入".to_string();
                        }
                        format!("chat HTTP {} · {} ms", r.status, r.ttfb_ms)
                    }
                    Err(e) => {
                        note = describe_error(&e).to_string();
                        note.clone()
                    }
                },
                None => "IP 无效".to_string(),
            };
            let done = chat_done.fetch_add(1, Ordering::Relaxed) + 1;
            progress_chat(Progress {
                stage: ProgressStage::ApiChat,
                done,
                total: chat_total,
                ip: s.ip.clone(),
                detail,
            });
            (s.ip, ms, status, note)
        });
        for (ip, ms, status, note) in chats {
            if let Some(r) = by_ip.get_mut(&ip) {
                r.chat_ms = ms;
                r.chat_status = status;
                r.chat_model = cfg.api_model.clone();
                if !note.is_empty() {
                    r.note = note;
                }
            }
        }

        // 把 API 层数据写回样本：UI 候选表、决策器、手动应用共用同一个 rank_ms。
        for s in &mut report.samples {
            if let Some(r) = by_ip.get(&s.ip) {
                s.api_ms = r.models_ms;
                s.chat_ms = r.chat_ms;
            }
        }

        report.api = picked
            .iter()
            .map(|s| {
                by_ip.get(&s.ip).cloned().unwrap_or_else(|| ApiResult {
                    ip: s.ip.clone(),
                    models_ms: None,
                    models_status: None,
                    chat_ms: None,
                    chat_status: None,
                    chat_model: String::new(),
                    note: "未测".to_string(),
                })
            })
            .collect();
        report.api_elapsed = t2.elapsed();
        // 统一口径：候选表按 rank_ms 排序；colo 优先级仍由决策器决定。
        report.samples.sort_by_key(|s| (s.rank_ms(), s.score_ms()));
    }

    on_progress(Progress {
        stage: ProgressStage::Done,
        done: 1,
        total: 1,
        ip: report
            .samples
            .first()
            .map(|s| s.ip.clone())
            .unwrap_or_default(),
        detail: format!("合格 {} 个", report.samples.len()),
    });
    report
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_reports_stage_and_percent() {
        let p = Progress {
            stage: ProgressStage::ApiModels,
            done: 3,
            total: 5,
            ip: "1.2.3.4".into(),
            detail: "API 300 ms".into(),
        };
        assert_eq!(p.stage.label(), "API 延迟");
        assert_eq!(p.pct(), 60);
        assert_eq!(ProgressStage::Done.label(), "完成");
        assert_eq!(
            Progress {
                stage: ProgressStage::Coarse,
                done: 0,
                total: 0,
                ip: String::new(),
                detail: String::new(),
            }
            .pct(),
            0
        );
    }

    #[test]
    fn region_limited_result_keeps_latency() {
        let a = ApiResult {
            ip: "1.2.3.4".into(),
            models_ms: Some(480),
            models_status: Some(403),
            chat_ms: None,
            chat_status: None,
            chat_model: String::new(),
            note: "区域限制 · 延迟已计入".into(),
        };
        let b = ApiResult {
            ip: "5.6.7.8".into(),
            models_ms: None,
            models_status: None,
            chat_ms: None,
            chat_status: None,
            chat_model: String::new(),
            note: "失败".into(),
        };
        assert_eq!(a.sort_ms(), 480);
        assert!(a.sort_ms() < b.sort_ms());
    }
}

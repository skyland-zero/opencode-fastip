use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const RETAIN_MS: u64 = 72 * 60 * 60 * 1000;

/// 一次请求的用量记录（不含正文/价格）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub ts_ms: u64,
    pub asked_model: String,
    pub model: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub agent_name: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub status: u16,
    #[serde(default)]
    pub stream: bool,
    #[serde(default)]
    pub total_ms: u64,
    #[serde(default)]
    pub ttft_ms: Option<u64>,
    #[serde(default)]
    pub prompt_tokens: Option<u64>,
    #[serde(default)]
    pub completion_tokens: Option<u64>,
    #[serde(default)]
    pub total_tokens: Option<u64>,
    #[serde(default)]
    pub tps: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageWindow {
    Today,
    Last24h,
    Last72h,
}

impl UsageWindow {
    pub const ALL: [Self; 3] = [Self::Today, Self::Last24h, Self::Last72h];
    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "今日",
            Self::Last24h => "24小时",
            Self::Last72h => "72小时",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModelStats {
    pub model: String,
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub avg_tps: Option<f64>,
    pub avg_ttft_ms: Option<u64>,
    pub avg_total_ms: Option<u64>,
    pub last_ts_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSummary {
    pub requests: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub avg_tps: Option<f64>,
    pub avg_ttft_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bucket {
    pub start_ms: u64,
    pub label: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub tps_sum: f64,
    pub tps_count: u64,
}

impl Bucket {
    pub fn avg_tps(&self) -> Option<f64> {
        (self.tps_count > 0).then_some(self.tps_sum / self.tps_count as f64)
    }
}

impl UsageRecord {
    pub fn calc_tps(completion_tokens: Option<u64>, total_ms: u64, ttft_ms: Option<u64>) -> Option<f64> {
        let ct = completion_tokens? as f64;
        if ct <= 0.0 {
            return None;
        }
        let gen_ms = match ttft_ms {
            Some(ttft) if total_ms > ttft => total_ms - ttft,
            _ => total_ms,
        };
        if gen_ms == 0 {
            return None;
        }
        Some(ct / (gen_ms as f64 / 1000.0))
    }
}

pub fn usage_path() -> PathBuf {
    crate::config::Config::data_dir().join("gateway-usage.jsonl")
}

pub fn prune_records(records: &mut VecDeque<UsageRecord>, now_ms: u64) {
    // 记录的 ts 是响应头到达时间、入队却是流结束时间，长流会乱序入队；
    // 只从头部裁会因为头部有一条未过期的就停住，所以全量 retain。
    let min_ts = now_ms.saturating_sub(RETAIN_MS);
    records.retain(|r| r.ts_ms >= min_ts);
}

pub fn load_recent(now_ms: u64) -> VecDeque<UsageRecord> {
    let path = usage_path();
    let Ok(f) = std::fs::File::open(&path) else {
        return VecDeque::new();
    };
    let min_ts = now_ms.saturating_sub(RETAIN_MS);
    let mut out = VecDeque::new();
    for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
        let line = line.trim();
        if line.is_empty() { continue; }
        if let Ok(rec) = serde_json::from_str::<UsageRecord>(line) {
            if rec.ts_ms >= min_ts {
                out.push_back(rec);
            }
        }
    }
    out
}

pub fn append_record(rec: &UsageRecord) -> std::io::Result<()> {
    let path = usage_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    let mut line = serde_json::to_string(rec).unwrap_or_default();
    line.push('\n');
    f.write_all(line.as_bytes())
}

pub fn compact_file(records: &[UsageRecord]) -> std::io::Result<()> {
    let path = usage_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // 临时名带 pid+时间，避免两个实例/两次压缩互相踩同一个 tmp。
    let tmp = path.with_extension(format!("jsonl.tmp{}-{}", std::process::id(), crate::log::now_ms()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        for rec in records {
            let mut line = serde_json::to_string(rec).unwrap_or_default();
            line.push('\n');
            f.write_all(line.as_bytes())?;
        }
    }
    std::fs::rename(tmp, path)
}

pub fn window_start(window: UsageWindow, now_ms: u64) -> u64 {
    match window {
        UsageWindow::Today => local_day_start_ms(now_ms).unwrap_or(now_ms.saturating_sub(24 * 3600 * 1000)),
        UsageWindow::Last24h => now_ms.saturating_sub(24 * 3600 * 1000),
        UsageWindow::Last72h => now_ms.saturating_sub(RETAIN_MS),
    }
}

pub fn filter_window<'a>(records: &'a [UsageRecord], window: UsageWindow, now_ms: u64) -> Vec<&'a UsageRecord> {
    let start = window_start(window, now_ms);
    records.iter().filter(|r| r.ts_ms >= start && r.ts_ms <= now_ms).collect()
}

pub fn summarize(records: &[&UsageRecord]) -> UsageSummary {
    let mut s = UsageSummary::default();
    let mut tps_sum = 0.0;
    let mut tps_n = 0u64;
    let mut ttft_sum = 0u64;
    let mut ttft_n = 0u64;
    for r in records {
        s.requests += 1;
        s.prompt_tokens = s.prompt_tokens.saturating_add(r.prompt_tokens.unwrap_or(0));
        s.completion_tokens = s.completion_tokens.saturating_add(r.completion_tokens.unwrap_or(0));
        s.total_tokens = s.total_tokens.saturating_add(r.total_tokens.unwrap_or_else(|| r.prompt_tokens.unwrap_or(0).saturating_add(r.completion_tokens.unwrap_or(0))));
        if let Some(tps) = r.tps {
            tps_sum += tps;
            tps_n += 1;
        }
        if let Some(ttft) = r.ttft_ms {
            ttft_sum += ttft;
            ttft_n += 1;
        }
    }
    s.avg_tps = if tps_n > 0 { Some(tps_sum / tps_n as f64) } else { None };
    s.avg_ttft_ms = if ttft_n > 0 { Some(ttft_sum / ttft_n) } else { None };
    s
}

pub fn aggregate_by_model(records: &[&UsageRecord]) -> Vec<ModelStats> {
    let mut map: BTreeMap<String, ModelStats> = BTreeMap::new();
    let mut tps_sum: BTreeMap<String, (f64, u64)> = BTreeMap::new();
    let mut ttft_sum: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut total_sum: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for r in records {
        let e = map.entry(r.model.clone()).or_insert_with(|| ModelStats { model: r.model.clone(), ..Default::default() });
        e.requests += 1;
        e.prompt_tokens = e.prompt_tokens.saturating_add(r.prompt_tokens.unwrap_or(0));
        e.completion_tokens = e.completion_tokens.saturating_add(r.completion_tokens.unwrap_or(0));
        e.total_tokens = e.total_tokens.saturating_add(r.total_tokens.unwrap_or_else(|| r.prompt_tokens.unwrap_or(0).saturating_add(r.completion_tokens.unwrap_or(0))));
        e.last_ts_ms = e.last_ts_ms.max(r.ts_ms);
        if let Some(tps) = r.tps { let v = tps_sum.entry(r.model.clone()).or_default(); v.0 += tps; v.1 += 1; }
        if let Some(ttft) = r.ttft_ms { let v = ttft_sum.entry(r.model.clone()).or_default(); v.0 += ttft; v.1 += 1; }
        let v = total_sum.entry(r.model.clone()).or_default(); v.0 += r.total_ms; v.1 += 1;
    }
    for (k, (sum, n)) in tps_sum { if n > 0 { if let Some(e) = map.get_mut(&k) { e.avg_tps = Some(sum / n as f64); } } }
    for (k, (sum, n)) in ttft_sum { if n > 0 { if let Some(e) = map.get_mut(&k) { e.avg_ttft_ms = Some(sum / n); } } }
    for (k, (sum, n)) in total_sum { if n > 0 { if let Some(e) = map.get_mut(&k) { e.avg_total_ms = Some(sum / n); } } }
    let mut out: Vec<_> = map.into_values().collect();
    out.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens).then(b.requests.cmp(&a.requests)));
    out
}

pub fn bucket_records(records: &[&UsageRecord], window: UsageWindow, now_ms: u64) -> Vec<Bucket> {
    let start = window_start(window, now_ms);
    let bucket_ms = match window {
        UsageWindow::Today | UsageWindow::Last24h => 60 * 60 * 1000,
        UsageWindow::Last72h => 3 * 60 * 60 * 1000,
    };
    let mut buckets: Vec<Bucket> = Vec::new();
    let mut t = start / bucket_ms * bucket_ms;
    let end = now_ms;
    while t <= end {
        buckets.push(Bucket { start_ms: t, label: bucket_label(t, window), ..Default::default() });
        t += bucket_ms;
    }
    for r in records {
        if r.ts_ms < start || r.ts_ms > end { continue; }
        let idx = ((r.ts_ms - start / bucket_ms * bucket_ms) / bucket_ms) as usize;
        if let Some(b) = buckets.get_mut(idx) {
            b.prompt_tokens = b.prompt_tokens.saturating_add(r.prompt_tokens.unwrap_or(0));
            b.completion_tokens = b.completion_tokens.saturating_add(r.completion_tokens.unwrap_or(0));
            b.total_tokens = b.total_tokens.saturating_add(r.total_tokens.unwrap_or_else(|| r.prompt_tokens.unwrap_or(0).saturating_add(r.completion_tokens.unwrap_or(0))));
            if let Some(tps) = r.tps { b.tps_sum += tps; b.tps_count += 1; }
        }
    }
    buckets
}

fn bucket_label(ts_ms: u64, window: UsageWindow) -> String {
    if let Some((_, mo, d, hh, _mm)) = local_parts(ts_ms) {
        match window {
            UsageWindow::Last72h => format!("{mo:02}-{d:02} {hh:02}:00"),
            _ => format!("{hh:02}:00"),
        }
    } else {
        let secs = (ts_ms / 1000) as i64;
        let h = ((secs % 86_400) + 86_400) % 86_400 / 3600;
        format!("{h:02}:00")
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct SystemTime {
    w_year: u16,
    w_month: u16,
    w_day_of_week: u16,
    w_day: u16,
    w_hour: u16,
    w_minute: u16,
    w_second: u16,
    w_milliseconds: u16,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(lp: *mut SystemTime);
    fn GetSystemTime(lp: *mut SystemTime);
}

fn local_day_start_ms(now_ms: u64) -> Option<u64> {
    let (y, mo, d, _h, _m, _s) = local_ymd_hms(now_ms)?;
    // local midnight in local time -> convert by offset
    let offset = local_offset_ms()?;
    let days = days_from_civil(y as i64, mo as i64, d as i64)?;
    let utc_midnight = days * 86_400_000 - offset;
    Some(utc_midnight.max(0) as u64)
}

fn local_parts(ts_ms: u64) -> Option<(i32, u32, u32, u32, u32)> {
    let (y, mo, d, h, m, _s) = local_ymd_hms(ts_ms)?;
    Some((y, mo, d, h, m))
}

fn local_ymd_hms(ts_ms: u64) -> Option<(i32, u32, u32, u32, u32, u32)> {
    let offset = local_offset_ms()?;
    let local_ms = ts_ms as i64 + offset;
    if local_ms < 0 { return None; }
    Some(ymd_hms_from_unix_ms(local_ms as u64))
}

fn local_offset_ms() -> Option<i64> {
    #[cfg(windows)]
    unsafe {
        let mut local = SystemTime::default();
        let mut utc = SystemTime::default();
        GetLocalTime(&mut local);
        GetSystemTime(&mut utc);
        let l = ymd_hms_to_unix_ms(local.w_year as i32, local.w_month as u32, local.w_day as u32, local.w_hour as u32, local.w_minute as u32, local.w_second as u32)? as i64;
        let u = ymd_hms_to_unix_ms(utc.w_year as i32, utc.w_month as u32, utc.w_day as u32, utc.w_hour as u32, utc.w_minute as u32, utc.w_second as u32)? as i64;
        Some(l - u)
    }
    #[cfg(not(windows))]
    { None }
}

fn ymd_hms_from_unix_ms(ms: u64) -> (i32, u32, u32, u32, u32, u32) {
    let total_secs = (ms / 1000) as i64;
    let days = total_secs.div_euclid(86_400);
    let sod = total_secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let h = (sod / 3600) as u32;
    let mi = ((sod % 3600) / 60) as u32;
    let s = (sod % 60) as u32;
    (y, m, d, h, mi, s)
}

fn ymd_hms_to_unix_ms(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<u64> {
    let days = days_from_civil(y as i64, mo as i64, d as i64)?;
    let secs = days * 86_400 + h as i64 * 3600 + mi as i64 * 60 + s as i64;
    if secs < 0 { return None; }
    Some((secs as u64) * 1000)
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) { return None; }
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}


/// 从完整/尾部 JSON 文本里提取 usage。
pub fn parse_usage_from_json_bytes(bytes: &[u8]) -> (Option<u64>, Option<u64>, Option<u64>) {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(bytes) else { return (None, None, None); };
    parse_usage_value(&v)
}

/// 从响应尾部（可能只是截断的后段，不是完整 JSON）里抠出最后一个 `usage` 对象。
///
/// 用量在 JSON 靠尾部，保留尾巴 8KB 时按完整文档解析必然失败；这里按括号配平
/// 截出最后一个 usage 对象再解析。
pub fn parse_usage_from_json_tail(bytes: &[u8]) -> (Option<u64>, Option<u64>, Option<u64>) {
    let text = String::from_utf8_lossy(bytes);
    let Some(u) = text.rfind("\"usage\"") else { return (None, None, None); };
    let Some(open_rel) = text[u..].find('{') else { return (None, None, None); };
    let start = u + open_rel;
    let mut depth = 0i32;
    let mut in_str = false;
    let mut esc = false;
    for (i, ch) in text[start..].char_indices() {
        if in_str {
            if esc { esc = false; }
            else if ch == '\\' { esc = true; }
            else if ch == '"' { in_str = false; }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let obj = &text[start..start + i + ch.len_utf8()];
                    let doc = format!("{{\"usage\":{obj}}}");
                    return match serde_json::from_str::<serde_json::Value>(&doc) {
                        Ok(v) => parse_usage_value(&v),
                        Err(_) => (None, None, None),
                    };
                }
            }
            _ => {}
        }
    }
    (None, None, None)
}

/// 从 SSE 文本（可能只是尾部）里提取最后一个 usage。
pub fn parse_usage_from_sse_bytes(bytes: &[u8]) -> (Option<u64>, Option<u64>, Option<u64>) {
    let text = String::from_utf8_lossy(bytes);
    let mut last = (None, None, None);
    for line in text.lines() {
        let line = line.trim();
        let Some(data) = line.strip_prefix("data:") else { continue; };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" { continue; }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else { continue; };
        let got = parse_usage_value(&v);
        if got.0.is_some() || got.1.is_some() || got.2.is_some() {
            last = got;
        }
    }
    last
}

fn parse_usage_value(v: &serde_json::Value) -> (Option<u64>, Option<u64>, Option<u64>) {
    // OpenAI chat completions: usage.prompt_tokens/completion_tokens/total_tokens
    // OpenAI responses: response.usage.input_tokens/output_tokens/total_tokens or usage.*
    // Anthropic messages: usage.input_tokens/output_tokens ; message.usage...
    let usage = v.get("usage")
        .or_else(|| v.get("response").and_then(|r| r.get("usage")))
        .or_else(|| v.get("message").and_then(|m| m.get("usage")));
    if let Some(u) = usage {
        let prompt = u.get("prompt_tokens").or_else(|| u.get("input_tokens")).and_then(as_u64);
        let completion = u.get("completion_tokens").or_else(|| u.get("output_tokens")).and_then(as_u64);
        let total = u.get("total_tokens").and_then(as_u64).or_else(|| match (prompt, completion) { (Some(p), Some(c)) => Some(p.saturating_add(c)), _ => None });
        if prompt.is_some() || completion.is_some() || total.is_some() {
            return (prompt, completion, total);
        }
    }
    // Anthropic streaming: type=message_delta has usage.output_tokens, message_start has message.usage.input_tokens
    // Try top-level input/output if present.
    let prompt = v.get("input_tokens").and_then(as_u64);
    let completion = v.get("output_tokens").and_then(as_u64);
    let total = match (prompt, completion) { (Some(p), Some(c)) => Some(p+c), _ => None };
    (prompt, completion, total)
}

fn as_u64(v: &serde_json::Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_i64().and_then(|n| (n >= 0).then_some(n as u64)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_tps_uses_generation_window() {
        let tps = UsageRecord::calc_tps(Some(100), 3000, Some(1000)).unwrap();
        assert!((tps - 50.0).abs() < 0.001);
    }

    #[test]
    fn calc_tps_falls_back_to_total() {
        let tps = UsageRecord::calc_tps(Some(30), 2000, None).unwrap();
        assert!((tps - 15.0).abs() < 0.001);
    }

    #[test]
    fn parse_chat_json_usage() {
        let b = br#"{"id":"x","usage":{"prompt_tokens":10,"completion_tokens":20,"total_tokens":30}}"#;
        assert_eq!(parse_usage_from_json_bytes(b), (Some(10), Some(20), Some(30)));
    }

    #[test]
    fn parse_chat_sse_usage() {
        let b = b"data: {\"choices\":[]}\n\ndata: {\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3}}\n\ndata: [DONE]\n\n";
        assert_eq!(parse_usage_from_sse_bytes(b), (Some(1), Some(2), Some(3)));
    }



    #[test]
    fn window_filter_and_agg() {
        let now = 72 * 3600 * 1000 + 10_000;
        let recs = vec![
            UsageRecord { ts_ms: now - 1000, asked_model:"a".into(), model:"m1".into(), group:None, agent:"".into(), agent_name:"".into(), protocol:"chat-completions".into(), status:200, stream:false, total_ms:1000, ttft_ms:Some(200), prompt_tokens:Some(10), completion_tokens:Some(20), total_tokens:Some(30), tps:Some(25.0) },
            UsageRecord { ts_ms: now - 26*3600*1000, asked_model:"a".into(), model:"m1".into(), group:None, agent:"".into(), agent_name:"".into(), protocol:"chat-completions".into(), status:200, stream:false, total_ms:1000, ttft_ms:Some(200), prompt_tokens:Some(1), completion_tokens:Some(2), total_tokens:Some(3), tps:Some(2.5) },
        ];
        let w = filter_window(&recs, UsageWindow::Last24h, now);
        assert_eq!(w.len(), 1);
        let agg = aggregate_by_model(&w);
        assert_eq!(agg.len(), 1);
        assert_eq!(agg[0].total_tokens, 30);
    }
}

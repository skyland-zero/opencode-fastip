//! 协议转换：在下游请求格式与上游模型原生格式之间做最小必要映射。
//!
//! 目标不是覆盖所有字段，而是让混合协议路由组可用：同一个下游客户端
//! （常见是 chat-completions）可以命中只支持 responses/messages 的成员。
//! 同协议时不经过这里（直通）。
//!
//! responses <-> messages 没有直译：经 chat-completions 做中转枢纽两跳
//! （请求与非流式响应直接串联已有的转换函数；SSE 是两段状态机串联）。
//! 两跳会叠加两次有损映射的字段丢失，但形状与事件语义最终一致。

use serde_json::{json, Value};

/// 网关支持做转换的下游/上游协议对。
///
/// 四条是与 chat 的直译；responses <-> messages 经 chat 中转（两跳）。
pub fn can_translate(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("chat-completions", "responses")
            | ("responses", "chat-completions")
            | ("chat-completions", "messages")
            | ("messages", "chat-completions")
            | ("responses", "messages")
            | ("messages", "responses")
    )
}

/// 这对协议没有直译、需要经 chat-completions 中转两跳吗？
fn is_hub_pair(from: &str, to: &str) -> bool {
    matches!((from, to), ("responses", "messages") | ("messages", "responses"))
}

/// 中转枢纽协议。
const HUB_PROTOCOL: &str = "chat-completions";

/// 为成员挑一个上游协议：优先原生直通，否则选第一个可转换目标。
pub fn pick_upstream_protocol(
    native_supports: impl Fn(&str) -> bool,
    downstream: &str,
    recommended: &str,
    priority: &[String],
) -> Option<String> {
    if native_supports(downstream) {
        return Some(downstream.to_string());
    }
    // 与 `ModelEntry::best_api` 同一口径：用户配置的 protocol_priority 优先，
    // 推荐协议其次，最后才是硬编码兜底顺序（保证 advertised 与实际选择一致）。
    let mut candidates: Vec<String> = Vec::new();
    for p in priority {
        if !candidates.iter().any(|x| x == p) {
            candidates.push(p.clone());
        }
    }
    if !recommended.is_empty() && !candidates.iter().any(|x| x == recommended) {
        candidates.push(recommended.to_string());
    }
    for p in ["responses", "chat-completions", "messages"] {
        if !candidates.iter().any(|x| x == p) {
            candidates.push(p.to_string());
        }
    }
    for p in candidates {
        if native_supports(&p) && can_translate(downstream, &p) {
            return Some(p);
        }
    }
    None
}

/// 把请求体从下游协议转换成上游协议。`model` 由调用方之后覆盖。
pub fn translate_request(from: &str, to: &str, body: &Value) -> Result<Value, String> {
    if from == to {
        return Ok(body.clone());
    }
    match (from, to) {
        ("chat-completions", "responses") => chat_to_responses(body),
        ("responses", "chat-completions") => responses_to_chat(body),
        ("chat-completions", "messages") => chat_to_messages(body),
        ("messages", "chat-completions") => messages_to_chat(body),
        // 两跳：responses -> chat -> messages（反向同理）。
        ("responses", "messages") => {
            let chat = responses_to_chat(body)?;
            chat_to_messages(&chat)
        }
        ("messages", "responses") => {
            let chat = messages_to_chat(body)?;
            chat_to_responses(&chat)
        }
        _ => Err(format!("不支持的协议转换: {from} -> {to}")),
    }
}

/// 把非流式 JSON 响应从上游协议转换回下游协议。
pub fn translate_response_json(from: &str, to: &str, body: &Value) -> Result<Value, String> {
    if from == to {
        return Ok(body.clone());
    }
    match (from, to) {
        ("responses", "chat-completions") => responses_resp_to_chat(body),
        ("chat-completions", "responses") => chat_resp_to_responses(body),
        ("messages", "chat-completions") => messages_resp_to_chat(body),
        ("chat-completions", "messages") => chat_resp_to_messages(body),
        ("responses", "messages") => {
            let chat = responses_resp_to_chat(body)?;
            chat_resp_to_messages(&chat)
        }
        ("messages", "responses") => {
            let chat = messages_resp_to_chat(body)?;
            chat_resp_to_responses(&chat)
        }
        _ => Err(format!("不支持的响应协议转换: {from} -> {to}")),
    }
}

/// 把上游 SSE 数据块（可能包含多行/多个 data: 事件）转换为下游协议 SSE。
/// 返回 (转换后的字节, 是否看到完成信号)。
pub fn translate_sse_chunk(
    from: &str,
    to: &str,
    buf: &mut SseState,
    chunk: &[u8],
) -> Vec<u8> {
    if from == to {
        return chunk.to_vec();
    }
    // 两跳：第一跳在本状态机里把上游事件译成 chat 的 SSE 字节，
    // 第二跳状态机再译成下游协议。chat chunk 是两边都懂的中间形状。
    if is_hub_pair(from, to) {
        let mid = translate_sse_chunk(from, HUB_PROTOCOL, buf, chunk);
        let hop2 = buf.hop2.get_or_insert_with(|| Box::new(SseState::default()));
        return translate_sse_chunk(HUB_PROTOCOL, to, hop2, &mid);
    }
    buf.push(chunk);
    let mut out = Vec::new();
    while let Some(event) = buf.next_event() {
        let converted = translate_sse_event(from, to, buf, &event);
        for line in converted {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(b"\n\n");
        }
    }
    out
}

#[derive(Default)]
pub struct SseState {
    buffer: String,
    pub done: bool,
    pub saw_role: bool,
    pub id: String,
    pub model: String,
    pub created: u64,
    pub next_tool_index: usize,
    pub tool_call_indices: std::collections::BTreeMap<String, usize>,
    // chat -> responses direction
    pub resp_started: bool,
    pub resp_msg_open: bool,
    pub resp_text_open: bool,
    pub resp_msg_id: String,
    pub resp_text_buf: String,
    pub resp_tool_calls: std::collections::BTreeMap<usize, (String, String, String)>, // idx -> (id,name,args)
    pub resp_tool_open: std::collections::BTreeSet<usize>,
    /// finish 已到但 usage 还没到（OpenAI 把 usage 放在单独的尾 chunk）：
    /// 先把条目收好，`response.completed` 等 usage 或 [DONE] 再发。
    pub resp_pending_finish: Option<String>,
    pub resp_pending_usage: Option<Value>,
    pub resp_items_closed: bool,
    // chat -> messages direction
    pub anth_started: bool,
    pub anth_closed: bool,
    pub anth_text_block: Option<usize>,
    /// chat tool index -> (call_id, name, anthropic block 索引；usize::MAX = 还没开块)
    pub anth_tool_blocks: std::collections::BTreeMap<usize, (String, String, usize)>,
    pub anth_next_block: usize,
    pub anth_open_blocks: std::collections::BTreeSet<usize>,
    pub anth_pending_finish: Option<String>,
    pub anth_input_tokens: u64,
    pub anth_output_tokens: u64,
    /// messages -> chat 方向从 message_start 抄下来的输入 token 数。
    pub input_tokens: u64,
    /// 跨 chunk 切断的 UTF-8 尾巴。
    pending_bytes: Vec<u8>,
    /// 两跳转换（responses <-> messages 经 chat）时，第二跳的状态机。
    /// 本地字段管第一跳（上游协议 -> chat），hop2 管第二跳（chat -> 下游协议）。
    hop2: Option<Box<SseState>>,
}

impl SseState {
    /// 增量解码：chunk 可能在多字节字符中间切断（TCP 分片），尾巴留到下一块拼，
    /// 否则中文输出会被打成替换字符。真正非法的字节才替换成 U+FFFD。
    pub fn push(&mut self, chunk: &[u8]) {
        self.pending_bytes.extend_from_slice(chunk);
        loop {
            match std::str::from_utf8(&self.pending_bytes) {
                Ok(s) => {
                    self.buffer.push_str(s);
                    self.pending_bytes.clear();
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        let s = String::from_utf8_lossy(&self.pending_bytes[..valid]).into_owned();
                        self.buffer.push_str(&s);
                    }
                    match e.error_len() {
                        // 不完整序列在尾部：留着等下一块。
                        None => {
                            self.pending_bytes.drain(..valid);
                            break;
                        }
                        Some(bad) => {
                            self.buffer.push('\u{FFFD}');
                            let drop_n = (valid + bad).min(self.pending_bytes.len());
                            self.pending_bytes.drain(..drop_n);
                            if self.pending_bytes.is_empty() {
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    /// 流结束时把残余的未解码尾巴按 lossy 落进缓冲。
    pub fn flush_pending(&mut self) {
        if !self.pending_bytes.is_empty() {
            let s = String::from_utf8_lossy(&self.pending_bytes).into_owned();
            self.buffer.push_str(&s);
            self.pending_bytes.clear();
        }
    }

    pub fn next_event(&mut self) -> Option<String> {
        // SSE events separated by blank line
        loop {
            // normalize \r\n
            if let Some(pos) = self.buffer.find("\n\n") {
                let block = self.buffer[..pos].to_string();
                self.buffer = self.buffer[pos + 2..].to_string();
                let data = extract_sse_data(&block);
                if let Some(d) = data {
                    return Some(d);
                }
                // empty/only comments; continue
                continue;
            }
            // also handle \r\n\r\n
            if let Some(pos) = self.buffer.find("\r\n\r\n") {
                let block = self.buffer[..pos].to_string();
                self.buffer = self.buffer[pos + 4..].to_string();
                let data = extract_sse_data(&block);
                if let Some(d) = data {
                    return Some(d);
                }
                continue;
            }
            // 永不结尾的事件不能无限吃内存：超限时丢掉最旧的一段，对齐到行边界。
            const MAX_BUFFER: usize = 1024 * 1024;
            if self.buffer.len() > MAX_BUFFER {
                match self.buffer.rfind('\n') {
                    Some(pos) if pos > 0 => {
                        self.buffer.drain(..=pos);
                    }
                    _ => self.buffer.clear(),
                }
            }
            return None;
        }
    }
}

fn extract_sse_data(block: &str) -> Option<String> {
    let mut data_lines: Vec<String> = Vec::new();
    for line in block.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(v) = line.strip_prefix("data:") {
            let v = v.strip_prefix(' ').unwrap_or(v);
            data_lines.push(v.to_string());
        }
        // ignore event:, id:, retry:, comments
    }
    if data_lines.is_empty() {
        None
    } else {
        Some(data_lines.join("\n"))
    }
}

fn sse_data(v: &Value) -> String {
    format!("data: {}", v)
}

fn translate_sse_event(from: &str, to: &str, st: &mut SseState, data: &str) -> Vec<String> {
    if data.trim() == "[DONE]" {
        match (from, to) {
            ("chat-completions", "responses") => {
                if st.done { return vec![]; }
                return chat_done_to_responses(st);
            }
            ("chat-completions", "messages") => {
                if st.anth_closed { return vec![]; }
                return anth_finish(st);
            }
            _ => {
                // 完成事件已发过时别再重复 [DONE]（部分上游在 response.completed 后还补一个）。
                if st.done { return vec![]; }
                st.done = true;
                return vec!["data: [DONE]".to_string()];
            }
        }
    }
    let Ok(v) = serde_json::from_str::<Value>(data) else {
        // passthrough unknown payload
        return vec![format!("data: {}", data)];
    };
    match (from, to) {
        ("responses", "chat-completions") => responses_event_to_chat(st, &v),
        ("chat-completions", "responses") => chat_event_to_responses(st, &v),
        ("messages", "chat-completions") => messages_event_to_chat(st, &v),
        ("chat-completions", "messages") => chat_event_to_messages(st, &v),
        _ => vec![sse_data(&v)],
    }
}

fn resp_event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {}", data)
}

fn chat_event_to_responses(st: &mut SseState, v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(id) = v.get("id").and_then(|s| s.as_str()) { if !id.is_empty() { st.id = id.to_string(); } }
    if let Some(m) = v.get("model").and_then(|s| s.as_str()) { if !m.is_empty() { st.model = m.to_string(); } }
    if let Some(c) = v.get("created").and_then(|n| n.as_u64()) { if c > 0 { st.created = c; } }

    if !st.resp_started {
        st.resp_started = true;
        let resp = json!({
            "type":"response.created",
            "response":{
                "id": if st.id.is_empty() { format!("resp_{}", crate::log::now_ms()) } else { st.id.clone() },
                "object":"response",
                "created_at": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                "model": st.model.clone(),
                "status":"in_progress",
                "output":[]
            }
        });
        out.push(resp_event("response.created", &resp));
    }

    let choice = v.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
    let Some(choice) = choice else {
        // 只有 usage 的尾 chunk（finish 之后）：把欠的 response.completed 补上，
        // 否则下游 Responses 客户端只会看到 usage=null 时的零值。
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()).cloned() {
            if let Some(finish) = st.resp_pending_finish.take() {
                out.extend(emit_resp_completed(st, &finish, Some(&u)));
            } else {
                st.resp_pending_usage = Some(u);
            }
        }
        return out;
    };
    let delta = choice.get("delta").cloned().unwrap_or_default();
    let finish = choice.get("finish_reason").and_then(|s| s.as_str());

    // text content
    if let Some(text) = delta.get("content").and_then(|s| s.as_str()) {
        if !text.is_empty() {
            if !st.resp_msg_open {
                st.resp_msg_open = true;
                st.resp_msg_id = format!("msg_{}", crate::log::now_ms());
                out.push(resp_event("response.output_item.added", &json!({
                    "type":"response.output_item.added",
                    "output_index":0,
                    "item":{"type":"message","id":st.resp_msg_id.clone(),"role":"assistant","status":"in_progress","content":[]}
                })));
            }
            if !st.resp_text_open {
                st.resp_text_open = true;
                out.push(resp_event("response.content_part.added", &json!({
                    "type":"response.content_part.added",
                    "output_index":0,
                    "content_index":0,
                    "part":{"type":"output_text","text":""}
                })));
            }
            st.resp_text_buf.push_str(text);
            out.push(resp_event("response.output_text.delta", &json!({
                "type":"response.output_text.delta",
                "output_index":0,
                "content_index":0,
                "delta":text
            })));
        }
    }

    // tool calls
    if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
        for tc in tcs {
            let idx = tc.get("index").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
            let entry = st.resp_tool_calls.entry(idx).or_insert_with(|| (String::new(), String::new(), String::new()));
            if let Some(id) = tc.get("id").and_then(|s| s.as_str()) { if !id.is_empty() { entry.0 = id.to_string(); } }
            if let Some(f) = tc.get("function") {
                if let Some(name) = f.get("name").and_then(|s| s.as_str()) { if !name.is_empty() { entry.1 = name.to_string(); } }
                if let Some(args) = f.get("arguments").and_then(|s| s.as_str()) { entry.2.push_str(args); }
            }
            if !st.resp_tool_open.contains(&idx) && !entry.0.is_empty() && !entry.1.is_empty() {
                st.resp_tool_open.insert(idx);
                out.push(resp_event("response.output_item.added", &json!({
                    "type":"response.output_item.added",
                    "output_index": (idx as i64) + 1,
                    "item":{"type":"function_call","id":format!("fc_{}", entry.0),"call_id":entry.0.clone(),"name":entry.1.clone(),"arguments":"","status":"in_progress"}
                })));
            }
            if let Some(args) = tc.get("function").and_then(|f| f.get("arguments")).and_then(|s| s.as_str()) {
                if !args.is_empty() && !entry.0.is_empty() {
                    out.push(resp_event("response.function_call_arguments.delta", &json!({
                        "type":"response.function_call_arguments.delta",
                        "output_index": (idx as i64) + 1,
                        "call_id": entry.0.clone(),
                        "delta": args
                    })));
                }
            }
        }
    }

    // finish
    if let Some(_finish) = finish {
        out.extend(chat_finish_to_responses(st, v, finish.unwrap_or("stop")));
    }

    out
}

/// 收尾已打开的条目（text/message/tool 的 done 事件）；只做一次。
fn close_resp_items(st: &mut SseState) -> Vec<String> {
    if st.resp_items_closed {
        return Vec::new();
    }
    st.resp_items_closed = true;
    let mut out = Vec::new();
    if st.resp_text_open {
        out.push(resp_event("response.output_text.done", &json!({
            "type":"response.output_text.done","output_index":0,"content_index":0,"text":st.resp_text_buf.clone()
        })));
        out.push(resp_event("response.content_part.done", &json!({
            "type":"response.content_part.done","output_index":0,"content_index":0,"part":{"type":"output_text","text":st.resp_text_buf.clone()}
        })));
        st.resp_text_open = false;
    }
    if st.resp_msg_open {
        out.push(resp_event("response.output_item.done", &json!({
            "type":"response.output_item.done","output_index":0,
            "item":{"type":"message","id":st.resp_msg_id.clone(),"role":"assistant","status":"completed","content":[{"type":"output_text","text":st.resp_text_buf.clone()}]}
        })));
        st.resp_msg_open = false;
    }
    // finalize tool calls
    let mut tool_indices: Vec<usize> = st.resp_tool_calls.keys().cloned().collect();
    tool_indices.sort();
    for idx in tool_indices {
        if let Some((id,name,args)) = st.resp_tool_calls.get(&idx).cloned() {
            out.push(resp_event("response.function_call_arguments.done", &json!({
                "type":"response.function_call_arguments.done","output_index": (idx as i64)+1,"call_id":id.clone(),"arguments":args.clone()
            })));
            out.push(resp_event("response.output_item.done", &json!({
                "type":"response.output_item.done","output_index": (idx as i64)+1,
                "item":{"type":"function_call","id":format!("fc_{}", id),"call_id":id,"name":name,"arguments":args,"status":"completed"}
            })));
        }
    }

    out
}

/// 发出真正的 `response.completed`（含 usage）并以 [DONE] 收尾。
fn emit_resp_completed(st: &mut SseState, finish: &str, usage: Option<&Value>) -> Vec<String> {
    let mut out = Vec::new();
    let status = match finish { "length" => "incomplete", _ => "completed" };
    let mut resp = json!({
        "type":"response.completed",
        "response":{
            "id": if st.id.is_empty() { format!("resp_{}", crate::log::now_ms()) } else { st.id.clone() },
            "object":"response",
            "created_at": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
            "model": st.model.clone(),
            "status": status,
            "output":[]
        }
    });
    if let Some(u) = usage {
        resp["response"]["usage"] = json!({
            "input_tokens": u.get("prompt_tokens").cloned().unwrap_or(json!(0)),
            "output_tokens": u.get("completion_tokens").cloned().unwrap_or(json!(0)),
            "total_tokens": u.get("total_tokens").cloned().unwrap_or(json!(0))
        });
    }
    out.push(resp_event("response.completed", &resp));
    st.done = true;
    out.push("data: [DONE]".to_string());
    out
}

/// finish 到达时的收尾：条目立刻收好；usage 在同一 chunk 就带 completed，
/// 不在则先欠着（等 usage-only 尾 chunk 或 [DONE] 时补发）。
fn chat_finish_to_responses(st: &mut SseState, v: &Value, finish: &str) -> Vec<String> {
    let mut out = close_resp_items(st);
    match v.get("usage").filter(|u| !u.is_null()) {
        Some(u) => {
            let u = u.clone();
            out.extend(emit_resp_completed(st, finish, Some(&u)));
        }
        None => {
            st.resp_pending_finish = Some(finish.to_string());
        }
    }
    out
}

fn chat_done_to_responses(st: &mut SseState) -> Vec<String> {
    if st.done {
        return vec![];
    }
    // 上游没给 finish 就直接结束：条目收好，completed 用上欠的 usage 补发。
    let mut out = Vec::new();
    if !st.resp_items_closed {
        out.extend(close_resp_items(st));
    }
    let finish = st.resp_pending_finish.take().unwrap_or_else(|| "stop".to_string());
    let usage = st.resp_pending_usage.take();
    out.extend(emit_resp_completed(st, &finish, usage.as_ref()));
    out
}

fn responses_event_to_chat(st: &mut SseState, v: &Value) -> Vec<String> {
    let typ = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match typ {
        "response.created" => {
            if let Some(r) = v.get("response") {
                if let Some(id) = r.get("id").and_then(|s| s.as_str()) { st.id = id.to_string(); }
                if let Some(m) = r.get("model").and_then(|s| s.as_str()) { st.model = m.to_string(); }
                if let Some(c) = r.get("created_at").and_then(|n| n.as_u64()) { st.created = c; }
            }
            let chunk = json!({
                "id": if st.id.is_empty() { json!(format!("chatcmpl_{}", crate::log::now_ms())) } else { json!(st.id.clone()) },
                "object": "chat.completion.chunk",
                "created": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                "model": st.model.clone(),
                "choices": [{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]
            });
            st.saw_role = true;
            vec![sse_data(&chunk)]
        }
        "response.output_text.delta" => {
            let delta = v.get("delta").and_then(|d| d.as_str()).unwrap_or("");
            if delta.is_empty() { return vec![]; }
            let chunk = json!({
                "id": if st.id.is_empty() { json!("chatcmpl") } else { json!(st.id.clone()) },
                "object": "chat.completion.chunk",
                "created": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                "model": st.model.clone(),
                "choices": [{"index":0,"delta":{"content": delta},"finish_reason":null}]
            });
            vec![sse_data(&chunk)]
        }
        "response.output_item.added" => {
            let item = v.get("item").cloned().unwrap_or_default();
            if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                let call_id = item.get("call_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
                let name = item.get("name").and_then(|s| s.as_str()).unwrap_or("").to_string();
                let idx = st.next_tool_index;
                st.next_tool_index += 1;
                st.tool_call_indices.insert(call_id.clone(), idx);
                let chunk = json!({
                    "id": if st.id.is_empty() { json!("chatcmpl") } else { json!(st.id.clone()) },
                    "object":"chat.completion.chunk",
                    "created": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                    "model": st.model.clone(),
                    "choices":[{"index":0,"delta":{"tool_calls":[{"index":idx,"id":call_id,"type":"function","function":{"name":name,"arguments":""}}]},"finish_reason":null}]
                });
                return vec![sse_data(&chunk)];
            }
            vec![]
        }
        "response.function_call_arguments.delta" => {
            let delta = v.get("delta").and_then(|d| d.as_str()).unwrap_or("");
            let call_id = v.get("call_id").and_then(|s| s.as_str()).unwrap_or("").to_string();
            let idx = st.tool_call_indices.get(&call_id).copied().unwrap_or(0);
            let chunk = json!({
                "id": if st.id.is_empty() { json!("chatcmpl") } else { json!(st.id.clone()) },
                "object":"chat.completion.chunk",
                "created": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                "model": st.model.clone(),
                "choices":[{"index":0,"delta":{"tool_calls":[{"index":idx,"function":{"arguments":delta}}]},"finish_reason":null}]
            });
            vec![sse_data(&chunk)]
        }
        "response.completed" | "response.incomplete" => {
            let resp = v.get("response").cloned().unwrap_or_default();
            let has_tool = resp.get("output").and_then(|o| o.as_array()).map(|a| a.iter().any(|i| i.get("type").and_then(|t| t.as_str()) == Some("function_call"))).unwrap_or(false);
            // incomplete = 被 max_tokens 等截断：给下游一个 length 的 finish，别让它干等。
            let finish = if typ == "response.incomplete" { "length" } else if has_tool { "tool_calls" } else { "stop" };
            let usage = resp.get("usage").cloned();
            let mut chunk = json!({
                "id": if st.id.is_empty() { resp.get("id").cloned().unwrap_or(json!("chatcmpl")) } else { json!(st.id.clone()) },
                "object":"chat.completion.chunk",
                "created": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                "model": resp.get("model").cloned().unwrap_or(json!(st.model.clone())),
                "choices":[{"index":0,"delta":{},"finish_reason":finish}]
            });
            if let Some(u) = usage {
                chunk["usage"] = json!({
                    "prompt_tokens": u.get("input_tokens").cloned().unwrap_or(json!(0)),
                    "completion_tokens": u.get("output_tokens").cloned().unwrap_or(json!(0)),
                    "total_tokens": u.get("total_tokens").cloned().unwrap_or(json!(0)),
                });
            }
            st.done = true;
            vec![sse_data(&chunk), "data: [DONE]".to_string()]
        }
        "response.failed" | "error" => {
            let msg = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str())
                .or_else(|| v.get("response").and_then(|r| r.get("error")).and_then(|e| e.get("message")).and_then(|m| m.as_str()))
                .unwrap_or("upstream error");
            let chunk = json!({
                "id": if st.id.is_empty() { json!("chatcmpl") } else { json!(st.id.clone()) },
                "object":"chat.completion.chunk",
                "created": if st.created == 0 { crate::log::now_ms()/1000 } else { st.created },
                "model": st.model.clone(),
                "choices":[{"index":0,"delta":{"content": format!("\n[error] {msg}")},"finish_reason":"stop"}]
            });
            st.done = true;
            vec![sse_data(&chunk), "data: [DONE]".to_string()]
        }
        _ => vec![],
    }
}

fn messages_event_to_chat(st: &mut SseState, v: &Value) -> Vec<String> {
    let typ = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    match typ {
        "message_start" => {
            if let Some(m) = v.get("message") {
                if let Some(id) = m.get("id").and_then(|s| s.as_str()) { st.id = id.to_string(); }
                if let Some(model) = m.get("model").and_then(|s| s.as_str()) { st.model = model.to_string(); }
                // 抄下输入 token 数，message_delta 时别再写死 0。
                if let Some(u) = m.get("usage") {
                    st.input_tokens = u.get("input_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
                }
            }
            let chunk = json!({"id":st.id.clone(),"object":"chat.completion.chunk","created":crate::log::now_ms()/1000,"model":st.model.clone(),"choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]});
            st.saw_role = true;
            vec![sse_data(&chunk)]
        }
        "content_block_start" => {
            if let Some(cb) = v.get("content_block") {
                if cb.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                    let idx = st.next_tool_index; st.next_tool_index += 1;
                    let id = cb.get("id").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    st.tool_call_indices.insert(id.clone(), idx);
                    let chunk = json!({"id":st.id.clone(),"object":"chat.completion.chunk","created":crate::log::now_ms()/1000,"model":st.model.clone(),"choices":[{"index":0,"delta":{"tool_calls":[{"index":idx,"id":id,"type":"function","function":{"name":cb.get("name").and_then(|s|s.as_str()).unwrap_or(""),"arguments":""}}]},"finish_reason":null}]});
                    return vec![sse_data(&chunk)];
                }
            }
            vec![]
        }
        "content_block_delta" => {
            if let Some(d) = v.get("delta") {
                match d.get("type").and_then(|t| t.as_str()) {
                    Some("text_delta") => {
                        let t = d.get("text").and_then(|s| s.as_str()).unwrap_or("");
                        let chunk = json!({"id":st.id.clone(),"object":"chat.completion.chunk","created":crate::log::now_ms()/1000,"model":st.model.clone(),"choices":[{"index":0,"delta":{"content":t},"finish_reason":null}]});
                        return vec![sse_data(&chunk)];
                    }
                    Some("input_json_delta") => {
                        let t = d.get("partial_json").and_then(|s| s.as_str()).unwrap_or("");
                        let idx = st.next_tool_index.saturating_sub(1);
                        let chunk = json!({"id":st.id.clone(),"object":"chat.completion.chunk","created":crate::log::now_ms()/1000,"model":st.model.clone(),"choices":[{"index":0,"delta":{"tool_calls":[{"index":idx,"function":{"arguments":t}}]},"finish_reason":null}]});
                        return vec![sse_data(&chunk)];
                    }
                    _ => {}
                }
            }
            vec![]
        }
        "message_delta" => {
            let stop = v.get("delta").and_then(|d| d.get("stop_reason")).and_then(|s| s.as_str());
            let finish = match stop { Some("end_turn")|Some("stop_sequence") => "stop", Some("max_tokens")=>"length", Some("tool_use")=>"tool_calls", _=>"stop" };
            let mut chunk = json!({"id":st.id.clone(),"object":"chat.completion.chunk","created":crate::log::now_ms()/1000,"model":st.model.clone(),"choices":[{"index":0,"delta":{},"finish_reason":finish}]});
            if let Some(u) = v.get("usage") { let out_tok = u.get("output_tokens").and_then(|n| n.as_u64()).unwrap_or(0); chunk["usage"] = json!({"prompt_tokens":st.input_tokens,"completion_tokens":out_tok,"total_tokens":st.input_tokens.saturating_add(out_tok)}); }
            vec![sse_data(&chunk)]
        }
        "message_stop" => { st.done = true; vec!["data: [DONE]".to_string()] }
        _ => vec![]
    }
}


fn anth_event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}")
}

fn anth_close_block(st: &mut SseState, out: &mut Vec<String>, idx: usize) {
    if st.anth_open_blocks.remove(&idx) {
        out.push(anth_event("content_block_stop", &json!({"type":"content_block_stop","index":idx})));
    }
    if st.anth_text_block == Some(idx) {
        st.anth_text_block = None;
    }
}

fn anth_close_all(st: &mut SseState, out: &mut Vec<String>) {
    let open: Vec<usize> = st.anth_open_blocks.iter().cloned().collect();
    for idx in open {
        anth_close_block(st, out, idx);
    }
}

/// chat 流的终态合成：关块 -> message_delta（带 stop_reason/usage）-> message_stop。
/// finish 已到只是 usage 没到时由这里（或 usage 尾 chunk）触发，只发一次。
fn anth_finish(st: &mut SseState) -> Vec<String> {
    if st.anth_closed || !st.anth_started {
        return vec![];
    }
    let mut out = Vec::new();
    anth_close_all(st, &mut out);
    let finish = st.anth_pending_finish.take().unwrap_or_else(|| "stop".to_string());
    let stop_reason = match finish.as_str() {
        "length" => "max_tokens",
        "tool_calls" => "tool_use",
        "content_filter" => "stop_sequence",
        _ => "end_turn",
    };
    out.push(anth_event(
        "message_delta",
        &json!({"type":"message_delta","delta":{"stop_reason":stop_reason,"stop_sequence":null},"usage":{"output_tokens":st.anth_output_tokens}}),
    ));
    out.push(anth_event("message_stop", &json!({"type":"message_stop"})));
    st.anth_closed = true;
    st.done = true;
    out
}

/// chat-completions 的 SSE chunk -> Anthropic Messages 事件流。
fn chat_event_to_messages(st: &mut SseState, v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(id) = v.get("id").and_then(|s| s.as_str()) { if !id.is_empty() { st.id = id.to_string(); } }
    if let Some(m) = v.get("model").and_then(|s| s.as_str()) { if !m.is_empty() { st.model = m.to_string(); } }
    if let Some(c) = v.get("created").and_then(|n| n.as_u64()) { if c > 0 { st.created = c; } }

    if !st.anth_started {
        st.anth_started = true;
        out.push(anth_event("message_start", &json!({
            "type":"message_start",
            "message":{
                "id": if st.id.is_empty() { format!("msg_{}", crate::log::now_ms()) } else { st.id.clone() },
                "type":"message","role":"assistant","model":st.model.clone(),"content":[],
                "stop_reason":null,"stop_sequence":null,
                "usage":{"input_tokens":st.anth_input_tokens,"output_tokens":0}
            }
        })));
    }

    // usage 可能在 finish 同 chunk，也可能在尾 chunk；记下来，先到的不急着收尾。
    let has_usage = v.get("usage").filter(|u| !u.is_null()).is_some();
    if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
        st.anth_input_tokens = u.get("prompt_tokens").and_then(|n| n.as_u64()).unwrap_or(st.anth_input_tokens);
        st.anth_output_tokens = u.get("completion_tokens").and_then(|n| n.as_u64()).unwrap_or(st.anth_output_tokens);
        if st.anth_pending_finish.is_some() {
            out.extend(anth_finish(st));
            return out;
        }
    }

    let Some(choice) = v.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first()) else {
        return out;
    };
    let delta = choice.get("delta").cloned().unwrap_or_default();

    if let Some(text) = delta.get("content").and_then(|s| s.as_str()).filter(|s| !s.is_empty()) {
        let text = text.to_string();
        if st.anth_text_block.is_none() {
            anth_close_all(st, &mut out);
            let idx = st.anth_next_block;
            st.anth_next_block += 1;
            st.anth_text_block = Some(idx);
            st.anth_open_blocks.insert(idx);
            out.push(anth_event("content_block_start", &json!({"type":"content_block_start","index":idx,"content_block":{"type":"text","text":""}})));
        }
        let idx = st.anth_text_block.unwrap_or(0);
        out.push(anth_event("content_block_delta", &json!({"type":"content_block_delta","index":idx,"delta":{"type":"text_delta","text":text}})));
    }

    if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
        for tc in tcs {
            let cidx = tc.get("index").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
            {
                let entry = st
                    .anth_tool_blocks
                    .entry(cidx)
                    .or_insert_with(|| (String::new(), String::new(), usize::MAX));
                if let Some(id) = tc.get("id").and_then(|s| s.as_str()) {
                    if !id.is_empty() { entry.0 = id.to_string(); }
                }
                if let Some(name) = tc.get("function").and_then(|f| f.get("name")).and_then(|s| s.as_str()) {
                    if !name.is_empty() { entry.1.push_str(name); }
                }
            }
            let (call_id, name, block_idx) = st
                .anth_tool_blocks
                .get(&cidx)
                .cloned()
                .unwrap_or_default();
            if block_idx == usize::MAX && !call_id.is_empty() && !name.is_empty() {
                if let Some(tidx) = st.anth_text_block {
                    anth_close_block(st, &mut out, tidx);
                }
                let bidx = st.anth_next_block;
                st.anth_next_block += 1;
                if let Some(entry) = st.anth_tool_blocks.get_mut(&cidx) {
                    entry.2 = bidx;
                }
                st.anth_open_blocks.insert(bidx);
                out.push(anth_event("content_block_start", &json!({"type":"content_block_start","index":bidx,"content_block":{"type":"tool_use","id":call_id,"name":name,"input":{}}})));
            }
            if let Some(args) = tc.get("function").and_then(|f| f.get("arguments")).and_then(|s| s.as_str()) {
                if !args.is_empty() {
                    let bidx = st.anth_tool_blocks.get(&cidx).map(|e| e.2).unwrap_or(usize::MAX);
                    if bidx != usize::MAX {
                        out.push(anth_event("content_block_delta", &json!({"type":"content_block_delta","index":bidx,"delta":{"type":"input_json_delta","partial_json":args}})));
                    }
                }
            }
        }
    }

    if let Some(finish) = choice.get("finish_reason").and_then(|s| s.as_str()) {
        let finish = finish.to_string();
        anth_close_all(st, &mut out);
        st.anth_pending_finish = Some(finish);
        if has_usage {
            out.extend(anth_finish(st));
        }
    }
    out
}

/// 上游流结束时的收尾：把残余缓冲当最后一个事件处理，再按方向合成终态。
/// 没有这步，结尾没跟空行的事件会被静默丢掉、下游也等不到终止信号。
pub fn finish_sse(from: &str, to: &str, st: &mut SseState) -> Vec<u8> {
    if from == to {
        return Vec::new();
    }
    // 两跳收尾：先让第一跳吐完（残余事件 + 终止合成，如 [DONE]），
    // 把这段中间字节喂进第二跳，再让第二跳自己收尾。顺序不能反。
    if is_hub_pair(from, to) {
        let mid = finish_sse(from, HUB_PROTOCOL, st);
        let mut out = {
            let hop2 = st.hop2.get_or_insert_with(|| Box::new(SseState::default()));
            translate_sse_chunk(HUB_PROTOCOL, to, hop2, &mid)
        };
        let hop2 = st.hop2.as_mut().expect("刚插入的 hop2");
        out.extend(finish_sse(HUB_PROTOCOL, to, hop2));
        return out;
    }
    st.flush_pending();
    let mut lines: Vec<String> = Vec::new();
    while let Some(event) = st.next_event() {
        lines.extend(translate_sse_event(from, to, st, &event));
    }
    if !st.buffer.trim().is_empty() {
        let tail = st.buffer.clone();
        if let Some(data) = extract_sse_data(&tail) {
            lines.extend(translate_sse_event(from, to, st, &data));
        }
        st.buffer.clear();
    }
    match (from, to) {
        ("chat-completions", "responses") if !st.done => {
            lines.extend(chat_done_to_responses(st));
        }
        ("chat-completions", "messages") if !st.anth_closed => {
            lines.extend(anth_finish(st));
        }
        ("responses", "chat-completions") | ("messages", "chat-completions") if !st.done => {
            st.done = true;
            lines.push("data: [DONE]".to_string());
        }
        _ => {}
    }
    let mut out = Vec::new();
    for line in &lines {
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\n\n");
    }
    out
}

/// chat 的 tool_choice（字符串或嵌套 `{type:function,function:{name}}`）→ responses 形状（扁平 `{type:function,name}`）。
/// 原样克隆嵌套形状发给 responses 上游会被 400 拒绝（实测）。
fn tool_choice_to_responses(tc: &Value) -> Value {
    if tc.is_string() {
        return tc.clone();
    }
    let name = tc
        .get("function")
        .and_then(|f| f.get("name"))
        .or_else(|| tc.get("name"));
    match name {
        Some(n) => json!({"type": "function", "name": n}),
        None => tc.clone(),
    }
}

/// responses 形状（`{type:function,name}`）→ chat 嵌套形状。
fn tool_choice_to_chat(tc: &Value) -> Value {
    if tc.is_string() {
        return tc.clone();
    }
    let name = tc
        .get("name")
        .or_else(|| tc.get("function").and_then(|f| f.get("name")));
    match name {
        Some(n) => json!({"type": "function", "function": {"name": n}}),
        None => tc.clone(),
    }
}

/// chat 的 tool_choice → messages 形状：强制函数变 `{type:tool,name}`，`required` 变 `{type:any}`。
fn tool_choice_to_messages(tc: &Value) -> Value {
    match tc.as_str() {
        Some("required") => return json!({"type": "any"}),
        Some("none") => return json!({"type": "none"}),
        Some(_) => return json!({"type": "auto"}),
        None => {}
    }
    let name = tc
        .get("function")
        .and_then(|f| f.get("name"))
        .or_else(|| tc.get("name"));
    match name {
        Some(n) => json!({"type": "tool", "name": n}),
        None => json!({"type": "auto"}),
    }
}

/// messages 的 tool_choice → chat 形状：`{type:any}` 变 `"required"`，`{type:tool,name}` 变嵌套强制。
fn tool_choice_messages_to_chat(tc: &Value) -> Value {
    match tc.get("type").and_then(|t| t.as_str()) {
        Some("any") => json!("required"),
        Some("none") => json!("none"),
        Some("tool") => match tc.get("name") {
            Some(n) => json!({"type": "function", "function": {"name": n}}),
            None => json!("auto"),
        },
        _ => json!("auto"),
    }
}

fn chat_to_responses(body: &Value) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    if let Some(m) = body.get("model") {
        out.insert("model".into(), m.clone());
    }
    if let Some(s) = body.get("stream") {
        out.insert("stream".into(), s.clone());
    }
    if let Some(v) = body.get("temperature") {
        out.insert("temperature".into(), v.clone());
    }
    if let Some(v) = body.get("top_p") {
        out.insert("top_p".into(), v.clone());
    }
    if let Some(v) = body.get("max_output_tokens") {
        out.insert("max_output_tokens".into(), v.clone());
    } else if let Some(v) = body.get("max_completion_tokens") {
        out.insert("max_output_tokens".into(), v.clone());
    } else if let Some(v) = body.get("max_tokens") {
        out.insert("max_output_tokens".into(), v.clone());
    }
    if let Some(v) = body.get("user") {
        out.insert("user".into(), v.clone());
    }
    if let Some(v) = body.get("metadata") {
        out.insert("metadata".into(), v.clone());
    }

    let mut instructions: Vec<String> = Vec::new();
    let mut input: Vec<Value> = Vec::new();

    if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
        for msg in msgs {
            let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
            match role {
                "system" | "developer" => {
                    if let Some(text) = extract_text(msg.get("content")) {
                        if !text.is_empty() {
                            instructions.push(text);
                        }
                    }
                }
                "user" => {
                    input.push(json!({
                        "role": "user",
                        "content": chat_content_to_responses_input(msg.get("content"), "input_text")
                    }));
                }
                "assistant" => {
                    // assistant text
                    let text = extract_text(msg.get("content"));
                    let mut content_parts: Vec<Value> = Vec::new();
                    if let Some(t) = text {
                        if !t.is_empty() {
                            content_parts.push(json!({"type":"output_text","text": t}));
                        }
                    }
                    // keep refusal/content structure simple; if there were tool calls, emit them as function_call items
                    if let Some(tool_calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                        if !content_parts.is_empty() {
                            input.push(json!({"role":"assistant","content":content_parts}));
                            content_parts = Vec::new();
                        } else if msg.get("content").is_some() && tool_calls.is_empty() {
                            input.push(json!({"role":"assistant","content":[{"type":"output_text","text":""}]}));
                        }
                        for tc in tool_calls {
                            if tc.get("type").and_then(|t| t.as_str()) == Some("function") || tc.get("function").is_some() {
                                let f = tc.get("function").cloned().unwrap_or_else(|| json!({}));
                                let name = f.get("name").and_then(|n| n.as_str()).unwrap_or("");
                                let args = f.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
                                let call_id = tc.get("id").and_then(|i| i.as_str()).unwrap_or("");
                                input.push(json!({
                                    "type": "function_call",
                                    "call_id": call_id,
                                    "name": name,
                                    "arguments": args,
                                }));
                            }
                        }
                    } else {
                        if content_parts.is_empty() {
                            content_parts.push(json!({"type":"output_text","text": extract_text(msg.get("content")).unwrap_or_default()}));
                        }
                        input.push(json!({"role":"assistant","content":content_parts}));
                    }
                }
                "tool" => {
                    let call_id = msg
                        .get("tool_call_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let output = extract_text(msg.get("content")).unwrap_or_else(|| {
                        msg.get("content").map(|v| v.to_string()).unwrap_or_default()
                    });
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": output,
                    }));
                }
                _ => {
                    // unknown role: pass as user text best-effort
                    input.push(json!({
                        "role": "user",
                        "content": [{"type":"input_text","text": extract_text(msg.get("content")).unwrap_or_default()}]
                    }));
                }
            }
        }
    } else if let Some(prompt) = body.get("prompt").and_then(|p| p.as_str()) {
        input.push(json!({"role":"user","content":[{"type":"input_text","text": prompt}]}));
    }

    if !instructions.is_empty() {
        out.insert("instructions".into(), Value::String(instructions.join("\n\n")));
    }
    out.insert("input".into(), Value::Array(input));

    // tools
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let mut out_tools: Vec<Value> = Vec::new();
        for t in tools {
            if t.get("type").and_then(|v| v.as_str()) == Some("function") {
                if let Some(f) = t.get("function") {
                    let mut item = serde_json::Map::new();
                    item.insert("type".into(), json!("function"));
                    if let Some(n) = f.get("name") { item.insert("name".into(), n.clone()); }
                    if let Some(d) = f.get("description") { item.insert("description".into(), d.clone()); }
                    if let Some(p) = f.get("parameters") { item.insert("parameters".into(), p.clone()); }
                    if let Some(s) = f.get("strict") { item.insert("strict".into(), s.clone()); }
                    out_tools.push(Value::Object(item));
                    continue;
                }
            }
            // already responses-shaped or unknown: pass through
            out_tools.push(t.clone());
        }
        if !out_tools.is_empty() {
            out.insert("tools".into(), Value::Array(out_tools));
        }
    }
    if let Some(tc) = body.get("tool_choice") {
        out.insert("tool_choice".into(), tool_choice_to_responses(tc));
    }
    if let Some(v) = body.get("parallel_tool_calls") {
        out.insert("parallel_tool_calls".into(), v.clone());
    }
    // reasoning: map common chat field to responses reasoning.effort if present
    if let Some(effort) = body.get("reasoning_effort") {
        out.insert("reasoning".into(), json!({"effort": effort}));
    }

    Ok(Value::Object(out))
}

fn responses_to_chat(body: &Value) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    if let Some(m) = body.get("model") { out.insert("model".into(), m.clone()); }
    if let Some(s) = body.get("stream") { out.insert("stream".into(), s.clone()); }
    if let Some(v) = body.get("temperature") { out.insert("temperature".into(), v.clone()); }
    if let Some(v) = body.get("top_p") { out.insert("top_p".into(), v.clone()); }
    if let Some(v) = body.get("max_output_tokens") { out.insert("max_completion_tokens".into(), v.clone()); }
    if let Some(v) = body.get("user") { out.insert("user".into(), v.clone()); }

    let mut messages: Vec<Value> = Vec::new();
    if let Some(inst) = body.get("instructions").and_then(|v| v.as_str()) {
        if !inst.is_empty() {
            messages.push(json!({"role":"system","content": inst}));
        }
    }

    match body.get("input") {
        Some(Value::String(s)) => messages.push(json!({"role":"user","content": s})),
        Some(Value::Array(items)) => {
            for item in items {
                let typ = item.get("type").and_then(|t| t.as_str());
                match typ {
                    Some("function_call") => {
                        let call_id = item.get("call_id").and_then(|v| v.as_str()).unwrap_or("");
                        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        let args = item.get("arguments").and_then(|v| v.as_str()).unwrap_or("{}");
                        messages.push(json!({
                            "role":"assistant",
                            "content": null,
                            "tool_calls":[{
                                "id": call_id,
                                "type":"function",
                                "function":{"name": name, "arguments": args}
                            }]
                        }));
                    }
                    Some("function_call_output") => {
                        let call_id = item.get("call_id").and_then(|v| v.as_str()).unwrap_or("");
                        let output = item.get("output").and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| item.get("output").map(|v| v.to_string()).unwrap_or_default());
                        messages.push(json!({"role":"tool","tool_call_id": call_id, "content": output}));
                    }
                    _ => {
                        let role = item.get("role").and_then(|r| r.as_str()).unwrap_or("user");
                        let content = responses_content_to_chat(item.get("content"));
                        match role {
                            "system" | "developer" => messages.push(json!({"role":"system","content": content})),
                            "assistant" => messages.push(json!({"role":"assistant","content": content})),
                            _ => messages.push(json!({"role":"user","content": content})),
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out.insert("messages".into(), Value::Array(messages));

    // tools
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let mut out_tools: Vec<Value> = Vec::new();
        for t in tools {
            let typ = t.get("type").and_then(|v| v.as_str());
            if typ == Some("function") {
                if t.get("function").is_some() {
                    out_tools.push(t.clone());
                } else {
                    out_tools.push(json!({
                        "type":"function",
                        "function":{
                            "name": t.get("name").cloned().unwrap_or(json!("")),
                            "description": t.get("description").cloned().unwrap_or(json!("")),
                            "parameters": t.get("parameters").cloned().unwrap_or(json!({"type":"object","properties":{}})),
                        }
                    }));
                }
            } else {
                out_tools.push(t.clone());
            }
        }
        if !out_tools.is_empty() { out.insert("tools".into(), Value::Array(out_tools)); }
    }
    if let Some(tc) = body.get("tool_choice") {
        out.insert("tool_choice".into(), tool_choice_to_chat(tc));
    }
    if let Some(v) = body.get("parallel_tool_calls") { out.insert("parallel_tool_calls".into(), v.clone()); }
    if let Some(r) = body.get("reasoning").and_then(|r| r.get("effort")) {
        out.insert("reasoning_effort".into(), r.clone());
    }
    Ok(Value::Object(out))
}

fn extract_text(content: Option<&Value>) -> Option<String> {
    match content {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for p in parts {
                if let Some(s) = p.get("text").and_then(|v| v.as_str()) {
                    out.push_str(s);
                } else if let Some(s) = p.get("content").and_then(|v| v.as_str()) {
                    out.push_str(s);
                } else if let Some(s) = p.as_str() {
                    out.push_str(s);
                }
            }
            Some(out)
        }
        Some(v) => Some(v.to_string()),
    }
}

fn chat_content_to_responses_input(content: Option<&Value>, text_type: &str) -> Value {
    match content {
        None | Some(Value::Null) => json!([{"type": text_type, "text": ""}]),
        Some(Value::String(s)) => json!([{"type": text_type, "text": s}]),
        Some(Value::Array(parts)) => {
            let mut out = Vec::new();
            for p in parts {
                let typ = p.get("type").and_then(|t| t.as_str()).unwrap_or("");
                match typ {
                    "text" | "input_text" | "output_text" => {
                        let text = p.get("text").and_then(|v| v.as_str()).unwrap_or("");
                        out.push(json!({"type": text_type, "text": text}));
                    }
                    "image_url" => {
                        let url = p.get("image_url").and_then(|u| u.get("url")).and_then(|v| v.as_str())
                            .or_else(|| p.get("image_url").and_then(|v| v.as_str()))
                            .unwrap_or("");
                        out.push(json!({"type":"input_image","image_url": url}));
                    }
                    "input_image" => out.push(p.clone()),
                    _ => {
                        if let Some(text) = p.get("text").and_then(|v| v.as_str()) {
                            out.push(json!({"type": text_type, "text": text}));
                        } else {
                            out.push(p.clone());
                        }
                    }
                }
            }
            if out.is_empty() { json!([{"type": text_type, "text": ""}]) } else { Value::Array(out) }
        }
        Some(v) => json!([{"type": text_type, "text": v.to_string()}]),
    }
}

fn responses_content_to_chat(content: Option<&Value>) -> Value {
    match content {
        None | Some(Value::Null) => Value::String(String::new()),
        Some(Value::String(s)) => Value::String(s.clone()),
        Some(Value::Array(parts)) => {
            let mut texts: Vec<String> = Vec::new();
            let mut has_non_text = false;
            let mut out_parts: Vec<Value> = Vec::new();
            for p in parts {
                let typ = p.get("type").and_then(|t| t.as_str()).unwrap_or("");
                match typ {
                    "input_text" | "output_text" | "text" => {
                        let t = p.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        texts.push(t.clone());
                        out_parts.push(json!({"type":"text","text": t}));
                    }
                    "input_image" => {
                        has_non_text = true;
                        let url = p.get("image_url").and_then(|v| v.as_str()).unwrap_or("");
                        out_parts.push(json!({"type":"image_url","image_url":{"url": url}}));
                    }
                    _ => {
                        has_non_text = true;
                        out_parts.push(p.clone());
                    }
                }
            }
            if !has_non_text {
                Value::String(texts.join(""))
            } else {
                Value::Array(out_parts)
            }
        }
        Some(v) => v.clone(),
    }
}

fn responses_resp_to_chat(body: &Value) -> Result<Value, String> {
    let mut text = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    if let Some(output) = body.get("output").and_then(|v| v.as_array()) {
        for item in output {
            match item.get("type").and_then(|t| t.as_str()) {
                Some("message") => {
                    if let Some(content) = item.get("content").and_then(|c| c.as_array()) {
                        for c in content {
                            if let Some(t) = c.get("text").and_then(|v| v.as_str()) {
                                text.push_str(t);
                            }
                        }
                    }
                }
                Some("function_call") => {
                    let call_id = item.get("call_id").and_then(|v| v.as_str()).unwrap_or("");
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let args = item.get("arguments").and_then(|v| v.as_str()).unwrap_or("{}");
                    tool_calls.push(json!({
                        "id": call_id,
                        "type": "function",
                        "function": {"name": name, "arguments": args}
                    }));
                }
                _ => {}
            }
        }
    }
    if text.is_empty() {
        if let Some(t) = body.get("output_text").and_then(|v| v.as_str()) {
            text = t.to_string();
        }
    }
    let finish_reason = match body.get("status").and_then(|s| s.as_str()) {
        Some("completed") => if tool_calls.is_empty() { "stop" } else { "tool_calls" },
        Some("incomplete") => "length",
        Some("failed") => "stop",
        _ => if tool_calls.is_empty() { "stop" } else { "tool_calls" },
    };
    let mut message = json!({"role":"assistant","content": text});
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }
    let mut out = json!({
        "id": body.get("id").cloned().unwrap_or_else(|| json!(format!("chatcmpl_{}", crate::log::now_ms()))),
        "object": "chat.completion",
        "created": body.get("created_at").cloned().unwrap_or_else(|| json!(crate::log::now_ms() / 1000)),
        "model": body.get("model").cloned().unwrap_or_else(|| json!("")),
        "choices": [{
            "index": 0,
            "message": message,
            "finish_reason": finish_reason
        }]
    });
    if let Some(u) = body.get("usage") {
        out["usage"] = json!({
            "prompt_tokens": u.get("input_tokens").cloned().unwrap_or(json!(0)),
            "completion_tokens": u.get("output_tokens").cloned().unwrap_or(json!(0)),
            "total_tokens": u.get("total_tokens").cloned().unwrap_or(json!((u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0)) + (u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0)))),
        });
    }
    Ok(out)
}

fn chat_resp_to_responses(body: &Value) -> Result<Value, String> {
    let choice = body.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
    let msg = choice.and_then(|c| c.get("message")).cloned().unwrap_or_else(|| json!({}));
    let text = extract_text(msg.get("content")).unwrap_or_default();
    let mut output: Vec<Value> = Vec::new();
    if !text.is_empty() || msg.get("tool_calls").is_none() {
        output.push(json!({
            "type":"message",
            "role":"assistant",
            "content":[{"type":"output_text","text": text}]
        }));
    }
    if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
        for tc in tcs {
            let f = tc.get("function").cloned().unwrap_or_default();
            output.push(json!({
                "type":"function_call",
                "call_id": tc.get("id").cloned().unwrap_or(json!("")),
                "name": f.get("name").cloned().unwrap_or(json!("")),
                "arguments": f.get("arguments").cloned().unwrap_or(json!("{}"))
            }));
        }
    }
    let mut out = json!({
        "id": body.get("id").cloned().unwrap_or_else(|| json!(format!("resp_{}", crate::log::now_ms()))),
        "object": "response",
        "created_at": body.get("created").cloned().unwrap_or_else(|| json!(crate::log::now_ms() / 1000)),
        "model": body.get("model").cloned().unwrap_or_else(|| json!("")),
        "status": "completed",
        "output": output,
    });
    if let Some(u) = body.get("usage") {
        out["usage"] = json!({
            "input_tokens": u.get("prompt_tokens").cloned().unwrap_or(json!(0)),
            "output_tokens": u.get("completion_tokens").cloned().unwrap_or(json!(0)),
            "total_tokens": u.get("total_tokens").cloned().unwrap_or(json!(0)),
        });
    }
    Ok(out)
}

// --- messages (Anthropic) minimal mappings ---

fn chat_to_messages(body: &Value) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    if let Some(m) = body.get("model") { out.insert("model".into(), m.clone()); }
    if let Some(s) = body.get("stream") { out.insert("stream".into(), s.clone()); }
    let max_tokens = body.get("max_tokens")
        .or_else(|| body.get("max_completion_tokens"))
        .cloned()
        .unwrap_or(json!(4096));
    out.insert("max_tokens".into(), max_tokens);
    if let Some(v) = body.get("temperature") { out.insert("temperature".into(), v.clone()); }
    if let Some(v) = body.get("top_p") { out.insert("top_p".into(), v.clone()); }

    let mut system: Vec<String> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
        for msg in msgs {
            let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
            match role {
                "system" | "developer" => {
                    if let Some(t) = extract_text(msg.get("content")) { if !t.is_empty() { system.push(t); } }
                }
                "user" => messages.push(json!({"role":"user","content": extract_text(msg.get("content")).unwrap_or_default()})),
                "assistant" => {
                    let mut content: Vec<Value> = Vec::new();
                    if let Some(t) = extract_text(msg.get("content")) { if !t.is_empty() { content.push(json!({"type":"text","text": t})); } }
                    if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                        for tc in tcs {
                            let f = tc.get("function").cloned().unwrap_or_default();
                            let args = f.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
                            let input = serde_json::from_str::<Value>(args).unwrap_or(json!({}));
                            content.push(json!({"type":"tool_use","id": tc.get("id").cloned().unwrap_or(json!("")),"name": f.get("name").cloned().unwrap_or(json!("")), "input": input}));
                        }
                    }
                    if content.is_empty() { content.push(json!({"type":"text","text":""})); }
                    messages.push(json!({"role":"assistant","content": content}));
                }
                "tool" => {
                    messages.push(json!({"role":"user","content":[{"type":"tool_result","tool_use_id": msg.get("tool_call_id").cloned().unwrap_or(json!("")), "content": extract_text(msg.get("content")).unwrap_or_default()}]}));
                }
                _ => messages.push(json!({"role":"user","content": extract_text(msg.get("content")).unwrap_or_default()})),
            }
        }
    }
    if !system.is_empty() { out.insert("system".into(), json!(system.join("\n\n"))); }
    out.insert("messages".into(), Value::Array(messages));

    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let mut out_tools = Vec::new();
        for t in tools {
            if t.get("type").and_then(|v| v.as_str()) == Some("function") {
                let f = t.get("function").cloned().unwrap_or_default();
                out_tools.push(json!({
                    "name": f.get("name").cloned().unwrap_or(json!("")),
                    "description": f.get("description").cloned().unwrap_or(json!("")),
                    "input_schema": f.get("parameters").cloned().unwrap_or(json!({"type":"object","properties":{}})),
                }));
            } else {
                out_tools.push(t.clone());
            }
        }
        if !out_tools.is_empty() { out.insert("tools".into(), Value::Array(out_tools)); }
    }
    if let Some(tc) = body.get("tool_choice") {
        out.insert("tool_choice".into(), tool_choice_to_messages(tc));
    }
    Ok(Value::Object(out))
}

fn messages_to_chat(body: &Value) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    if let Some(m) = body.get("model") { out.insert("model".into(), m.clone()); }
    if let Some(s) = body.get("stream") { out.insert("stream".into(), s.clone()); }
    if let Some(v) = body.get("temperature") { out.insert("temperature".into(), v.clone()); }
    if let Some(v) = body.get("top_p") { out.insert("top_p".into(), v.clone()); }
    if let Some(v) = body.get("max_tokens") { out.insert("max_completion_tokens".into(), v.clone()); }
    let mut messages: Vec<Value> = Vec::new();
    if let Some(sys) = body.get("system") {
        if let Some(s) = sys.as_str() { messages.push(json!({"role":"system","content": s})); }
        else if let Some(arr) = sys.as_array() {
            let text = arr.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join("");
            if !text.is_empty() { messages.push(json!({"role":"system","content": text})); }
        }
    }
    if let Some(msgs) = body.get("messages").and_then(|m| m.as_array()) {
        for msg in msgs {
            let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
            match role {
                "user" => {
                    // tool_result blocks become tool messages
                    if let Some(arr) = msg.get("content").and_then(|c| c.as_array()) {
                        let mut text_parts = Vec::new();
                        let mut saw_tool_result = false;
                        for p in arr {
                            match p.get("type").and_then(|t| t.as_str()) {
                                Some("tool_result") => {
                                    saw_tool_result = true;
                                    messages.push(json!({"role":"tool","tool_call_id": p.get("tool_use_id").cloned().unwrap_or(json!("")), "content": p.get("content").and_then(|c| c.as_str()).map(|s| s.to_string()).unwrap_or_else(|| p.get("content").map(|v| v.to_string()).unwrap_or_default())}));
                                }
                                Some("text") => text_parts.push(p.get("text").and_then(|t| t.as_str()).unwrap_or("").to_string()),
                                _ => {}
                            }
                        }
                        if !saw_tool_result {
                            messages.push(json!({"role":"user","content": text_parts.join("")}));
                        } else if !text_parts.is_empty() {
                            messages.push(json!({"role":"user","content": text_parts.join("")}));
                        }
                    } else {
                        messages.push(json!({"role":"user","content": extract_text(msg.get("content")).unwrap_or_default()}));
                    }
                }
                "assistant" => {
                    let mut text = String::new();
                    let mut tool_calls = Vec::new();
                    if let Some(arr) = msg.get("content").and_then(|c| c.as_array()) {
                        for p in arr {
                            match p.get("type").and_then(|t| t.as_str()) {
                                Some("text") => text.push_str(p.get("text").and_then(|t| t.as_str()).unwrap_or("")),
                                Some("tool_use") => {
                                    let input = p.get("input").cloned().unwrap_or(json!({}));
                                    tool_calls.push(json!({"id": p.get("id").cloned().unwrap_or(json!("")), "type":"function", "function":{"name": p.get("name").cloned().unwrap_or(json!("")), "arguments": serde_json::to_string(&input).unwrap_or_else(|_| "{}".into())}}));
                                }
                                _ => {}
                            }
                        }
                    } else {
                        text = extract_text(msg.get("content")).unwrap_or_default();
                    }
                    let mut m = json!({"role":"assistant","content": text});
                    if !tool_calls.is_empty() { m["tool_calls"] = Value::Array(tool_calls); }
                    messages.push(m);
                }
                _ => messages.push(json!({"role": role, "content": extract_text(msg.get("content")).unwrap_or_default()})),
            }
        }
    }
    out.insert("messages".into(), Value::Array(messages));
    if let Some(tools) = body.get("tools").and_then(|v| v.as_array()) {
        let mut out_tools = Vec::new();
        for t in tools {
            out_tools.push(json!({"type":"function","function":{"name": t.get("name").cloned().unwrap_or(json!("")), "description": t.get("description").cloned().unwrap_or(json!("")), "parameters": t.get("input_schema").cloned().unwrap_or(json!({"type":"object","properties":{}}))}}));
        }
        if !out_tools.is_empty() { out.insert("tools".into(), Value::Array(out_tools)); }
    }
    if let Some(tc) = body.get("tool_choice") {
        out.insert("tool_choice".into(), tool_choice_messages_to_chat(tc));
    }
    Ok(Value::Object(out))
}

fn messages_resp_to_chat(body: &Value) -> Result<Value, String> {
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    if let Some(content) = body.get("content").and_then(|c| c.as_array()) {
        for p in content {
            match p.get("type").and_then(|t| t.as_str()) {
                Some("text") => text.push_str(p.get("text").and_then(|v| v.as_str()).unwrap_or("")),
                Some("tool_use") => {
                    let input = p.get("input").cloned().unwrap_or(json!({}));
                    tool_calls.push(json!({"id": p.get("id").cloned().unwrap_or(json!("")), "type":"function", "function":{"name": p.get("name").cloned().unwrap_or(json!("")), "arguments": serde_json::to_string(&input).unwrap_or_else(|_| "{}".into())}}));
                }
                _ => {}
            }
        }
    }
    let stop = match body.get("stop_reason").and_then(|s| s.as_str()) {
        Some("end_turn") | Some("stop_sequence") => "stop",
        Some("max_tokens") => "length",
        Some("tool_use") => "tool_calls",
        _ => if tool_calls.is_empty() { "stop" } else { "tool_calls" },
    };
    let mut message = json!({"role":"assistant","content": text});
    if !tool_calls.is_empty() { message["tool_calls"] = Value::Array(tool_calls); }
    let mut out = json!({
        "id": body.get("id").cloned().unwrap_or_else(|| json!(format!("chatcmpl_{}", crate::log::now_ms()))),
        "object": "chat.completion",
        "created": crate::log::now_ms() / 1000,
        "model": body.get("model").cloned().unwrap_or(json!("")),
        "choices":[{"index":0,"message": message, "finish_reason": stop}]
    });
    if let Some(u) = body.get("usage") {
        out["usage"] = json!({
            "prompt_tokens": u.get("input_tokens").cloned().unwrap_or(json!(0)),
            "completion_tokens": u.get("output_tokens").cloned().unwrap_or(json!(0)),
            "total_tokens": (u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0) + u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0))
        });
    }
    Ok(out)
}

fn chat_resp_to_messages(body: &Value) -> Result<Value, String> {
    let choice = body.get("choices").and_then(|c| c.as_array()).and_then(|a| a.first());
    let msg = choice.and_then(|c| c.get("message")).cloned().unwrap_or(json!({}));
    let mut content = Vec::new();
    if let Some(t) = extract_text(msg.get("content")) { if !t.is_empty() { content.push(json!({"type":"text","text": t})); } }
    if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
        for tc in tcs {
            let f = tc.get("function").cloned().unwrap_or_default();
            let input = f.get("arguments").and_then(|a| a.as_str()).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(json!({}));
            content.push(json!({"type":"tool_use","id": tc.get("id").cloned().unwrap_or(json!("")), "name": f.get("name").cloned().unwrap_or(json!("")), "input": input}));
        }
    }
    let stop = match choice.and_then(|c| c.get("finish_reason")).and_then(|s| s.as_str()) {
        Some("stop") => "end_turn",
        Some("length") => "max_tokens",
        Some("tool_calls") => "tool_use",
        _ => "end_turn",
    };
    let mut out = json!({
        "id": body.get("id").cloned().unwrap_or_else(|| json!(format!("msg_{}", crate::log::now_ms()))),
        "type": "message",
        "role": "assistant",
        "model": body.get("model").cloned().unwrap_or(json!("")),
        "content": content,
        "stop_reason": stop,
    });
    if let Some(u) = body.get("usage") {
        out["usage"] = json!({"input_tokens": u.get("prompt_tokens").cloned().unwrap_or(json!(0)), "output_tokens": u.get("completion_tokens").cloned().unwrap_or(json!(0))});
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_to_responses_basic() {
        let req = json!({
            "model":"gpt-x",
            "messages":[
                {"role":"system","content":"be helpful"},
                {"role":"user","content":"hi"}
            ],
            "stream": false,
            "max_tokens": 123
        });
        let out = chat_to_responses(&req).unwrap();
        assert_eq!(out["instructions"], "be helpful");
        assert_eq!(out["max_output_tokens"], 123);
        assert_eq!(out["input"][0]["role"], "user");
        assert_eq!(out["input"][0]["content"][0]["text"], "hi");
    }

    #[test]
    fn responses_resp_to_chat_basic() {
        let resp = json!({
            "id":"resp_1",
            "object":"response",
            "created_at": 10,
            "model":"muse",
            "status":"completed",
            "output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hello"}]}],
            "usage":{"input_tokens":1,"output_tokens":2,"total_tokens":3}
        });
        let out = responses_resp_to_chat(&resp).unwrap();
        assert_eq!(out["object"], "chat.completion");
        assert_eq!(out["choices"][0]["message"]["content"], "hello");
        assert_eq!(out["choices"][0]["finish_reason"], "stop");
        assert_eq!(out["usage"]["prompt_tokens"], 1);
    }

    #[test]
    fn pick_prefers_native() {
        let p = pick_upstream_protocol(|p| p=="chat-completions", "chat-completions", "responses", &[]);
        assert_eq!(p.as_deref(), Some("chat-completions"));
    }

    #[test]
    fn pick_translates_when_needed() {
        let p = pick_upstream_protocol(|p| p=="responses", "chat-completions", "responses", &["chat-completions".into()]);
        assert_eq!(p.as_deref(), Some("responses"));
    }

    #[test]
    fn chat_sse_to_responses_text() {
        let mut st = SseState::default();
        let mut out = Vec::new();
        let chunks = vec![
            r#"{"id":"c1","object":"chat.completion.chunk","created":1,"model":"m","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]}"#,
            r#"{"id":"c1","object":"chat.completion.chunk","created":1,"model":"m","choices":[{"index":0,"delta":{"content":"pong"},"finish_reason":null}]}"#,
            r#"{"id":"c1","object":"chat.completion.chunk","created":1,"model":"m","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}"#,
            "[DONE]",
        ];
        for c in chunks {
            let events = translate_sse_event("chat-completions", "responses", &mut st, c);
            out.extend(events);
        }
        let joined = out.join("\n");
        assert!(joined.contains("response.created"));
        assert!(joined.contains("response.output_text.delta"));
        assert!(joined.contains("\"delta\":\"pong\""));
        assert!(joined.contains("response.completed"));
        assert!(joined.contains("[DONE]"));
    }

    #[test]
    fn chat_sse_to_messages_text_and_tool() {
        let mut st = SseState::default();
        let chunks = [
            r#"{"id":"msg_1","model":"m","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}]}"#,
            r#"{"id":"msg_1","model":"m","choices":[{"index":0,"delta":{"content":"pong"},"finish_reason":null}]}"#,
            r#"{"id":"msg_1","model":"m","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_1","type":"function","function":{"name":"get_weather","arguments":""}}]},"finish_reason":null}]}"#,
            r#"{"id":"msg_1","model":"m","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"city\":\"SF\"}"}}]},"finish_reason":null}]}"#,
            r#"{"id":"msg_1","model":"m","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":9,"completion_tokens":3,"total_tokens":12}}"#,
        ];
        let mut out = Vec::new();
        for c in chunks {
            out.extend(translate_sse_event("chat-completions", "messages", &mut st, c));
        }
        out.extend(translate_sse_event("chat-completions", "messages", &mut st, "[DONE]"));
        let joined = out.join("\n");
        assert!(joined.contains("event: message_start"), "{joined}");
        assert!(joined.contains("\"type\":\"text\""), "{joined}");
        assert!(joined.contains("\"text\":\"pong\""), "{joined}");
        assert!(joined.contains("\"type\":\"tool_use\""), "{joined}");
        assert!(joined.contains("get_weather"), "{joined}");
        assert!(joined.contains("input_json_delta"), "{joined}");
        assert!(joined.contains("\"stop_reason\":\"tool_use\""), "{joined}");
        assert!(joined.contains("\"output_tokens\":3"), "{joined}");
        assert!(joined.contains("event: message_stop"), "{joined}");
        assert!(!joined.contains("[DONE]"), "messages 流不该有 [DONE]: {joined}");
        // [DONE] 重发不重复发终态
        let again = translate_sse_event("chat-completions", "messages", &mut st, "[DONE]");
        assert!(again.is_empty());
    }

    #[test]
    fn sse_utf8_split_across_chunks_stays_intact() {
        let raw = "data: {\"delta\":\"你好世界\"}\n\n";
        let bytes = raw.as_bytes();
        let split_at = bytes.iter().position(|b| *b >= 0x80).unwrap() + 1;
        let mut st = SseState::default();
        st.push(&bytes[..split_at]);
        assert!(st.next_event().is_none());
        st.push(&bytes[split_at..]);
        let ev = st.next_event().expect("应拼出完整事件");
        assert!(ev.contains("你好世界"), "{ev}");
        assert!(!ev.contains('\u{FFFD}'));
    }

    #[test]
    fn finish_sse_flushes_unterminated_event_and_terminal() {
        let mut st = SseState::default();
        let out = translate_sse_chunk(
            "responses",
            "chat-completions",
            &mut st,
            br#"data: {"type":"response.output_text.delta","delta":"pong"}"#,
        );
        assert!(out.is_empty(), "没跟空行的事件先不发");
        let tail = finish_sse("responses", "chat-completions", &mut st);
        let text = String::from_utf8_lossy(&tail);
        assert!(text.contains("pong"), "{text}");
        assert!(text.contains("[DONE]"), "{text}");
    }

    #[test]
    fn responses_incomplete_maps_to_length_finish() {
        let mut st = SseState::default();
        let out = translate_sse_event(
            "responses",
            "chat-completions",
            &mut st,
            r#"{"type":"response.incomplete","response":{"id":"r1","model":"m","output":[],"usage":{"input_tokens":1,"output_tokens":2,"total_tokens":3}}}"#,
        );
        let joined = out.join("\n");
        assert!(joined.contains("\"finish_reason\":\"length\""), "{joined}");
    }

    // ---- responses <-> messages 两跳（经 chat 中转）----

    #[test]
    fn hub_pairs_are_translatable_and_pickable() {
        assert!(can_translate("responses", "messages"));
        assert!(can_translate("messages", "responses"));
        let only_messages =
            pick_upstream_protocol(|p| p == "messages", "responses", "", &[]);
        assert_eq!(only_messages.as_deref(), Some("messages"));
        let only_responses =
            pick_upstream_protocol(|p| p == "responses", "messages", "", &[]);
        assert_eq!(only_responses.as_deref(), Some("responses"));
    }

    #[test]
    fn request_responses_to_messages_via_chat() {
        let req = json!({
            "model":"m","stream":false,"max_output_tokens":99,
            "instructions":"be helpful",
            "input":[
                {"role":"user","content":[{"type":"input_text","text":"hi"}]},
                {"type":"function_call","call_id":"c1","name":"get_weather","arguments":"{\"city\":\"SF\"}"},
                {"type":"function_call_output","call_id":"c1","output":"sunny"}
            ],
            "tools":[{"type":"function","name":"get_weather","description":"weather","parameters":{"type":"object","properties":{"city":{"type":"string"}}}}]
        });
        let out = translate_request("responses", "messages", &req).unwrap();
        assert_eq!(out["system"], "be helpful");
        assert_eq!(out["max_tokens"], 99);
        assert_eq!(out["messages"][0]["content"], "hi");
        // function_call -> tool_use，function_call_output -> tool_result，两跳后都活着
        let joined = out["messages"].to_string();
        assert!(joined.contains("tool_use"), "{joined}");
        assert!(joined.contains("tool_result"), "{joined}");
        assert_eq!(out["tools"][0]["name"], "get_weather");
        assert!(out["tools"][0]["input_schema"].is_object());
    }

    #[test]
    fn request_messages_to_responses_via_chat() {
        let req = json!({
            "model":"m","stream":false,"max_tokens":55,
            "system":"be helpful",
            "messages":[{"role":"user","content":"hi"}],
            "tools":[{"name":"get_weather","description":"weather","input_schema":{"type":"object","properties":{"city":{"type":"string"}}}}]
        });
        let out = translate_request("messages", "responses", &req).unwrap();
        assert_eq!(out["instructions"], "be helpful");
        assert_eq!(out["max_output_tokens"], 55);
        assert_eq!(out["input"][0]["content"][0]["text"], "hi");
        assert_eq!(out["tools"][0]["name"], "get_weather");
        assert!(out["tools"][0]["parameters"].is_object());
    }

    #[test]
    fn response_responses_to_messages_via_chat() {
        let body = json!({
            "id":"resp_1","model":"m","status":"completed",
            "output":[
                {"type":"message","content":[{"type":"output_text","text":"pong"}]},
                {"type":"function_call","call_id":"c1","name":"get_weather","arguments":"{\"city\":\"SF\"}"}
            ],
            "usage":{"input_tokens":9,"output_tokens":3,"total_tokens":12}
        });
        let out = translate_response_json("responses", "messages", &body).unwrap();
        assert_eq!(out["type"], "message");
        assert_eq!(out["content"][0]["text"], "pong");
        assert_eq!(out["content"][1]["type"], "tool_use");
        assert_eq!(out["content"][1]["input"]["city"], "SF");
        assert_eq!(out["stop_reason"], "tool_use");
        assert_eq!(out["usage"]["input_tokens"], 9);
        assert_eq!(out["usage"]["output_tokens"], 3);
    }

    #[test]
    fn response_messages_to_responses_via_chat() {
        let body = json!({
            "id":"msg_1","model":"m","type":"message","role":"assistant",
            "content":[{"type":"text","text":"pong"}],
            "stop_reason":"end_turn",
            "usage":{"input_tokens":9,"output_tokens":3}
        });
        let out = translate_response_json("messages", "responses", &body).unwrap();
        assert_eq!(out["object"], "response");
        assert_eq!(out["output"][0]["content"][0]["text"], "pong");
        assert_eq!(out["usage"]["input_tokens"], 9);
        assert_eq!(out["usage"]["output_tokens"], 3);
    }

    #[test]
    fn sse_messages_to_responses_via_chat() {
        let mut st = SseState::default();
        let chunks = [
            "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"usage\":{\"input_tokens\":9,\"output_tokens\":0}}}\n\n",
            "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"pong\"}}\n\n",
            "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":3}}\n\n",
            "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
        ];
        let mut out = Vec::new();
        for c in chunks {
            out.extend(translate_sse_chunk("messages", "responses", &mut st, c.as_bytes()));
        }
        out.extend(finish_sse("messages", "responses", &mut st));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("response.created"), "{text}");
        assert!(text.contains("\"delta\":\"pong\""), "{text}");
        assert!(text.contains("response.completed"), "{text}");
        assert!(text.contains("\"input_tokens\":9"), "usage 输入 token 应从 message_start 带过来: {text}");
        assert!(text.contains("[DONE]"), "{text}");
        assert!(!text.contains("content_block_delta"), "下游不该出现 anthropic 事件名: {text}");
    }

    #[test]
    fn sse_responses_to_messages_via_chat() {
        let mut st = SseState::default();
        let chunks = [
            "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"m\",\"created_at\":1}}\n\n",
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"pong\"}\n\n",
            "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"get_weather\",\"arguments\":\"\"}}\n\n",
            "event: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"call_id\":\"call_1\",\"delta\":\"{\\\"city\\\":\\\"SF\\\"}\"}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"model\":\"m\",\"status\":\"completed\",\"output\":[{\"type\":\"function_call\",\"call_id\":\"call_1\",\"name\":\"get_weather\",\"arguments\":\"{\\\"city\\\":\\\"SF\\\"}\"}],\"usage\":{\"input_tokens\":9,\"output_tokens\":3,\"total_tokens\":12}}}\n\n",
        ];
        let mut out = Vec::new();
        for c in chunks {
            out.extend(translate_sse_chunk("responses", "messages", &mut st, c.as_bytes()));
        }
        out.extend(finish_sse("responses", "messages", &mut st));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("event: message_start"), "{text}");
        assert!(text.contains("\"text\":\"pong\""), "{text}");
        assert!(text.contains("\"type\":\"tool_use\""), "{text}");
        assert!(text.contains("get_weather"), "{text}");
        assert!(text.contains("input_json_delta"), "{text}");
        assert!(text.contains("\"stop_reason\":\"tool_use\""), "{text}");
        assert!(text.contains("\"output_tokens\":3"), "{text}");
        assert!(text.contains("event: message_stop"), "{text}");
        assert!(!text.contains("[DONE]"), "messages 流不该有 [DONE]: {text}");
        assert!(!text.contains("response.output_text.delta"), "下游不该出现 responses 事件名: {text}");
    }

    #[test]
    fn sse_hub_finish_flushes_unterminated_and_synthesises_terminal() {
        let mut st = SseState::default();
        let first = "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"model\":\"m\",\"usage\":{\"input_tokens\":4,\"output_tokens\":0}}}\n\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n";
        // 最后一个事件没有跟空行就断流：finish_sse 两跳都要把它冲出来。
        let tail = "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\" tail\"}}";
        let mut out = translate_sse_chunk("messages", "responses", &mut st, first.as_bytes());
        out.extend(translate_sse_chunk("messages", "responses", &mut st, tail.as_bytes()));
        out.extend(finish_sse("messages", "responses", &mut st));
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("hello"), "{text}");
        assert!(text.contains(" tail"), "未结尾事件应被 flush: {text}");
        assert!(text.contains("response.completed"), "终态应合成: {text}");
        assert!(text.contains("[DONE]"), "{text}");
    }

    #[test]
    fn tool_choice_shapes_all_directions() {
        // chat 嵌套强制 -> responses 扁平（实测原样克隆会被上游 400）
        let req = json!({"model":"m","messages":[{"role":"user","content":"hi"}],"tool_choice":{"type":"function","function":{"name":"get_weather"}}});
        let out = translate_request("chat-completions", "responses", &req).unwrap();
        assert_eq!(out["tool_choice"], json!({"type":"function","name":"get_weather"}));

        // responses 扁平 -> chat 嵌套
        let req = json!({"model":"m","input":"hi","tool_choice":{"type":"function","name":"get_weather"}});
        let out = translate_request("responses", "chat-completions", &req).unwrap();
        assert_eq!(out["tool_choice"], json!({"type":"function","function":{"name":"get_weather"}}));

        // chat -> messages：强制变 tool，required 变 any
        let req = json!({"model":"m","messages":[{"role":"user","content":"hi"}],"tool_choice":{"type":"function","function":{"name":"get_weather"}}});
        let out = translate_request("chat-completions", "messages", &req).unwrap();
        assert_eq!(out["tool_choice"], json!({"type":"tool","name":"get_weather"}));
        let req = json!({"model":"m","messages":[{"role":"user","content":"hi"}],"tool_choice":"required"});
        let out = translate_request("chat-completions", "messages", &req).unwrap();
        assert_eq!(out["tool_choice"], json!({"type":"any"}));

        // messages -> chat：tool 变嵌套强制，any 变 required
        let req = json!({"model":"m","max_tokens":16,"messages":[{"role":"user","content":"hi"}],"tool_choice":{"type":"tool","name":"get_weather"}});
        let out = translate_request("messages", "chat-completions", &req).unwrap();
        assert_eq!(out["tool_choice"], json!({"type":"function","function":{"name":"get_weather"}}));
        let req = json!({"model":"m","max_tokens":16,"messages":[{"role":"user","content":"hi"}],"tool_choice":{"type":"any"}});
        let out = translate_request("messages", "chat-completions", &req).unwrap();
        assert_eq!(out["tool_choice"], json!("required"));

        // 字符串形态原样过桥
        let req = json!({"model":"m","messages":[{"role":"user","content":"hi"}],"tool_choice":"required"});
        let out = translate_request("chat-completions", "responses", &req).unwrap();
        assert_eq!(out["tool_choice"], json!("required"));

        // 两跳：messages 强制 tool -> responses 扁平
        let req = json!({"model":"m","max_tokens":16,"messages":[{"role":"user","content":"hi"}],"tool_choice":{"type":"tool","name":"get_weather"}});
        let out = translate_request("messages", "responses", &req).unwrap();
        assert_eq!(out["tool_choice"], json!({"type":"function","name":"get_weather"}));
    }
}

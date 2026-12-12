//! 上游模型目录：`GET {upstream}/models` 的解析与缓存。
//!
//! 上游（OpenCode Go）的条目里有我们要的全部信息：
//! `go.limited_regions`（区域受限）、`limit`（上下文）、`modalities`、
//! `cost`（免费判定与比价）、`api`（每种协议的 base_url）与
//! `recommended_api`。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 一个上游模型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelEntry {
    /// 模型 id，如 `deepseek-v4.1-flash`。
    pub id: String,
    /// 显示名。
    pub name: String,
    /// 厂商的规范 id，如 `deepseek/deepseek-v4.1-flash-1017`。
    pub canonical_id: String,
    /// 是否只在部分地区开放（`go.limited_regions`）。
    pub limited_regions: bool,
    /// 推荐的协议，如 `chat-completions`、`messages`、`responses`。
    pub recommended_api: String,
    /// 上下文窗口。
    pub context: u64,
    /// 最大输出。
    pub max_output: u64,
    /// 输入模态。
    pub input_modalities: Vec<String>,
    /// 输出模态。
    pub output_modalities: Vec<String>,
    /// 输入价格（每 token，美元）。
    pub input_price: f64,
    /// 输出价格（每 token，美元）。
    pub output_price: f64,
    /// 缓存读价格（每 token，美元）。
    pub cache_read_price: f64,
    /// 上游给了价格信息（缺价格时不当成免费）。
    #[serde(default = "priced_default")]
    pub priced: bool,
    /// 是否支持推理/思考。
    #[serde(default)]
    pub reasoning: bool,
    /// 协议 → base_url。
    pub apis: BTreeMap<String, String>,
}

impl ModelEntry {
    /// 最优先的协议：按 `priority` 取第一个支持的。
    ///
    /// 目录里没有协议信息（通用网关）时用 `chat-completions`，保持旧行为。
    pub fn best_api(&self, priority: &[String]) -> String {
        if self.apis.is_empty() {
            return "chat-completions".to_string();
        }
        priority
            .iter()
            .find(|p| self.supports(p))
            .cloned()
            .or_else(|| {
                self.apis
                    .iter()
                    .find(|(_, u)| !u.trim().is_empty())
                    .map(|(p, _)| p.clone())
            })
            .unwrap_or_else(|| "chat-completions".to_string())
    }

    /// 这个协议能否原样转发给该模型：由调用方选的入口决定，不再猜测。
    ///
    /// 目录没写 `apis`（通用 OpenAI 兼容网关）时只认 chat-completions。
    /// `base_url` 为空的协议不算支持（否则会误退到上游根地址拼路径）。
    pub fn supports(&self, protocol: &str) -> bool {
        if self.apis.is_empty() {
            return protocol == "chat-completions";
        }
        self.apis
            .get(protocol)
            .is_some_and(|u| !u.trim().is_empty())
    }

    /// 输入输出都不要钱才算免费（与上游的 `free` 标记一致）。
    pub fn is_free(&self) -> bool {
        self.priced && self.input_price == 0.0 && self.output_price == 0.0
    }

    /// 一百万 token 的混合价格（输入 + 输出），用于比价。
    pub fn price(&self) -> f64 {
        self.input_price + self.output_price
    }

    /// 这个协议的上游 base_url；没有就退回 `fallback`。
    pub fn api_base(&self, protocol: &str, fallback: &str) -> String {
        self.apis
            .get(protocol)
            .filter(|u| !u.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| fallback.to_string())
    }

    /// 从上游的一行 JSON 解析，缺字段就退默认。
    pub fn from_json(v: &serde_json::Value) -> Option<Self> {
        let id = v.get("id")?.as_str()?.to_string();
        let go = v.get("go").cloned().unwrap_or_default();
        let limit = v.get("limit").cloned().unwrap_or_default();
        let modalities = v.get("modalities").cloned().unwrap_or_default();
        let cost = v.get("cost").cloned().unwrap_or_default();
        let text_cost = cost.get("text").cloned().unwrap_or_default();
        let input = text_cost.get("input").cloned().unwrap_or_default();
        let output = text_cost.get("output").cloned().unwrap_or_default();
        // 通用 OpenAI 兼容网关（如 Magpie）的价格在 pricing.prompt/completion
        // （每 token），opencode-go 的在自己的 cost.text 里。
        let pricing = v.get("pricing").cloned().unwrap_or_default();

        let strs = |v: Option<&serde_json::Value>| -> Vec<String> {
            v.and_then(|x| x.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        // 价格有时是数字（opencode-go），有时是字符串（Magpie 的 pricing）
        let num = |v: Option<&serde_json::Value>| -> f64 {
            match v {
                Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.0),
                Some(serde_json::Value::String(s)) => s.trim().parse().unwrap_or(0.0),
                _ => 0.0,
            }
        };

        let mut apis = BTreeMap::new();
        if let Some(map) = v.get("api").and_then(|a| a.as_object()) {
            for (proto, spec) in map {
                if let Some(base) = spec.get("base_url").and_then(|b| b.as_str()) {
                    apis.insert(proto.clone(), base.to_string());
                }
            }
        }

        // priced 要求输入、输出两侧的价格都明确给出；只给一侧（或 `cost.text: {}`）
        // 不算有价格信息，避免被 `is_free` 误判成免费。
        let priced = if text_cost.is_object() {
            input.get("price").is_some() && output.get("price").is_some()
        } else if pricing.is_object() {
            pricing.get("prompt").is_some() && pricing.get("completion").is_some()
        } else {
            false
        };
        Some(Self {
            name: v
                .get("name")
                .and_then(|n| n.as_str())
                .or_else(|| v.get("display_name").and_then(|n| n.as_str()))
                .unwrap_or(&id)
                .to_string(),
            canonical_id: v
                .get("canonical_id")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string(),
            limited_regions: go
                .get("limited_regions")
                .and_then(|b| b.as_bool())
                .unwrap_or(false),
            recommended_api: v
                .get("recommended_api")
                .and_then(|a| a.as_str())
                .unwrap_or("chat-completions")
                .to_string(),
            context: limit
                .get("context")
                .and_then(|x| x.as_u64())
                .or_else(|| v.get("context_length").and_then(|x| x.as_u64()))
                .unwrap_or(0),
            max_output: limit
                .get("output")
                .and_then(|x| x.as_u64())
                .or_else(|| v.get("max_output_tokens").and_then(|x| x.as_u64()))
                .unwrap_or(0),
            input_modalities: strs(modalities.get("input")),
            output_modalities: strs(modalities.get("output")),
            input_price: if text_cost.is_object() {
                num(input.get("price"))
            } else {
                num(pricing.get("prompt"))
            },
            output_price: if text_cost.is_object() {
                num(output.get("price"))
            } else {
                num(pricing.get("completion"))
            },
            cache_read_price: if text_cost.is_object() {
                num(input.get("cache").and_then(|c| c.get("read")))
            } else {
                num(pricing.get("input_cache_read"))
            },
            priced,
            reasoning: v
                .get("reasoning")
                .and_then(|b| b.as_bool())
                .or_else(|| {
                    v.get("capabilities")
                        .and_then(|c| c.get("reasoning"))
                        .and_then(|r| r.get("supported"))
                        .and_then(|b| b.as_bool())
                })
                .unwrap_or(false),
            apis,
            id,
        })
    }
}

/// 协议对应的请求路径。
pub fn protocol_path(protocol: &str) -> &'static str {
    match protocol {
        "responses" => "responses",
        "messages" => "messages",
        _ => "chat/completions",
    }
}

/// 目录：模型表 + 拉取时间。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub fetched_at_ms: u64,
    pub models: Vec<ModelEntry>,
}

impl Catalog {
    /// 解析 `/v1/models` 的响应体。
    pub fn parse(body: &serde_json::Value) -> Self {
        let models = body
            .get("data")
            .and_then(|d| d.as_array())
            .map(|a| a.iter().filter_map(ModelEntry::from_json).collect())
            .unwrap_or_default();
        Self {
            fetched_at_ms: crate::log::now_ms(),
            models,
        }
    }

    pub fn get(&self, id: &str) -> Option<&ModelEntry> {
        self.models.iter().find(|m| m.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// 缓存文件：`%LOCALAPPDATA%\opencode-fastip\catalog.json`。
    pub fn path() -> std::path::PathBuf {
        crate::config::Config::data_dir().join("catalog.json")
    }

    pub fn load_cached() -> Option<Self> {
        let text = std::fs::read_to_string(Self::path()).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_cached(&self) -> std::io::Result<()> {
        let p = Self::path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        hosts_core::write_atomic(&p, &serde_json::to_string_pretty(self)?)
    }
}

/// 目录缓存里旧版本没有 `priced` 字段：按有价格处理。
fn priced_default() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> serde_json::Value {
        serde_json::json!({
            "object": "list",
            "data": [
                {
                    "id": "deepseek-v4.1-flash",
                    "object": "model",
                    "name": "DeepSeek V4.1 Flash 1017",
                    "canonical_id": "deepseek/deepseek-v4.1-flash-1017",
                    "recommended_api": "chat-completions",
                    "go": {"limited_regions": false},
                    "modalities": {"input": ["text", "image/png"], "output": ["text"]},
                    "limit": {"context": 1000000, "output": 384000},
                    "cost": {"text": {"input": {"price": 0.15, "cache": {"read": 0.003}}, "output": {"price": 0.6}}},
                    "api": {"chat-completions": {"base_url": "https://opencode.ai/inference/go/openai/v1"}}
                },
                {
                    "id": "muse-ember-1.1-free",
                    "name": "Muse Ember 1.1 Free",
                    "canonical_id": "meta/muse-ember-1.1",
                    "recommended_api": "responses",
                    "go": {"limited_regions": true},
                    "modalities": {"input": ["text"], "output": ["text"]},
                    "limit": {"context": 200000},
                    "cost": {"text": {"input": {"price": 0}, "output": {"price": 0}}}
                }
            ]
        })
    }

    #[test]
    fn parses_upstream_shape() {
        let c = Catalog::parse(&sample());
        assert_eq!(c.models.len(), 2);

        let ds = c.get("deepseek-v4.1-flash").unwrap();
        assert_eq!(ds.context, 1_000_000);
        assert_eq!(ds.max_output, 384_000);
        assert!(!ds.limited_regions);
        assert!(!ds.is_free());
        assert_eq!(ds.input_price, 0.15);
        assert_eq!(ds.cache_read_price, 0.003);
        assert_eq!(
            ds.api_base("chat-completions", "x"),
            "https://opencode.ai/inference/go/openai/v1"
        );
        assert_eq!(ds.api_base("messages", "fallback"), "fallback");

        let free = c.get("muse-ember-1.1-free").unwrap();
        assert!(free.limited_regions);
        assert!(free.is_free());
        assert_eq!(free.recommended_api, "responses");
    }

    #[test]
    fn parse_tolerates_missing_fields() {
        let body = serde_json::json!({"data": [{"id": "bare"}]});
        let c = Catalog::parse(&body);
        assert_eq!(c.models.len(), 1);
        let m = &c.models[0];
        assert_eq!(m.name, "bare");
        assert_eq!(m.context, 0);
        assert!(!m.limited_regions);
        assert!(!m.is_free(), "价格缺省不是免费");
    }

    #[test]
    fn parses_a_generic_gateway_shape() {
        // Magpie 风格：pricing 在顶层、名字在 display_name、上下文在 context_length
        let body = serde_json::json!({"data": [{
            "id": "opencode-zen-free/big-pickle",
            "display_name": "Big Pickle",
            "context_length": 160000,
            "max_output_tokens": 32000,
            "modalities": {"input": ["text"], "output": ["text"]},
            "pricing": {"prompt": "0", "completion": "0", "input_cache_read": "0"}
        }]});
        let c = Catalog::parse(&body);
        let m = c.get("opencode-zen-free/big-pickle").unwrap();
        assert_eq!(m.name, "Big Pickle");
        assert_eq!(m.context, 160_000);
        assert_eq!(m.max_output, 32_000);
        assert!(m.is_free());
    }

    #[test]
    fn pricing_as_strings_is_read() {
        let body = serde_json::json!({"data": [{
            "id": "p/m",
            "pricing": {"prompt": "0.0000001", "completion": "0.0000002", "input_cache_read": "0.000000002"}
        }]});
        let c = Catalog::parse(&body);
        let m = c.get("p/m").unwrap();
        assert_eq!(m.input_price, 0.0000001);
        assert_eq!(m.output_price, 0.0000002);
        assert_eq!(m.cache_read_price, 0.000000002);
        assert!(!m.is_free());
    }

    #[test]
    fn empty_or_bad_body_gives_empty_catalog() {
        assert!(Catalog::parse(&serde_json::json!({})).is_empty());
        assert!(Catalog::parse(&serde_json::json!({"data": []})).is_empty());
    }

    #[test]
    fn best_api_follows_priority_then_model_support() {
        let c = Catalog::parse(&sample());
        let ds = c.get("deepseek-v4.1-flash").unwrap();
        let responses_first = vec!["responses".to_string(), "chat-completions".to_string()];
        // 只支持 chat-completions 的模型不会被拉到 responses
        assert_eq!(ds.best_api(&responses_first), "chat-completions");

        let mut multi = ds.clone();
        multi
            .apis
            .insert("responses".into(), "https://example.test/r".into());
        assert_eq!(multi.best_api(&responses_first), "responses");
        let chat_first = vec!["chat-completions".to_string(), "responses".to_string()];
        assert_eq!(multi.best_api(&chat_first), "chat-completions");

        // 目录里没有协议信息：保持旧行为
        let mut bare = ds.clone();
        bare.apis.clear();
        assert_eq!(bare.best_api(&responses_first), "chat-completions");
    }

    #[test]
    fn supports_follows_the_catalog_not_the_priority() {
        let c = Catalog::parse(&sample());
        let ds = c.get("deepseek-v4.1-flash").unwrap();
        assert!(ds.supports("chat-completions"));
        assert!(!ds.supports("responses"));
        assert!(!ds.supports("messages"));

        let mut bare = ds.clone();
        bare.apis.clear();
        assert!(bare.supports("chat-completions"));
        assert!(!bare.supports("responses"));

        let mut multi = ds.clone();
        multi
            .apis
            .insert("responses".into(), "https://example.test/r".into());
        assert!(multi.supports("responses"));
        assert!(!multi.supports("messages"));
    }

    #[test]
    fn protocol_paths_match_the_api_names() {
        assert_eq!(protocol_path("chat-completions"), "chat/completions");
        assert_eq!(protocol_path("responses"), "responses");
        assert_eq!(protocol_path("messages"), "messages");
        assert_eq!(protocol_path("whatever"), "chat/completions");
    }
}

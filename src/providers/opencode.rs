//! opencode：`opencode.json` 的 `providers.<id>` 与顶层 `model`。

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::gateway::config::GatewayConfig;
use crate::providers::journal::{
    FileEdit, Touched, escape_token, get_pointer, pretty,
};
use crate::providers::models::{self, GatewayModel};
use crate::providers::settings::TargetSettings;

/// `~/.config/opencode/opencode.json`（`XDG_CONFIG_HOME` 可覆盖）。
/// 空字符串或相对路径的 XDG 按规范视为未设；`~` 开头展开成主目录。
pub fn config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(super::expand_home)
        .unwrap_or_else(|| super::home_dir().join(".config"));
    base.join("opencode").join("opencode.json")
}

/// opencode 的 openai 兼容包。
pub const PACKAGE: &str = "@opencode/ai/providers/openai-compatible";

/// 生成要写入的配置；没有变化时返回空表。
pub fn plan(
    path: &Path,
    cfg: &GatewayConfig,
    all: &[GatewayModel],
    settings: &TargetSettings,
) -> Result<Vec<FileEdit>, String> {
    let selected = models::selected(all, settings.models.as_deref());
    if selected.is_empty() {
        return Err("没有勾选任何模型".into());
    }
    let provider = cfg.provider.trim();
    let base = super::client_base_url(cfg);
    let key = super::gateway_key(cfg);
    let default = settings.resolve_default(all);

    let before_text = read_optional(path)?;
    let mut doc = parse_object(&before_text, path, || {
        json!({"$schema": "https://opencode.ai/config.json"})
    })?;

    // 新版本用 providers；旧版本用 provider。已有哪个就写哪个。
    // 两个容器都存在但都不是对象时拒绝覆盖；都不存在时建 providers 并记账。
    let mut touched = Vec::new();
    let key_name = if doc.get("providers").map(Value::is_object).unwrap_or(false) {
        "providers"
    } else if doc.get("provider").map(Value::is_object).unwrap_or(false) {
        "provider"
    } else if doc.get("providers").is_some() || doc.get("provider").is_some() {
        return Err(format!(
            "{} 的 providers/provider 不是对象，拒绝覆盖",
            path.display()
        ));
    } else {
        doc["providers"] = json!({});
        touched.push(Touched::new("/providers", None, Some(json!({}))));
        "providers"
    };

    let pointer = format!("/{key_name}/{}", escape_token(provider));
    let before = get_pointer(&doc, &pointer).cloned();
    let mut models_map = Map::new();
    for m in &selected {
        models_map.insert(m.id.clone(), model_json(m));
    }
    let managed = json!({
        "name": "本地网关",
        "package": PACKAGE,
        "settings": {"baseURL": base, "apiKey": key},
        "models": models_map,
    });
    // 已有供应商对象时只覆盖我们管的键（含 settings 里的 baseURL/apiKey），
    // 保留用户附加的其它键。
    let merged = match get_pointer(&doc, &pointer) {
        Some(Value::Object(existing)) => {
            let mut m = existing.clone();
            for (k2, v2) in managed.as_object().cloned().unwrap_or_default() {
                if k2 == "settings" {
                    let mut settings = match m.get("settings") {
                        Some(Value::Object(s)) => s.clone(),
                        _ => Map::new(),
                    };
                    if let Some(managed_settings) = v2.as_object() {
                        for (sk, sv) in managed_settings {
                            settings.insert(sk.clone(), sv.clone());
                        }
                    }
                    m.insert("settings".into(), Value::Object(settings));
                } else {
                    m.insert(k2, v2);
                }
            }
            Value::Object(m)
        }
        _ => managed,
    };
    doc[key_name][provider] = merged;
    touched.push(Touched::new(
        pointer.clone(),
        before,
        get_pointer(&doc, &pointer).cloned(),
    ));

    if !default.is_empty() {
        let before = doc.get("model").cloned();
        doc["model"] = Value::String(format!("{provider}/{default}"));
        touched.push(Touched::new(
            "/model",
            before,
            doc.get("model").cloned(),
        ));
    }

    let after_text = pretty(&doc);
    if before_text.as_deref() == Some(after_text.as_str()) {
        return Ok(Vec::new());
    }
    Ok(vec![FileEdit {
        path: path.to_path_buf(),
        before_text,
        after_text,
        touched,
    }])
}

/// 当前文件里网关供应商的 (存在, 模型数)。
pub fn inspect(path: &Path, provider: &str) -> (bool, usize) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (false, 0);
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let Ok(doc) = serde_json::from_str::<Value>(text) else {
        return (false, 0);
    };
    let pointer = format!("/providers/{}", escape_token(provider));
    let fallback = format!("/provider/{}", escape_token(provider));
    let Some(p) = get_pointer(&doc, &pointer).or_else(|| get_pointer(&doc, &fallback)) else {
        return (false, 0);
    };
    let n = p
        .get("models")
        .and_then(|m| m.as_object())
        .map(|m| m.len())
        .unwrap_or(0);
    (true, n)
}

fn model_json(m: &GatewayModel) -> Value {
    // OpenCode 文档用 text/image/pdf 这类媒体类型；上游目录给的是
    // image/jpeg、application/pdf 等 MIME，写进去运行时未必认得。
    let input = media_types(&m.input);
    let output = media_types(&m.output);
    let mut o = json!({
        "name": m.name,
        "capabilities": {
            "tools": true,
            "input": input,
            "output": output,
            "reasoning": {"supported": m.reasoning}
        },
        "cost": {
            "input": m.input_price,
            "output": m.output_price,
            "cache": {"read": m.cache_read_price, "write": 0.0}
        }
    });
    if m.context > 0 || m.max_output > 0 {
        let mut limit = Map::new();
        if m.context > 0 {
            limit.insert("context".into(), json!(m.context));
        }
        if m.max_output > 0 {
            limit.insert("output".into(), json!(m.max_output));
        }
        o["limit"] = Value::Object(limit);
    }
    o
}

/// 把上游模态收敛到 OpenCode 文档里的媒体类型，去重并保底 text。
fn media_types(values: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values {
        let s = v.trim().to_ascii_lowercase();
        let canonical = if s == "text" || s.starts_with("text/") {
            "text"
        } else if s == "image" || s.starts_with("image/") {
            "image"
        } else if s == "pdf" || s == "application/pdf" {
            "pdf"
        } else {
            continue;
        };
        if !out.iter().any(|x| x == canonical) {
            out.push(canonical.to_string());
        }
    }
    if out.is_empty() {
        out.push("text".to_string());
    }
    out
}

fn read_optional(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t.strip_prefix('\u{feff}').unwrap_or(&t).to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("读 {} 失败: {e}", path.display())),
    }
}

fn parse_object(
    text: &Option<String>,
    path: &Path,
    default: impl FnOnce() -> Value,
) -> Result<Value, String> {
    match text {
        Some(t) => {
            let v: Value = serde_json::from_str(t).map_err(|e| {
                format!(
                    "{} 不是纯 JSON（有注释/尾逗号时请先清理）: {e}",
                    path.display()
                )
            })?;
            if !v.is_object() {
                return Err(format!("{} 的顶层不是对象", path.display()));
            }
            Ok(v)
        }
        None => Ok(default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::models::ModelKind;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "opencode-fastip-oc-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn gateway() -> GatewayConfig {
        GatewayConfig {
            provider: "laputa".into(),
            listen: "127.0.0.1:8787".into(),
            api_key: "sk-local".into(),
            ..Default::default()
        }
    }

    fn model(id: &str, group: bool) -> GatewayModel {
        GatewayModel {
            id: id.into(),
            name: id.into(),
            context: 1000,
            max_output: 500,
            input: vec!["text".into()],
            output: vec!["text".into()],
            input_price: 0.1,
            output_price: 0.2,
            cache_read_price: 0.01,
            reasoning: true,
            kind: if group {
                ModelKind::Group { members: vec![] }
            } else {
                ModelKind::Upstream
            },
        }
    }

    #[test]
    fn model_media_types_follow_the_docs() {
        let d = tmp("media");
        let p = d.join("opencode.json");
        let mut m = model("m1", false);
        m.input = vec![
            "text".into(),
            "image/jpeg".into(),
            "image/png".into(),
            "application/pdf".into(),
            "audio/wav".into(),
        ];
        let edits = plan(&p, &gateway(), &[m], &TargetSettings::default()).unwrap();
        let doc: Value = serde_json::from_str(&edits[0].after_text).unwrap();
        let caps = &doc["providers"]["laputa"]["models"]["m1"]["capabilities"];
        assert_eq!(caps["input"], json!(["text", "image", "pdf"]));
        assert_eq!(caps["output"], json!(["text"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn writes_provider_models_and_default() {
        let d = tmp("full");
        let p = d.join("opencode.json");
        std::fs::write(
            &p,
            r#"{"providers":{"magpie":{"name":"magpie","models":{}}},"model":"magpie/x"}"#,
        )
        .unwrap();

        let all = vec![model("group/free", true), model("m1", false)];
        let edits = plan(&p, &gateway(), &all, &TargetSettings::default()).unwrap();
        assert_eq!(edits.len(), 1);

        let v: Value = serde_json::from_str(&edits[0].after_text).unwrap();
        assert_eq!(v["model"], "laputa/group/free");
        let pv = &v["providers"]["laputa"];
        assert_eq!(pv["package"], PACKAGE);
        assert_eq!(pv["settings"]["baseURL"], "http://127.0.0.1:8787/v1");
        assert_eq!(pv["settings"]["apiKey"], "sk-local");
        assert_eq!(pv["models"]["group/free"]["limit"]["context"], 1000);
        assert_eq!(pv["models"]["group/free"]["capabilities"]["input"][0], "text");
        assert!(v["providers"]["magpie"].is_object(), "别的供应商不动");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn new_file_gets_schema_and_default_key() {
        let d = tmp("new");
        let p = d.join("opencode.json");
        let edits = plan(
            &p,
            &gateway(),
            &[model("group/free", true)],
            &TargetSettings::default(),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&edits[0].after_text).unwrap();
        assert_eq!(v["$schema"], "https://opencode.ai/config.json");
        assert!(v["providers"]["laputa"].is_object());
        assert_eq!(edits[0].before_text, None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn legacy_provider_key_is_preserved() {
        let d = tmp("legacy");
        let p = d.join("opencode.json");
        std::fs::write(&p, r#"{"provider":{"old":{"name":"old"}}}"#).unwrap();
        let edits = plan(
            &p,
            &gateway(),
            &[model("group/free", true)],
            &TargetSettings::default(),
        )
        .unwrap();
        let v: Value = serde_json::from_str(&edits[0].after_text).unwrap();
        assert!(v["provider"]["laputa"].is_object());
        assert!(v.get("providers").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn comments_are_refused_with_a_clear_message() {
        let d = tmp("jsonc");
        let p = d.join("opencode.json");
        std::fs::write(&p, "{\n  // comment\n  \"providers\": {}\n}").unwrap();
        let err = plan(
            &p,
            &gateway(),
            &[model("group/free", true)],
            &TargetSettings::default(),
        )
        .unwrap_err();
        assert!(err.contains("纯 JSON"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inspect_reads_both_keys() {
        let d = tmp("inspect");
        let p = d.join("opencode.json");
        std::fs::write(
            &p,
            r#"{"providers":{"laputa":{"models":{"a":{},"b":{}}}}}"#,
        )
        .unwrap();
        assert_eq!(inspect(&p, "laputa"), (true, 2));
        assert_eq!(inspect(&p, "nope"), (false, 0));
        let _ = std::fs::remove_dir_all(&d);
    }
}

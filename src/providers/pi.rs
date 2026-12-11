//! pi：`models.json` 里的供应商/模型 + `settings.json` 里的默认与 scoped 模型。

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::gateway::config::GatewayConfig;
use crate::providers::journal::{
    FileEdit, Touched, escape_token, get_pointer, pretty,
};
use crate::providers::models::{self, GatewayModel};
use crate::providers::settings::TargetSettings;

/// pi 的两个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub models: PathBuf,
    pub settings: PathBuf,
}

impl Paths {
    /// `PI_CODING_AGENT_DIR` 或 `~/.pi/agent`。
    pub fn real() -> Self {
        let dir = match std::env::var_os("PI_CODING_AGENT_DIR") {
            Some(p) => PathBuf::from(p),
            None => super::home_dir().join(".pi").join("agent"),
        };
        Self {
            models: dir.join("models.json"),
            settings: dir.join("settings.json"),
        }
    }

    pub fn files(&self) -> [&Path; 2] {
        [&self.models, &self.settings]
    }
}

/// 生成要写入的两份文件；没有变化时返回空表。
pub fn plan(
    paths: &Paths,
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

    let mut edits = Vec::new();

    // ---- models.json
    let models_before = read_optional(&paths.models)?;
    let mut doc = parse_object(&models_before, &paths.models, || {
        json!({"$schema": "https://pi.dev/schemas/models.schema.json", "providers": {}})
    })?;
    if !doc.get("providers").map(Value::is_object).unwrap_or(false) {
        doc["providers"] = json!({});
    }

    let pointer = format!("/providers/{}", escape_token(provider));
    let before = get_pointer(&doc, &pointer).cloned();
    doc["providers"][provider] = json!({
        "name": "本地网关",
        "baseUrl": base,
        "api": "openai-completions",
        "apiKey": key,
        "models": selected.iter().map(model_json).collect::<Vec<_>>(),
    });
    let after = get_pointer(&doc, &pointer).cloned();
    let touched = vec![Touched {
        pointer,
        before,
        after,
    }];
    if let Some(e) = edit(&paths.models, models_before, &doc, touched) {
        edits.push(e);
    }

    // ---- settings.json
    let settings_before = read_optional(&paths.settings)?;
    let mut sdoc = parse_object(&settings_before, &paths.settings, || json!({}))?;
    let mut touched = Vec::new();

    if !default.is_empty() {
        for (field, value) in [
            ("defaultProvider", provider.to_string()),
            ("defaultModel", default.clone()),
        ] {
            let ptr = format!("/{field}");
            let before = sdoc.get(field).cloned();
            sdoc[field] = Value::String(value);
            touched.push(Touched {
                pointer: ptr,
                before,
                after: sdoc.get(field).cloned(),
            });
        }
    }

    // scoped models 完全由网关决定：清掉原来的全部条目（包括其它供应商的），
    // 只写本次勾选的网关路由组与模型；关掉开关时保持原样。
    if settings.scoped_models {
        let next: Vec<Value> = selected
            .iter()
            .map(|m| Value::String(format!("{provider}/{}", m.id)))
            .collect();
        let before = sdoc.get("enabledModels").cloned();
        sdoc["enabledModels"] = Value::Array(next);
        touched.push(Touched {
            pointer: "/enabledModels".into(),
            before,
            after: sdoc.get("enabledModels").cloned(),
        });
    }

    if let Some(e) = edit(&paths.settings, settings_before, &sdoc, touched) {
        edits.push(e);
    }

    Ok(edits)
}

/// 当前文件里网关供应商的 (存在, 模型数)。
pub fn inspect(paths: &Paths, provider: &str) -> (bool, usize) {
    let Ok(text) = std::fs::read_to_string(&paths.models) else {
        return (false, 0);
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return (false, 0);
    };
    let Some(p) = get_pointer(&doc, &format!("/providers/{}", escape_token(provider))) else {
        return (false, 0);
    };
    let n = p
        .get("models")
        .and_then(|m| m.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    (true, n)
}

fn model_json(m: &GatewayModel) -> Value {
    let mut o = json!({
        "id": m.id,
        "name": m.name,
        "cost": {
            "input": m.input_price,
            "output": m.output_price,
            "cacheRead": m.cache_read_price,
            "cacheWrite": 0.0
        }
    });
    if m.reasoning {
        o["reasoning"] = json!(true);
    }
    // pi 的 models.schema.json 只允许 text / image；上游目录用的是
    // image/jpeg、application/pdf 等 MIME，写进去会整份文件校验失败。
    o["input"] = json!(pi_inputs(&m.input));
    if m.context > 0 {
        o["contextWindow"] = json!(m.context);
    }
    if m.max_output > 0 {
        o["maxTokens"] = json!(m.max_output);
    }
    o
}

/// 把上游模态收敛到 pi schema 允许的值，并去重/保底。
fn pi_inputs(modalities: &[String]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for m in modalities {
        let kind = match m.as_str() {
            s if s == "text" || s.starts_with("text/") => "text",
            s if s == "image" || s.starts_with("image/") => "image",
            _ => continue,
        };
        if !out.contains(&kind) {
            out.push(kind);
        }
    }
    if out.is_empty() {
        out.push("text");
    }
    out
}

fn edit(path: &Path, before: Option<String>, doc: &Value, touched: Vec<Touched>) -> Option<FileEdit> {
    if touched.is_empty() {
        return None;
    }
    let after_text = pretty(doc);
    if before.as_deref() == Some(after_text.as_str()) {
        return None;
    }
    Some(FileEdit {
        path: path.to_path_buf(),
        before_text: before,
        after_text,
        touched,
    })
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
            let v: Value = serde_json::from_str(t)
                .map_err(|e| format!("{} 不是合法 JSON: {e}", path.display()))?;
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
            "opencode-fastip-pi-{tag}-{}",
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
    fn writes_provider_defaults_and_scoped_models() {
        let d = tmp("full");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        std::fs::write(
            &paths.settings,
            r#"{"defaultProvider":"magpie","defaultModel":"auto/x","enabledModels":["magpie/auto/x","other/y"]}"#,
        )
        .unwrap();

        let all = vec![model("group/free", true), model("m1", false)];
        let mut settings = TargetSettings::default();
        settings.default_model = "group/free".into();
        let edits = plan(&paths, &gateway(), &all, &settings).unwrap();
        assert_eq!(edits.len(), 2);

        let models: Value = serde_json::from_str(&edits[0].after_text).unwrap();
        let p = &models["providers"]["laputa"];
        assert_eq!(p["baseUrl"], "http://127.0.0.1:8787/v1");
        assert_eq!(p["api"], "openai-completions");
        assert_eq!(p["apiKey"], "sk-local");
        assert_eq!(p["models"][0]["id"], "group/free");
        assert_eq!(p["models"][0]["contextWindow"], 1000);
        assert_eq!(p["models"][0]["cost"]["cacheRead"], 0.01);

        let s: Value = serde_json::from_str(&edits[1].after_text).unwrap();
        assert_eq!(s["defaultProvider"], "laputa");
        assert_eq!(s["defaultModel"], "group/free");
        let enabled: Vec<&str> = s["enabledModels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(enabled, ["laputa/group/free", "laputa/m1"]);

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scoped_models_are_written_even_when_absent_or_empty() {
        let d = tmp("scoped");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        let all = vec![model("group/free", true)];
        let expected = json!(["laputa/group/free"]);

        for before in [r#"{"enabledModels":[]}"#, r#"{}"#] {
            std::fs::write(&paths.settings, before).unwrap();
            let edits = plan(&paths, &gateway(), &all, &TargetSettings::default()).unwrap();
            let s: Value = serde_json::from_str(&edits[1].after_text).unwrap();
            assert_eq!(s["enabledModels"], expected);
        }

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scoped_models_switch_off_keeps_existing_entries() {
        let d = tmp("scoped-off");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        std::fs::write(
            &paths.settings,
            r#"{"enabledModels":["magpie/auto/x"]}"#,
        )
        .unwrap();
        let mut settings = TargetSettings::default();
        settings.scoped_models = false;
        let edits = plan(&paths, &gateway(), &[model("group/free", true)], &settings).unwrap();
        let s: Value = serde_json::from_str(&edits[1].after_text).unwrap();
        assert_eq!(s["enabledModels"], json!(["magpie/auto/x"]));

        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn foreign_and_stale_entries_are_cleared() {
        let d = tmp("stale");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        std::fs::write(
            &paths.settings,
            r#"{"enabledModels":["laputa/group/old","keep/me"]}"#,
        )
        .unwrap();
        let all = vec![model("group/free", true)];
        let edits = plan(&paths, &gateway(), &all, &TargetSettings::default()).unwrap();
        let s: Value = serde_json::from_str(&edits[1].after_text).unwrap();
        assert_eq!(s["enabledModels"], json!(["laputa/group/free"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn model_input_uses_only_pi_schema_values() {
        let d = tmp("modalities");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        let mut m = model("m1", false);
        m.input = vec![
            "text".into(),
            "image/jpeg".into(),
            "image/png".into(),
            "application/pdf".into(),
            "audio/wav".into(),
        ];
        let edits = plan(&paths, &gateway(), &[m], &TargetSettings::default()).unwrap();
        let doc: Value = serde_json::from_str(&edits[0].after_text).unwrap();
        assert_eq!(
            doc["providers"]["laputa"]["models"][0]["input"],
            json!(["text", "image"])
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bad_json_is_refused() {
        let d = tmp("bad");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        std::fs::write(&paths.models, "{ not json").unwrap();
        let err = plan(
            &paths,
            &gateway(),
            &[model("group/free", true)],
            &TargetSettings::default(),
        )
        .unwrap_err();
        assert!(err.contains("不是合法 JSON"), "{err}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn no_selection_is_an_error() {
        let d = tmp("empty");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        let mut s = TargetSettings::default();
        s.models = Some(vec![]);
        assert!(plan(&paths, &gateway(), &[], &s).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn second_plan_is_a_noop() {
        let d = tmp("idempotent");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        std::fs::write(
            &paths.settings,
            r#"{"enabledModels":["keep/me"]}"#,
        )
        .unwrap();
        let all = vec![model("group/free", true), model("m1", false)];
        let mut settings = TargetSettings::default();
        settings.default_model = "group/free".into();

        let first = plan(&paths, &gateway(), &all, &settings).unwrap();
        assert_eq!(first.len(), 2);
        // 模拟真正写盘
        for e in &first {
            std::fs::write(&e.path, &e.after_text).unwrap();
        }

        let second = plan(&paths, &gateway(), &all, &settings).unwrap();
        assert!(second.is_empty(), "同样的输入不应再产生写入: {second:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn inspect_counts_the_gateway_models() {
        let d = tmp("inspect");
        let paths = Paths {
            models: d.join("models.json"),
            settings: d.join("settings.json"),
        };
        std::fs::write(
            &paths.models,
            r#"{"providers":{"laputa":{"models":[{"id":"a"},{"id":"b"}]}}}"#,
        )
        .unwrap();
        assert_eq!(inspect(&paths, "laputa"), (true, 2));
        assert_eq!(inspect(&paths, "nope"), (false, 0));
        let _ = std::fs::remove_dir_all(&d);
    }
}

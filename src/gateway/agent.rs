//! 从请求头识别调用方 agent。
//!
//! 只看 `User-Agent`（必要时辅以 `originator`），不猜测来源。
//! 身份用于概览页区分"是哪一个 agent 发来的请求"，不是安全边界。

use axum::http::HeaderMap;

/// 识别出的调用方。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Client {
    /// 稳定 id（用于颜色/分组），小写。
    pub id: String,
    /// 展示名。
    pub name: &'static str,
}

impl Client {
    fn known(id: &'static str, name: &'static str) -> Self {
        Self {
            id: id.to_string(),
            name,
        }
    }

    fn other() -> Self {
        Self {
            id: "other".to_string(),
            name: "其他",
        }
    }

    fn named(product: &str) -> Self {
        let id = product.to_ascii_lowercase();
        // 未登记的客户端：展示原产品名（截短），id 保持稳定。
        let name = leak_short(product);
        Self { id, name }
    }

    /// 是不是"未知/通用"来源。
    pub fn is_other(&self) -> bool {
        self.id == "other"
    }
}

/// 已知 agent：`ua` 是 User-Agent 第一个产品名的前缀（小写比较）。
struct Known {
    id: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    ua: &'static [&'static str],
}

const KNOWN: &[Known] = &[
    Known {
        id: "pi",
        name: "Pi",
        aliases: &["pi"],
        ua: &["pi"],
    },
    Known {
        id: "opencode",
        name: "OpenCode",
        aliases: &["opencode"],
        ua: &["opencode"],
    },
    Known {
        id: "claude",
        name: "Claude Code",
        aliases: &["claude-code", "claudecode"],
        ua: &["claude-cli", "claude-code"],
    },
    Known {
        id: "codex",
        name: "Codex",
        aliases: &["codex-cli"],
        ua: &["codex", "codex_cli_rs"],
    },
    Known {
        id: "cursor",
        name: "Cursor",
        aliases: &["cursor-agent", "cursor-local"],
        ua: &["cursor"],
    },
    Known {
        id: "gemini",
        name: "Gemini CLI",
        aliases: &["gemini-cli"],
        ua: &["gemini-cli", "gemini"],
    },
    Known {
        id: "copilot",
        name: "Copilot",
        aliases: &["github-copilot", "gh-copilot"],
        ua: &["github-copilot", "copilot"],
    },
    Known {
        id: "cline",
        name: "Cline",
        aliases: &["cline"],
        ua: &["cline"],
    },
    Known {
        id: "roo",
        name: "Roo Code",
        aliases: &["roo-code", "roocode"],
        ua: &["roo-code", "roo"],
    },
    Known {
        id: "kilo",
        name: "Kilo Code",
        aliases: &["kilocode", "kilo-code"],
        ua: &["kilo-code", "kilocode", "kilo"],
    },
    Known {
        id: "droid",
        name: "Droid",
        aliases: &["factory-droid", "factory-cli"],
        ua: &["factory-cli", "droid"],
    },
    Known {
        id: "goose",
        name: "Goose",
        aliases: &["goose"],
        ua: &["goose"],
    },
    Known {
        id: "crush",
        name: "Crush",
        aliases: &["crush"],
        ua: &["crush"],
    },
    Known {
        id: "aider",
        name: "Aider",
        aliases: &["aider"],
        ua: &["aider"],
    },
    Known {
        id: "zed",
        name: "Zed",
        aliases: &["zed"],
        ua: &["zed"],
    },
    Known {
        id: "vscode",
        name: "VS Code",
        aliases: &["vscode"],
        ua: &["vscode"],
    },
    Known {
        id: "windsurf",
        name: "Windsurf",
        aliases: &["windsurf"],
        ua: &["windsurf"],
    },
    Known {
        id: "continue",
        name: "Continue",
        aliases: &["continue"],
        ua: &["continue"],
    },
    Known {
        id: "openclaw",
        name: "OpenClaw",
        aliases: &["openclaw"],
        ua: &["openclaw"],
    },
    Known {
        id: "kimi",
        name: "Kimi Code",
        aliases: &["kimi-code", "kimi-code-desktop", "kimi-cli"],
        ua: &["kimi-code", "kimi-cli", "kimi"],
    },
    Known {
        id: "qoder",
        name: "Qoder",
        aliases: &["qoder"],
        ua: &["qoder"],
    },
    Known {
        id: "trae",
        name: "Trae",
        aliases: &["trae"],
        ua: &["trae"],
    },
    Known {
        id: "augment",
        name: "Augment",
        aliases: &["augment"],
        ua: &["augment"],
    },
    Known {
        id: "swe-agent",
        name: "SWE-agent",
        aliases: &["swe-agent", "mini-swe-agent"],
        ua: &["swe-agent", "mini-swe-agent"],
    },
];

/// HTTP 库 / SDK / 运行时：它们的 UA 说明"怎么发的"，不说明"谁发的"。
const LIBRARIES: &[&str] = &[
    "curl",
    "wget",
    "httpie",
    "postmanruntime",
    "insomnia",
    "bun",
    "node",
    "deno",
    "node-fetch",
    "undici",
    "axios",
    "got",
    "ky",
    "python",
    "python-httpx",
    "httpx",
    "python-requests",
    "requests",
    "python-urllib",
    "urllib3",
    "aiohttp",
    "go-http-client",
    "go-resty",
    "resty",
    "okhttp",
    "java",
    "java-http-client",
    "apache-httpclient",
    "reactor-netty",
    "ruby",
    "faraday",
    "rest-client",
    "guzzlehttp",
    "dart",
    "reqwest",
    "libcurl",
    "openai",
    "asyncopenai",
    "anthropic",
    "asyncanthropic",
    "ai-sdk",
    "google-genai-sdk",
    "vercel-ai-sdk",
    "langchain",
    "llamaindex",
];

/// 识别请求来源。
pub fn identify(headers: &HeaderMap) -> Client {
    // Codex 宿主会在 originator 里报自己（如 T3 Code）。
    if let Some(originator) = header_str(headers, "originator") {
        let l = originator.to_ascii_lowercase();
        if l.starts_with("t3") {
            return Client::known("t3", "T3 Code");
        }
        if let Some(k) = match_known(&l) {
            return Client::known(k.id, k.name);
        }
    }

    let Some(ua) = header_str(headers, "user-agent") else {
        return Client::other();
    };
    identify_ua(ua)
}

fn identify_ua(ua: &str) -> Client {
    let ua = ua.trim();
    if ua.is_empty() {
        return Client::other();
    }
    let product = first_product(ua);
    let l = product.to_ascii_lowercase();

    // 先精确/前缀匹配已知 agent。
    if let Some(k) = match_known(&l) {
        return Client::known(k.id, k.name);
    }

    // SDK/库 UA：后面可能带着真正的 agent 名（"google-genai-sdk/... deepseek-harness/..."）。
    let browser = l == "mozilla" && ua.len() > product.len();
    if browser {
        return match scan_after(ua).0 {
            Some(k) => Client::known(k.id, k.name),
            None => Client::other(),
        };
    }
    if is_library(&l) {
        let (known, named) = scan_after(ua);
        if let Some(k) = known {
            return Client::known(k.id, k.name);
        }
        // 库后面跟了一个非库产品名：它很可能就是真正的 agent。
        if let Some(p) = named {
            return Client::named(&p);
        }
        // 纯库调用：归为 other（舞台上显示"其他"）。
        return Client::other();
    }

    if product.is_empty() {
        return Client::other();
    }
    // 未登记但有明确产品名：保留它，方便调试/后续补表。
    Client::named(product)
}

fn match_known(lower_product: &str) -> Option<&'static Known> {
    KNOWN.iter().find(|k| {
        k.id == lower_product
            || k.aliases.contains(&lower_product)
            || k.ua.iter().any(|p| lower_product.starts_with(p))
    })
}

fn is_library(lower_product: &str) -> bool {
    LIBRARIES.contains(&lower_product)
}

/// 在 UA 后续的产品 token 里找已知 agent（跳过括号注释和库名）。
/// 返回（第一个已知 agent，第一个非库产品名）。
fn scan_after(ua: &str) -> (Option<&'static Known>, Option<String>) {
    let mut depth: i32 = 0;
    let mut out = String::with_capacity(ua.len());
    for ch in ua.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    // 空格/逗号分词；跳过第一个 token（已在外面判断过）。
    let mut first = true;
    let mut named: Option<String> = None;
    for token in out.split([' ', ',', '\t']) {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        let product = token.split('/').next().unwrap_or(token);
        let l = product.to_ascii_lowercase();
        if first {
            first = false;
            continue;
        }
        if l.is_empty() || is_library(&l) {
            continue;
        }
        if let Some(k) = match_known(&l) {
            return (Some(k), named);
        }
        // 只要像产品名（有字母）的 token；最后一个通常是真正的 app
        //（运行时/SDK 在前，app 在后）。
        if product.chars().any(|c| c.is_ascii_alphabetic()) {
            named = Some(product.to_string());
        }
    }
    (None, named)
}

fn first_product(ua: &str) -> &str {
    let token = ua
        .split_whitespace()
        .next()
        .unwrap_or(ua)
        .split(',')
        .next()
        .unwrap_or(ua);
    token.split('/').next().unwrap_or(token).trim()
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// 把未知产品名变成一个短的 &'static str。
///
/// 泄漏是刻意的（要返回 &'static），所以必须缓存：同一个产品名只分配一次，
/// 且缓存有上限——超限后新名字一律归「其他」，防止恶意/猎奇 UA 把进程内存吃光。
fn leak_short(product: &str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    const MAX_CACHED: usize = 256;
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(name) = guard.get(product) {
        return name;
    }
    let mut s: String = product.chars().take(24).collect();
    // 只保留可打印字符
    s = s
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .collect();
    if s.is_empty() || guard.len() >= MAX_CACHED {
        return "其他";
    }
    let leaked: &'static str = Box::leak(s.clone().into_boxed_str());
    guard.insert(product.to_string(), leaked);
    leaked
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderName, HeaderValue};

    fn h(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            let name = HeaderName::from_bytes(k.as_bytes()).unwrap();
            m.insert(name, HeaderValue::from_str(v).unwrap());
        }
        m
    }

    #[test]
    fn identifies_known_agents() {
        assert_eq!(
            identify(&h(&[("user-agent", "pi/0.4.0")])),
            Client::known("pi", "Pi")
        );
        assert_eq!(
            identify(&h(&[("user-agent", "opencode/1.2.3")])),
            Client::known("opencode", "OpenCode")
        );
        assert_eq!(
            identify(&h(&[("user-agent", "claude-cli/2.1.0 (external, cli)")])),
            Client::known("claude", "Claude Code")
        );
        assert_eq!(
            identify(&h(&[("user-agent", "Cursor/2.0")])),
            Client::known("cursor", "Cursor")
        );
        assert_eq!(
            identify(&h(&[("user-agent", "Kilo-Code/1.0")])),
            Client::known("kilo", "Kilo Code")
        );
        assert_eq!(
            identify(&h(&[("user-agent", "github-copilot/1.0")])),
            Client::known("copilot", "Copilot")
        );
    }

    #[test]
    fn codex_originator_wins() {
        let got = identify(&h(&[
            ("user-agent", "codex_cli_rs/0.1"),
            ("originator", "T3 Code"),
        ]));
        assert_eq!(got, Client::known("t3", "T3 Code"));
    }

    #[test]
    fn codex_without_originator_is_codex() {
        assert_eq!(
            identify(&h(&[("user-agent", "codex_cli_rs/0.1")])),
            Client::known("codex", "Codex")
        );
    }

    #[test]
    fn library_only_is_other() {
        assert_eq!(
            identify(&h(&[("user-agent", "curl/8.7.1")])),
            Client::other()
        );
        assert_eq!(
            identify(&h(&[("user-agent", "python-httpx/0.28.0")])),
            Client::other()
        );
        assert_eq!(identify(&h(&[("user-agent", "node")])), Client::other());
        assert_eq!(
            identify(&h(&[("user-agent", "OpenAI/Python 1.0.0")])),
            Client::other()
        );
    }

    #[test]
    fn sdk_ua_can_expose_real_agent_after_it() {
        let got = identify(&h(&[(
            "user-agent",
            "google-genai-sdk/2.32.0 gl-node/v25.8.2 deepseek-harness/0.2.2",
        )]));
        // deepseek-harness 未登记，保留产品名；关键是不被当成 google-genai-sdk
        assert_eq!(got.id, "deepseek-harness");
        assert!(!got.is_other());
    }

    #[test]
    fn browser_and_empty_are_other() {
        assert_eq!(
            identify(&h(&[(
                "user-agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64)"
            )])),
            Client::other()
        );
        assert_eq!(identify(&HeaderMap::new()), Client::other());
        assert_eq!(identify(&h(&[("user-agent", "")])), Client::other());
    }

    #[test]
    fn unknown_product_is_preserved() {
        let got = identify(&h(&[("user-agent", "MyTool/1.0")]));
        assert_eq!(got.id, "mytool");
        assert_eq!(got.name, "MyTool");
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(
            identify(&h(&[("user-agent", "PI/1.0")])),
            Client::known("pi", "Pi")
        );
        assert_eq!(
            identify(&h(&[("user-agent", "OpenCode/0.0.1")])),
            Client::known("opencode", "OpenCode")
        );
    }
}

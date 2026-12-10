//! 真网关冒烟：在进程内起网关，用真实上游验证目录、组解析、转发与流式。
//!
//! 需要一个可用的 `gateway.json`（`%LOCALAPPDATA%\opencode-fastip\gateway.json`），
//! 所以默认忽略：
//!
//! ```powershell
//! cargo test --test gateway_live -- --ignored --nocapture
//! ```

use nsh_app_opencode_fastip::gateway::{config::GatewayConfig, server};

fn install_tls_provider() {
    // 测试里的普通 reqwest client 用默认 provider；网关自己的 client 不用它。
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[tokio::test]
#[ignore = "需要 gateway.json 配好上游"]
async fn gateway_serves_models_and_chat() {
    install_tls_provider();
    let cfg = GatewayConfig::load_or_create();
    let listen = cfg.listen.clone();
    tokio::spawn(async move {
        let _ = server::serve(cfg).await;
    });

    let base = format!("http://{listen}");
    let client = reqwest::Client::new();
    let mut up = false;
    for _ in 0..100 {
        if client
            .get(format!("{base}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            up = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(up, "网关没起来（listener {listen}）");

    let models: serde_json::Value = client
        .get(format!("{base}/v1/models"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let data = models["data"].as_array().unwrap();
    println!("目录+组: {} 条", data.len());
    for g in data.iter().filter(|m| {
        m["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("group/"))
    }) {
        println!(
            "  {} = {}（{} 个成员）",
            g["id"],
            g["name"],
            g["members"].as_array().map(Vec::len).unwrap_or(0)
        );
    }
    assert!(data.iter().any(|m| m["id"] == "group/deepseek-flash"));

    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&serde_json::json!({
            "model": "group/deepseek-flash",
            "messages": [{"role": "user", "content": "只回复: ok"}],
            "max_tokens": 8
        }))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let text = resp.text().await.unwrap();
    println!("chat 状态 {status}: {}", &text[..text.len().min(400)]);
    assert!(status.is_success(), "chat 失败: {text}");

    // 流式
    let resp = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&serde_json::json!({
            "model": "group/deepseek-flash",
            "messages": [{"role": "user", "content": "只回复: ok"}],
            "max_tokens": 8,
            "stream": true
        }))
        .send()
        .await
        .unwrap();
    let status = resp.status();
    let text = resp.text().await.unwrap();
    println!("stream 状态 {status}，前 300 字: {}", &text[..text.len().min(300)]);
    assert!(status.is_success(), "stream 失败: {text}");
    assert!(text.contains("data:"), "不是 SSE: {text}");
}

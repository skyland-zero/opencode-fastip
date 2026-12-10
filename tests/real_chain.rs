//! 真实提权链路的端到端验证（默认跳过）。
//!
//! 前置条件：
//!   1. `cargo build --release --bin apply-hosts`
//!   2. `powershell -File scripts/bootstrap-task.ps1`（一次 UAC）
//!
//! ```powershell
//! cargo test --test real_chain -- --ignored --nocapture
//! ```
//!
//! 这个测试会**真的改 hosts**（把当前 pin 的 IP 转成本工具的托管块）。
//! helper 会先备份到计划任务传入的 `--work-dir`（默认 `%ProgramData%\opencode-fastip`）。

use std::fs;
use std::thread::sleep;
use std::time::{Duration, Instant};

use nsh_app_opencode_fastip::config::Config;
use nsh_app_opencode_fastip::hosts::{self, elevate};

fn hosts_path() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::PathBuf::from(root)
        .join("System32")
        .join("drivers")
        .join("etc")
        .join("hosts")
}

#[test]
#[ignore = "会真的改 hosts，需先注册计划任务"]
fn real_task_chain_writes_hosts() {
    assert_eq!(
        elevate::task_status(),
        elevate::TaskStatus::Ready,
        "计划任务未注册或版本过旧，先跑 scripts/bootstrap-task.ps1"
    );

    let cfg = Config::default();
    let request_id = format!("real-{}", std::process::id());
    let pending = hosts::build_pending(&request_id, "104.18.32.1", &cfg.hosts_entries);

    let path = hosts::write_pending(&pending).expect("应能写 pending.json");
    println!("pending: {}", path.display());

    elevate::run_task().expect("应能触发计划任务");

    // 轮询 result.json
    let t0 = Instant::now();
    let mut result = None;
    while t0.elapsed() < Duration::from_secs(30) {
        if let Some(r) = hosts::read_result(&request_id) {
            result = Some(r);
            break;
        }
        sleep(Duration::from_millis(300));
    }
    let result = result.expect("30 秒内没等到 result.json");
    println!("result: {result:#?}");

    assert!(result.ok, "helper 应成功: {result:?}");
    assert_eq!(result.applied.len(), 3);

    // 校验真实 hosts
    let text = fs::read_to_string(hosts_path()).expect("应能读 hosts");
    assert!(text.contains("# >>> opencode-fastip >>>"), "应写入托管块");
    assert!(text.contains("104.18.32.1 opencode.ai"));
    println!("\nhosts 中的托管块：");
    for line in text.lines() {
        if line.contains("opencode") {
            println!("  {line}");
        }
    }

    // 再跑一次应识别为 unchanged，文件字节不变
    let again = hosts::apply::apply_now("104.18.32.1", &cfg.hosts_entries, Duration::from_secs(30))
        .expect("第二次也应成功");
    println!("\n第二次: action={} removed_foreign={}", again.action, again.removed_foreign);
    assert_eq!(again.action, "unchanged", "第二次应为 unchanged");
    let text2 = fs::read_to_string(hosts_path()).expect("应能读 hosts");
    assert_eq!(text, text2, "文件不应被改写");
}

#[test]
#[ignore = "需要已注册的计划任务"]
fn task_is_registered_with_highest_runlevel() {
    assert_eq!(
        elevate::task_status(),
        elevate::TaskStatus::Ready,
        "计划任务未注册或版本过旧"
    );
    // schtasks 导出的 XML 里应带 HighestAvailable
    let out = std::process::Command::new("schtasks")
        .args(["/Query", "/TN", elevate::TASK_NAME, "/XML"])
        .output()
        .expect("schtasks 应可运行");
    let xml = String::from_utf8_lossy(&out.stdout);
    assert!(
        xml.contains("HighestAvailable"),
        "RunLevel 应为 HighestAvailable"
    );
    assert!(
        xml.contains("apply-hosts.exe"),
        "动作应指向 helper"
    );
    println!("RunLevel 与动作已确认");
}

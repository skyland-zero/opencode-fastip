//! 端到端：决策 → 写 pending → 提权 helper 落盘 → 校验。
//!
//! 用**假的 hosts 文件**，全程不碰真 `C:\Windows\System32\drivers\etc\hosts`。
//!
//! ```powershell
//! cargo test --test pipeline_e2e
//! ```

use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use hosts_core::{ApplyResult, Pending};
use nsh_app_opencode_fastip::config::Config;
use nsh_app_opencode_fastip::decide::{self, Decision, Current};
use nsh_app_opencode_fastip::hosts::build_pending;
use nsh_app_opencode_fastip::probe::Sample;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "opencode-fastip-e2e-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn sample(ip: &str, colo: &str, tls: u32) -> Sample {
    Sample {
        ip: ip.into(),
        colo: colo.into(),
        tcp_ms: tls / 2,
        tls_ms: tls,
        ttfb_ms: tls,
        jitter_ms: 0,
        ema_ms: tls,
        loc: Some("CN".into()),
        exit_ip: None,
        samples: 3,
        api_ms: None,
        chat_ms: None,
    }
}

/// helper 二进制路径。
///
/// 注意：nsh 的 cargo 包装会把测试可执行文件放到
/// `target/debug/build/<crate>/<hash>/out/` 这种嵌套目录，
/// 所以不能只往上看一层，要往上找几层。
fn helper() -> PathBuf {
    // ① 从当前可执行文件往上找
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(|p| p.to_path_buf());
        for _ in 0..8 {
            let Some(d) = dir else { break };
            let candidate = d.join("apply-hosts.exe");
            if candidate.exists() {
                return candidate;
            }
            dir = d.parent().map(|p| p.to_path_buf());
        }
    }
    // ② 退到工程目录下的 target
    for profile in ["debug", "release"] {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(profile)
            .join("apply-hosts.exe");
        if p.exists() {
            return p;
        }
    }
    panic!("找不到 apply-hosts.exe，先跑 `cargo build --bin apply-hosts`");
}

fn run_helper(
    pending: &Pending,
    hosts: &PathBuf,
    result: &PathBuf,
    work: &PathBuf,
) -> ApplyResult {
    let pfile = result.with_file_name("pending.json");
    fs::write(&pfile, serde_json::to_vec_pretty(pending).unwrap()).unwrap();

    let out = Command::new(helper())
        .arg(&pfile)
        .arg("--result")
        .arg(result)
        .arg("--work-dir")
        .arg(work)
        .arg("--hosts")
        .arg(hosts)
        .arg("--no-flush")
        .output()
        .expect("helper 应能启动");

    // 不管成败都读结果，失败时把 result 内容带进断言消息
    let text = fs::read_to_string(result).unwrap_or_default();
    assert!(
        out.status.success(),
        "helper 退出码 {:?}\nstdout={}\nstderr={}\nresult={text}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    serde_json::from_str(&text).expect("result.json 应是合法 JSON")
}

/// 每个测试用自己的临时目录当 `--work-dir`，
/// 否则并行测试会争同一个全局锁（`E_BUSY`）。
fn work_dir(dir: &PathBuf) -> PathBuf {
    dir.join("work")
}

#[test]
fn decision_then_apply_writes_hosts_block() {
    let dir = tmpdir("apply");
    let hosts = dir.join("hosts");
    let result = dir.join("result.json");

    // 起点：一个有其它记录的 hosts
    fs::write(
        &hosts,
        "127.0.0.1 kubernetes.docker.internal\n10.0.0.5 internal.corp.example\n",
    )
    .unwrap();

    // ① 决策：当前 LAX 320ms，池里有 SIN 66ms
    let cfg = Config::default();
    let pool = vec![sample("104.18.32.1", "SIN", 66), sample("172.64.40.1", "SIN", 71)];
    let cur = Current {
        ip: "104.18.11.66".into(),
        colo: "LAX".into(),
        tls_ms: 320,
        score_ms: 320,
        rank_ms: 320,
        since_last_apply: Duration::from_secs(3600),
        consecutive_bad: 0,
        consecutive_better: 1,
    };
    let d = decide::decide(Some(&cur), &pool, &cfg);
    let Decision::Apply { sample: best, .. } = d else {
        panic!("应决定切换，得到 {d:?}");
    };
    assert_eq!(best.ip, "104.18.32.1");

    // ② 组装 pending 并落盘
    let pending = build_pending("e2e-1", &best.ip, &cfg.hosts_entries);
    assert_eq!(pending.entries.len(), 3);

    // ③ helper 执行
    let r = run_helper(&pending, &hosts, &result, &work_dir(&dir));
    assert!(r.ok, "helper 应成功: {r:?}");
    assert_eq!(r.action, "inserted");
    assert_eq!(r.applied.len(), 3);

    // ④ 校验 hosts 内容
    let text = fs::read_to_string(&hosts).unwrap();
    assert!(text.contains("# >>> opencode-fastip >>>"));
    assert!(text.contains("104.18.32.1 opencode.ai"));
    assert!(text.contains("104.18.32.1 www.opencode.ai"));
    assert!(text.contains("104.18.32.1 api.opencode.ai"));
    // 其它记录必须原样保留
    assert!(text.contains("127.0.0.1 kubernetes.docker.internal"));
    assert!(text.contains("10.0.0.5 internal.corp.example"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn second_apply_is_idempotent() {
    let dir = tmpdir("idem");
    let hosts = dir.join("hosts");
    let result = dir.join("result.json");
    fs::write(&hosts, "127.0.0.1 localhost\n").unwrap();

    let cfg = Config::default();
    let pending = build_pending("e2e-2", "104.18.32.1", &cfg.hosts_entries);
    let work = work_dir(&dir);

    let r1 = run_helper(&pending, &hosts, &result, &work);
    assert_eq!(r1.action, "inserted");
    let after_first = fs::read_to_string(&hosts).unwrap();

    let r2 = run_helper(&pending, &hosts, &result, &work);
    assert_eq!(r2.action, "unchanged", "第二次应识别为无变化");
    let after_second = fs::read_to_string(&hosts).unwrap();
    assert_eq!(after_first, after_second, "文件不应被改写");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn switching_ip_replaces_block_and_cleans_foreign_pin() {
    let dir = tmpdir("switch");
    let hosts = dir.join("hosts");
    let result = dir.join("result.json");

    // 别处写了一条 opencode.ai 的旧 pin
    fs::write(&hosts, "172.64.153.71 opencode.ai\n127.0.0.1 localhost\n").unwrap();

    let cfg = Config::default();
    let work = work_dir(&dir);
    let first = build_pending("e2e-3a", "104.18.32.1", &cfg.hosts_entries);
    let r1 = run_helper(&first, &hosts, &result, &work);
    assert!(r1.ok);
    assert_eq!(r1.removed_foreign, 1, "旧 pin 应被清理");

    // 换成另一个 IP
    let second = build_pending("e2e-3b", "172.64.40.1", &cfg.hosts_entries);
    let r2 = run_helper(&second, &hosts, &result, &work);
    assert_eq!(r2.action, "replaced");

    let text = fs::read_to_string(&hosts).unwrap();
    assert!(text.contains("172.64.40.1 opencode.ai"));
    assert!(!text.contains("104.18.32.1"), "旧块应被整块替换");
    assert_eq!(text.matches("# >>> opencode-fastip").count(), 1);
    assert!(text.contains("127.0.0.1 localhost"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn helper_rejects_domain_outside_allow_list() {
    let dir = tmpdir("reject");
    let hosts = dir.join("hosts");
    let result = dir.join("result.json");
    fs::write(&hosts, "127.0.0.1 localhost\n").unwrap();
    let before = fs::read_to_string(&hosts).unwrap();

    let mut pending = build_pending("e2e-4", "1.2.3.4", &["opencode.ai".to_string()]);
    pending.entries.push(hosts_core::HostsEntry::new("1.2.3.4", "evil.example"));

    let pfile = dir.join("pending.json");
    fs::write(&pfile, serde_json::to_vec_pretty(&pending).unwrap()).unwrap();
    let out = Command::new(helper())
        .arg(&pfile)
        .arg("--result")
        .arg(&result)
        .arg("--work-dir")
        .arg(work_dir(&dir))
        .arg("--hosts")
        .arg(&hosts)
        .arg("--no-flush")
        .output()
        .unwrap();
    assert!(!out.status.success(), "应拒绝");

    let r: ApplyResult =
        serde_json::from_str(&fs::read_to_string(&result).unwrap()).unwrap();
    assert!(!r.ok);
    assert_eq!(r.code.as_deref(), Some("E_VALIDATE"));

    // hosts 必须没被动过
    assert_eq!(fs::read_to_string(&hosts).unwrap(), before);

    let _ = fs::remove_dir_all(&dir);
}

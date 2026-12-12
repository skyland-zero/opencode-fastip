//! hosts 块的解析、合并、校验。

use hosts_core::{
    ApplyResult, BlockAction, Error, HostsEntry, Pending, extract_block, is_pinned_domain, merge,
    render_block, validate_entries, validate_hardened, validate_pinned,
};

fn e(ip: &str, domain: &str) -> HostsEntry {
    HostsEntry::new(ip, domain)
}

fn ours() -> Vec<HostsEntry> {
    vec![
        e("104.18.32.1", "opencode.ai"),
        e("104.18.32.1", "www.opencode.ai"),
        e("104.18.32.1", "api.opencode.ai"),
    ]
}

const SAMPLE: &str = "\
# Copyright (c) 1993-2009 Microsoft Corp.

127.0.0.1 kubernetes.docker.internal
10.0.0.5 internal.corp.example
";

// ---------- 渲染 / 解析 ----------

#[test]
fn render_then_extract_roundtrips() {
    let block = render_block(&ours());
    let parsed = extract_block(&block).expect("能解析回同样的条目");
    assert_eq!(parsed, ours());
}

#[test]
fn extract_returns_none_without_block() {
    assert!(extract_block(SAMPLE).is_none());
    assert!(extract_block("").is_none());
}

#[test]
fn extract_ignores_truncated_block() {
    let broken = "# >>> opencode-fastip >>>\n1.2.3.4 opencode.ai\n";
    assert!(extract_block(broken).is_none());
}

// ---------- 合并 ----------

#[test]
fn inserts_into_empty_file() {
    let out = merge("", &ours());
    assert_eq!(out.action, BlockAction::Inserted);
    assert_eq!(extract_block(&out.content), Some(ours()));
}

#[test]
fn appends_after_existing_content_and_keeps_it() {
    let out = merge(SAMPLE, &ours());
    assert_eq!(out.action, BlockAction::Inserted);
    assert!(out.content.contains("127.0.0.1 kubernetes.docker.internal"));
    assert!(out.content.contains("10.0.0.5 internal.corp.example"));
    assert_eq!(extract_block(&out.content), Some(ours()));
}

#[test]
fn merge_is_idempotent() {
    let first = merge(SAMPLE, &ours());
    let second = merge(&first.content, &ours());
    assert_eq!(second.action, BlockAction::Unchanged);
    assert_eq!(second.content, first.content);
}

#[test]
fn replaces_existing_block_without_duplicating() {
    let first = merge(SAMPLE, &ours());
    let new = vec![e("172.64.40.1", "opencode.ai")];
    let second = merge(&first.content, &new);
    assert_eq!(second.action, BlockAction::Replaced);
    assert_eq!(extract_block(&second.content), Some(new.clone()));
    assert_eq!(second.content.matches("# >>> opencode-fastip").count(), 1);
    // 原有其它行还在
    assert!(second.content.contains("127.0.0.1 kubernetes.docker.internal"));
}

#[test]
fn removes_foreign_line_for_claimed_domain() {
    // 别处写了一条 opencode.ai 的 pin（例如 pi 或手工），应被清掉
    let hostile = format!(
        "{SAMPLE}172.64.153.71 opencode.ai\n172.64.153.71 www.opencode.ai\n"
    );
    let out = merge(&hostile, &ours());
    assert_eq!(out.removed_foreign, 2);
    assert!(!out.content.contains("172.64.153.71 opencode.ai"));
    assert!(!out.content.contains("172.64.153.71 www.opencode.ai"));
    // 我们不认领的域名不受影响
    assert!(out.content.contains("127.0.0.1 kubernetes.docker.internal"));
}

#[test]
fn keeps_comments_about_our_domains() {
    let commented = format!("{SAMPLE}# opencode.ai -> 104.25.240.112 (added by pi)\n");
    let out = merge(&commented, &ours());
    assert_eq!(out.removed_foreign, 0);
    assert!(out.content.contains("# opencode.ai -> 104.25.240.112"));
}

#[test]
fn leaves_other_domains_active_lines_alone() {
    let other = format!("{SAMPLE}1.1.1.1 some.other.example\n");
    let out = merge(&other, &ours());
    assert!(out.content.contains("1.1.1.1 some.other.example"));
}

#[test]
fn collapsed_duplicate_blocks() {
    let double = format!(
        "{}{}\n{}",
        render_block(&ours()),
        "",
        render_block(&[e("1.1.1.1", "opencode.ai")])
    );
    let out = merge(&double, &ours());
    assert_eq!(out.content.matches("# >>> opencode-fastip").count(), 1);
    assert_eq!(extract_block(&out.content), Some(ours()));
}

#[test]
fn removes_alias_and_ipv6_foreign_lines() {
    let hostile = format!(
        "{SAMPLE}1.2.3.4 example.com opencode.ai\n::1 opencode.ai\n9.9.9.9 other.example opencode.ai # pin\n"
    );
    let out = merge(&hostile, &ours());
    assert_eq!(out.removed_foreign, 3);
    assert!(!out.content.contains("1.2.3.4 example.com"));
    assert!(!out.content.contains("::1"));
    assert!(out.content.contains("127.0.0.1 kubernetes.docker.internal"));
}

#[test]
fn duplicate_block_is_reported_replaced_not_unchanged() {
    // 条目没变、但文件里有两份块：必须报 Replaced，apply() 才不会跳过清理。
    let one = merge(SAMPLE, &ours()).content;
    let doubled = format!("{one}{}", render_block(&ours()));
    let out = merge(&doubled, &ours());
    assert_eq!(out.action, BlockAction::Replaced);
    assert_eq!(out.content.matches("# >>> opencode-fastip").count(), 1);
}

#[test]
fn non_utf8_hosts_bytes_survive_apply() {
    // GBK 编码的中文注释不能在一次应用后变成替换字符。
    let dir = std::env::temp_dir().join(format!("hosts-core-gbk-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let hosts = dir.join("hosts");
    let mut raw: Vec<u8> = b"127.0.0.1 localhost\r\n# ".to_vec();
    raw.extend_from_slice(&[0xB1, 0xB8, 0xD7, 0xA2]); // GBK「备注」
    raw.extend_from_slice(b" test\r\n");
    std::fs::write(&hosts, &raw).unwrap();

    let backups = dir.join("backups");
    let (action, _) = hosts_core::apply(&hosts, &ours(), Some(&backups), 5).unwrap();
    assert_eq!(action, BlockAction::Inserted);
    let after = std::fs::read(&hosts).unwrap();
    // 原始 GBK 字节原样保留在那一行
    assert!(after.windows(4).any(|w| w == [0xB1, 0xB8, 0xD7, 0xA2]), "{after:?}");
    assert!(String::from_utf8_lossy(&after).contains("opencode.ai"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn handles_crlf_input() {
    let crlf = "127.0.0.1 localhost\r\n10.0.0.5 internal.corp.example\r\n";
    let out = merge(crlf, &ours());
    assert!(!out.content.contains('\r'));
    assert!(out.content.contains("10.0.0.5 internal.corp.example"));
    assert_eq!(extract_block(&out.content), Some(ours()));
}

// ---------- 校验 ----------

#[test]
fn rejects_bad_ip() {
    let bad = vec![e("104.18.32.999", "opencode.ai")];
    assert_eq!(validate_entries(&bad), Err(Error::BadIp("104.18.32.999".into())));
}

#[test]
fn rejects_bad_domain() {
    for d in ["opencode", "-bad.com", "bad-.com", "OpenCode.ai", "a..b"] {
        let bad = vec![e("1.2.3.4", d)];
        assert!(
            matches!(validate_entries(&bad), Err(Error::BadDomain(_))),
            "{d} 应被拒绝"
        );
    }
}

#[test]
fn rejects_empty_and_duplicates() {
    assert_eq!(validate_entries(&[]), Err(Error::Empty));
    let dup = vec![e("1.2.3.4", "opencode.ai"), e("1.2.3.4", "opencode.ai")];
    assert_eq!(
        validate_entries(&dup),
        Err(Error::DuplicateDomain("opencode.ai".into()))
    );
}

#[test]
fn enforces_allow_list() {
    let allowed = vec!["opencode.ai".to_string(), "www.opencode.ai".to_string()];
    let entries = vec![e("1.2.3.4", "opencode.ai"), e("1.2.3.4", "evil.example")];
    assert_eq!(
        validate_hardened(&entries, &allowed),
        Err(Error::DomainNotAllowed("evil.example".into()))
    );
    assert!(validate_hardened(&[e("1.2.3.4", "opencode.ai")], &allowed).is_ok());
}

#[test]
fn empty_allow_list_is_rejected() {
    assert_eq!(
        validate_hardened(&[e("1.2.3.4", "opencode.ai")], &[]),
        Err(Error::EmptyAllowList)
    );
}

#[test]
fn pinned_policy_allows_opencode_subdomains() {
    for d in ["opencode.ai", "www.opencode.ai", "api.opencode.ai", "a.b.opencode.ai"] {
        assert!(is_pinned_domain(d), "{d} 应在固定策略内");
        assert!(validate_pinned(&[e("1.2.3.4", d)]).is_ok());
    }
}

#[test]
fn pinned_policy_rejects_lookalike_domains() {
    for d in ["evil.example", "opencode.ai.evil.com", "notopencode.ai"] {
        assert!(!is_pinned_domain(d), "{d} 不应在固定策略内");
        assert_eq!(
            validate_pinned(&[e("1.2.3.4", d)]),
            Err(Error::DomainNotAllowed(d.into()))
        );
    }
}

// ---------- 交换格式 ----------

#[test]
fn pending_and_result_roundtrip() {
    let p = Pending {
        request_id: "r1".into(),
        entries: ours(),
    };
    let json = serde_json::to_string(&p).unwrap();
    let back: Pending = serde_json::from_str(&json).unwrap();
    assert_eq!(back.request_id, "r1");
    assert_eq!(back.entries, ours());

    let r = ApplyResult::err("r1", "E_IO", "disk on fire");
    let json = serde_json::to_string(&r).unwrap();
    let back: ApplyResult = serde_json::from_str(&json).unwrap();
    assert!(!back.ok);
    assert_eq!(back.code.as_deref(), Some("E_IO"));
}

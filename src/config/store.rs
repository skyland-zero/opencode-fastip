//! 配置的读写：原子落盘、损坏兜底。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::Config;

/// 读取配置。
///
/// - 文件不存在 → 返回默认值，且 `created = true`
/// - 文件损坏 → 备份成 `config.json.broken`，返回默认值，`recovered = true`
/// 隔离坏配置：改名到 `.broken`（已有则加时间戳后缀，不覆盖上一份证据）。
/// rename 失败（文件被占用）时原样留着——绝不删原文件，下次启动还找得到。
fn quarantine(path: &Path) {
    let mut broken = path.with_extension("json.broken");
    if broken.exists() {
        broken = path.with_extension(format!("json.broken-{}", crate::log::now_ms()));
    }
    let _ = fs::rename(path, &broken);
}

pub fn load_or_default(path: &Path) -> Loaded {
    if !path.exists() {
        let mut cfg = Config::default();
        let fixed = cfg.sanitize();
        // 首次启动真的写一份默认配置（调用方日志写着「已写入默认配置」）。
        let _ = save(path, &cfg);
        return Loaded {
            config: cfg,
            created: true,
            recovered: false,
            fixed,
        };
    }

    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                let fixed = cfg.sanitize();
                Loaded {
                    config: cfg,
                    created: false,
                    recovered: false,
                    fixed,
                }
            }
            Err(_) => {
                quarantine(path);
                let mut cfg = Config::default();
                let fixed = cfg.sanitize();
                Loaded {
                    config: cfg,
                    created: false,
                    recovered: true,
                    fixed,
                }
            }
        },
        Err(_) => {
            // 读不到（占用/权限）：原文件可能完好，不隔离也不删，只回默认值并标记 recovered，
            // 调用方应提示用户——之后任何一次保存都会覆盖它，所以不能静默。
            let mut cfg = Config::default();
            let fixed = cfg.sanitize();
            Loaded {
                config: cfg,
                created: false,
                recovered: true,
                fixed,
            }
        }
    }
}

/// `load_or_default` 的结果。
#[derive(Debug, Clone)]
pub struct Loaded {
    pub config: Config,
    pub created: bool,
    pub recovered: bool,
    /// 被 `sanitize` 修正过的字段。
    pub fixed: Vec<&'static str>,
}

/// 原子保存：写临时文件 → fsync → rename。
pub fn save(path: &Path, cfg: &Config) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::other(e.to_string()))?;

    // 临时名带 pid+时间：两个实例同时保存不会共用一个 tmp 互相截断。
    let tmp: PathBuf = path.with_extension(format!(
        "json.tmp{}-{}",
        std::process::id(),
        crate::log::now_ms()
    ));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "opencode-fastip-cfg-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_file_yields_defaults() {
        let d = tmpdir("missing");
        let p = d.join("config.json");
        let l = load_or_default(&p);
        assert!(l.created);
        assert!(!l.recovered);
        assert_eq!(l.config.probe_domain, "opencode.ai");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn save_then_load_roundtrips() {
        let d = tmpdir("roundtrip");
        let p = d.join("config.json");
        let mut c = Config::default();
        c.interval_minutes = 15;
        c.colos = vec!["LAX".into()];
        save(&p, &c).unwrap();

        let l = load_or_default(&p);
        assert!(!l.created);
        assert!(!l.recovered);
        assert_eq!(l.config.interval_minutes, 15);
        assert_eq!(l.config.colos, vec!["LAX"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn corrupt_file_is_quarantined() {
        let d = tmpdir("corrupt");
        let p = d.join("config.json");
        fs::write(&p, b"{ this is not json").unwrap();

        let l = load_or_default(&p);
        assert!(l.recovered);
        assert_eq!(l.config.probe_domain, "opencode.ai");
        assert!(
            p.with_extension("json.broken").exists(),
            "坏文件应被留证"
        );
        assert!(!p.exists(), "坏文件应被移走");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn out_of_range_values_are_fixed_on_load() {
        let d = tmpdir("fix");
        let p = d.join("config.json");
        fs::write(&p, br#"{"interval_minutes":0,"colos":["sin"]}"#).unwrap();

        let l = load_or_default(&p);
        assert!(l.fixed.contains(&"interval_minutes"));
        assert_eq!(l.config.interval_minutes, 5);
        assert_eq!(l.config.colos, vec!["SIN"]);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn save_creates_parent_dirs() {
        let d = tmpdir("mkdir");
        let p = d.join("nested").join("deep").join("config.json");
        save(&p, &Config::default()).unwrap();
        assert!(p.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn no_tmp_file_left_behind() {
        let d = tmpdir("notmp");
        let p = d.join("config.json");
        save(&p, &Config::default()).unwrap();
        let leftovers: Vec<_> = fs::read_dir(&d)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "残留临时文件: {leftovers:?}");
        let _ = fs::remove_dir_all(&d);
    }
}

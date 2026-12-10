//! 配置的读写：原子落盘、损坏兜底。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use super::Config;

/// 读取配置。
///
/// - 文件不存在 → 返回默认值，且 `created = true`
/// - 文件损坏 → 备份成 `config.json.broken`，返回默认值，`recovered = true`
pub fn load_or_default(path: &Path) -> Loaded {
    if !path.exists() {
        let mut cfg = Config::default();
        let fixed = cfg.sanitize();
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
                // 损坏：留个证据再回默认
                let broken = path.with_extension("json.broken");
                if broken.exists() {
                    let _ = fs::remove_file(&broken);
                }
                if fs::rename(path, &broken).is_err() {
                    // Windows 上 rename 可能因占用失败；至少移走坏文件，避免每次都命中损坏内容。
                    let _ = fs::remove_file(path);
                }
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

    let tmp: PathBuf = path.with_extension("json.tmp");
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

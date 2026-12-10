//! Runs the Rust application directly on the machine's native backend.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::io::Write;

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

/// M0 spike: 验证打包产物是否保留 argv。
fn spike_args() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if !args.iter().any(|a| a == "--spike-args") {
        return false;
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("opencode-fastip");
    let _ = std::fs::create_dir_all(&base);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(base.join("spike.log"))
    {
        let _ = writeln!(f, "[args] argc={} argv={:?}", args.len(), args);
    }
    true
}

/// 窗口/任务栏图标（仅开发运行时用：打包后的 exe 自带图标资源，会忽略它）。
#[cfg(target_os = "windows")]
fn app_icon() -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets")
        .join("icon.ico");
    path.is_file().then_some(path)
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    if spike_args() {
        return std::process::ExitCode::SUCCESS;
    }
    env_logger::init();
    // 调试用：OF_MINIMAL=1 跑一个最简单的根组件，用于隔离"窗口不显示"这类问题
    if std::env::var_os("OF_MINIMAL").is_some() {
        return platform::run_app(
            platform::AppSource::Rust(platform::Root::of::<
                nsh_app_opencode_fastip::ui::MinimalApp,
            >()),
            platform::AppOptions {
                title: "opencode-fastip".to_owned(),
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                app_id: "com.skyland.opencodefastip".to_owned(),
                // 登录项（开机自启）：只有打包后的独立应用才有，
                // `cargo run` 下读恒为 false、写返回 Unavailable。
                #[cfg(target_os = "windows")]
                login_item: true,
                #[cfg(target_os = "windows")]
                icon: app_icon(),
                size: (440, 620),
                ..Default::default()
            },
        );
    }
    platform::run_app(
        platform::AppSource::Rust(
            platform::Root::of::<nsh_app_opencode_fastip::App>()
                .tokens(nsh_app_opencode_fastip::ui::theme::tokens()),
        ),
        platform::AppOptions {
            title: "opencode-fastip".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "com.skyland.opencodefastip".to_owned(),
            // 登录项（开机自启）：只有打包后的独立应用才有。
            #[cfg(target_os = "windows")]
            login_item: true,
            #[cfg(target_os = "windows")]
            icon: app_icon(),
            size: (440, 620),
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use the TSX entry with nsh run for iOS and Android."
);

# M0 环境与 spike 结果

日期：2026-12-09 · 全部为本机实测，非推断

---

## 1. 工具链

| 项 | 结果 |
|---|---|
| rustup | `rustup-init.exe` 12.8 MB，USTC 镜像 **12.7 MB/s**，SHA256 校验通过 |
| Rust | `rustc 1.100.1` / `cargo 1.100.1`，`stable-x86_64-pc-windows-msvc`，minimal profile |
| MSVC | 已有 **Visual Studio 18 Enterprise** + Windows SDK 10.0.26100（无需新装） |
| LLVM/libclang | **不需要**（纯 Rust 应用不编译 QuickJS 绑定） |
| cargo 镜像 | `rsproxy.cn` sparse index：索引 **525 KB/s** vs 官方 **59 KB/s**；.crate 下载 63–145 KB/s |
| 首次 `cargo build` | **4 分 48 秒**，产物 `nsh-app-opencode-fastip.exe` 49 MB |
| running | `cargo build` 后直接 `Start-Process` 运行，自动退出正常 |

---

## 2. Spike 结果

### #1 `cargo build` 通过 ✅

```
Compiling nsh-core v0.9.0 / nsh-base / nsh-engine / nsh-platform-windows
Finished `dev` profile in 4m 48s
```

### #2 托盘常驻 ✅

```rust
set_quit_mode(QuitMode::Explicit);
set_tray(tray().tooltip(..).menu([..]).on_click(..));
```

- 进程在无窗口打开的情况下持续运行
- `set_interval(3s)` 稳定触发 4 次 / 12 秒
- `set_timeout(9s)` / `(12s)` 准时触发
- `quit()` 干净退出，`Start-Process` 的 `HasExited` 为 true
- 打包产物（release runner）同样通过

### #3 开机自启 ✅（但仅打包产物可用）

| 运行方式 | `launch_at_login()` | `set_launch_at_login(true)` |
|---|---|---|
| `cargo run` / 直接跑 debug exe | `false` | **`Err(Unavailable)`** |
| `nsh package` 产物 | `false` → `true` | **`Ok`**，且下次启动读到 `true` |

写入位置（实测）：
```
HKCU\Software\Microsoft\Windows\CurrentVersion\Run
  com.skyland.opencodefastip = "D:\...\.nsh\out\opencode-fastip\opencode-fastip.exe"
```
- 值名 = `nsh.json` 的 `id`
- **测试后已删除该注册表项**（否则下次登录会自动拉起 spike 构建）

### #4 打包产物 argv ❌ 不成立

```
.nsh\out\opencode-fastip\opencode-fastip.exe --spike-args "hello world"
→ 没有写 [args] 日志，而是直接启动了 GUI（App mounted）
```

**原因**：`nsh package` 产出的是 NSH 的 **release runner**，把 crate 的 root 组件编译进去；
**我们的 `src/main.rs` 在打包产物里根本不执行**，所以 argv 分支无效。

对照：`target\debug\*.exe --spike-args` 能正常读到 3 个参数（含带空格的那个）。

**结论**：`--apply-hosts` 单二进制方案作废 → 改用独立 bin target（见 §4）。

### #5 `nsh-testing` headless ⬜ 未测

打包耗时长（见 §3），headless 测试留到 M1 一起验证。

---

## 3. 打包耗时（重要）

```
✓ built the Rust crate nsh-app-opencode-fastip     2m 51s
✓ built the Windows runner of nsh-app-opencode-fastip  16m 36s   ← 首次
✓ packaged .nsh\out\opencode-fastip                   1.3s
warn 没装 Inno Setup 6，只写了 .iss，没生成 setup.exe
```

- 首次 **19.6 分钟**；runner 增量编译后应显著加快（待测）

产物：
```
.nsh/out/opencode-fastip/
├── opencode-fastip.exe        19.61 MB
├── dxcompiler.dll             21.42 MB
└── nsh/app.json
```

---

## 4. 由 spike 得出的设计修正

### 4.1 `data_dir()` 的行为

| 运行方式 | `data_dir()` |
|---|---|
| `cargo run` | `C:\Users\<u>\AppData\Roaming\default`（应用 id 未生效） |
| 打包产物 | `C:\Users\<u>\AppData\Roaming\com.skyland.opencodefastip` ✅ |

→ 打包后正确；开发期为 `default`。计划任务要读的路径必须**在两种情况下都可预测**，
因此配置与 `pending.json` 仍放在**自算路径** `%LOCALAPPDATA%\opencode-fastip\`。

### 4.2 提权落盘改为独立 bin

```
src/bin/apply-hosts.rs  →  apply-hosts.exe   （只依赖 std + hosts-core）
```
- 计划任务动作：`"<安装目录>\apply-hosts.exe" "<dataDir>\pending.json"`
- `nsh package` **不会**打包额外 bin（产物只有 3 个文件），需安装脚本补一步：
  1. `cargo build --release --bin apply-hosts`
  2. `nsh package --target windows`
  3. 把 `target\release\apply-hosts.exe` 拷进 `.nsh\out\opencode-fastip\`
  4. `ISCC.exe .nsh\out\opencode-fastip.iss`
- `.iss` 的 `[Files] Source: "opencode-fastip\*"` 会带上它（已确认该行存在）

### 4.3 `hosts` 逻辑应独立成 crate

`--apply-hosts` 的 helper 不应链接 `nsh-core`（20 MB + tokio）：
- 新建纯 std 的 `crates/hosts-core`（patch / parse / render / diff）
- 主 crate 与 `apply-hosts` bin 都依赖它
- 单测写在 `hosts-core` 内，`cargo test -p hosts-core` 秒级完成

→ 这与 D2「单 crate」冲突，需要确认（见 DECISIONS D2 修订）。

---

## 5. 环境副作用清单（已清理）

| 项 | 状态 |
|---|---|
| `HKCU\...\Run\com.skyland.opencodefastip` | ✅ 已删除 |
| `.nsh/out/`（打包产物 190 MB） | 保留，供后续验证 |
| `%TEMP%\nsh-rust-scaffold`、`rustup-dl`、`rust-hello` | 可删 |
| `cargo-build.log`、`spike-*.txt` | 可删（已在 .gitignore 里只忽略 *.log） |

---

## 6. 遗留待办

| # | 事项 | 何时 |
|---|---|---|
| 1 | `nsh-testing::Headless` 在 Windows 后端验证 | M1 |
| 2 | Inno Setup 6 安装（生成 setup.exe） | M6 |
| 3 | 计划任务注册与 `schtasks` 触发链验证 | M3 |
| 4 | runner 增量编译耗时复测 | M4 前 |

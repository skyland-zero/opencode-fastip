# M4 UI · 结果

日期：2026-12-09 · 真机截图验证（Windows 11 / 168 DPI = 1.75×）

---

## 1. 交付

| 文件 | 行数 | 内容 |
|---|---|---|
| `src/log/mod.rs` | 300 | 环形日志（500 条）+ 级别/动作筛选 + 导出，9 个单测 |
| `src/ui/state.rs` | 700 | 全部信号、探测/应用/暂停/定时逻辑、纯函数 15 个单测 |
| `src/ui/mod.rs` | 190 | 根组件、托盘、主窗口声明、每秒心跳 |
| `src/ui/status.rs` | 400 | 状态页：状态条 / 主卡片 / 代理警告 / 三按钮 / 候选表 / 摘要 |
| `src/ui/settings.rs` | 330 | 设置页：周期 / 守护 / 确认 / 域名 / 机房优先级 / 阈值 / 系统 / 高级 |
| `src/ui/logs.rs` | 160 | 日志页：级别+动作筛选、等宽输出、导出/清空 |
| `src/ui/widgets.rs` | 190 | 卡片、段标题、徽章、按钮、自绘开关、圆点 |

界面完全用 Rust 写，**零 TSX**。

---

## 2. 两个必须记下来的 NSH 约束

### 2.1 根组件渲染在**隐藏的 host** 里

第一版把 UI 直接 `return view()...` 当根，结果：进程活着、日志在跑、探测在跑，
但窗口 `IsWindowVisible == false`，`main_window().show()` 是**空操作**：

> `WindowRef::show`：*"The app root's ref never shows: the host is invisible in window model v2."*

正解是声明式窗口：

```rust
window()
    .id("main")
    .title("opencode-fastip")
    .default_size(size(px(440.0), px(520.0)))
    .open(move || s.win_open.get())              // 关掉只是隐藏
    .on_open_change(move |e: &OpenChange| { if !e.open { s.win_open.set(false) } })
    .content(move || root(state.clone()))
```

托盘「打开窗口」= `win_open.set(true)`，不再碰 `main_window()`。

**教训**：NSH 桌面端的"应用根"和"用户窗口"是两件事。

### 2.2 `nsh/base` 的控件**没有外观**

`Switch` 有 `track_style` / `thumb_style` 但默认全空 —— 界面上直接**看不见**。
`Button` 同理（需要自己给 `bg` / `rounded` / 文字色）。

`Switch` 自绘的成本高于收益，所以做了 `widgets::switch_pill`：
40×22 的药丸 + 16×16 圆钮，`pl` 在 3/21 之间切，`bg` 在 `border`/`primary` 之间切。

---

## 3. 屏幕适配（实测数据）

| 项 | 值 |
|---|---|
| 物理分辨率 | 1646 × 1029 |
| DPI | 168 → 缩放 1.75× |
| 逻辑可用 | 940 × **588** |
| 最终窗口 | 440 × 520（逻辑）= 794 × 974（物理） |

设计稿写的 440×660 **放不下**（+标题栏 32 = 692 > 588）。
所以：窗口 440×520，状态页整体可滚动，候选表固定 190 高（约 4 行 + 内部滚动）。

---

## 4. 行为验证（真机点击）

| 操作 | 结果 |
|---|---|
| 启动 | 窗口自动显示，5 秒后跑第一轮，之后按周期 |
| 状态页 | `● 运行中 / 下次检测 29:55`，IP 24px 等宽，机房徽章 + TLS |
| 代理警告 | 出口 `203.10.98.186 (JP)` → 琥珀色横幅 |
| 候选表 | 6 行，IP / 机房 / TCP / TLS，按 TLS 升序 |
| 摘要行 | `762 候选 → 可达 762 → 精测 64 → 合格 6 · 粗筛 184ms / 精测 5.9s` |
| 设置页 | 周期 10/30/60 高亮可读，开关可见，域名可删可加，机房 ↑↓✕ |
| 日志页 | 等宽、级别着色、筛选 chip、导出/清空 |
| 页脚 | `提权 ✓ 已就绪  v0.1.0` |

---

## 5. 本轮修掉的三个逻辑问题

### 5.1 代理开着时**不许自动应用**

第一次真机跑，代理出口是 JP，测到的全是 NRT（TCP 1–4ms），
守护模式直接把 hosts 写成了 NRT 的 IP —— 关掉代理后这条线路反而更慢。

现在：

```rust
if self.proxy.get().is_some() {
    self.log(Level::Skip, Action::Decide, "检测到代理，跳过自动应用（避免写入隧道线路的结果）");
    return;
}
```

手动「立即应用」仍然允许（人明确要求）。

### 5.2 机房未知不等于"机房不被允许"

刚启动时 hosts 里只有一个 IP，没有机房信息（`colo = ""`），
旧逻辑走到 `!colo_allowed("")` → 判定 `ColoNotAllowed` → 立刻重写 hosts。

新增分支：

```rust
if cur.colo.is_empty() || cur.tls_ms == 0 {
    if cur.ip == best.ip { return Keep(AlreadyBest) }   // 已经最优，别白写
    return Apply { reason: NoCurrent };
}
if cur.ip == best.ip { return Keep(AlreadyBest) }
```

同时新增 `KeepReason::AlreadyBest`（"当前已是最优"），日志不再说谎。

### 5.3 当前 IP 在本轮候选里时补齐机房/延迟

`current` 从 hosts 读出来只有 IP。探测结束后如果这个 IP 出现在候选里，
就把机房和 TLS 填回去，主卡片不再显示 `—`。

---

## 6. 测试

```
cargo test                                   104 单测 + 4 端到端
cargo test --test real_chain -- --ignored     2（真的写 hosts）
cargo test --test live_probe -- --ignored     5（真的打 Cloudflare）
```

`cargo test` 全绿。真机链路复测：`action=replaced` → 第二次 `unchanged`。

---

## 7. 还没做（M5 / M6）

| 项 | 说明 |
|---|---|
| 阈值滑块 | 现在是只读展示，改值走 `config.json` |
| 机房拖拽排序 | 只有 ↑↓，拖动待做（`PanGesture` 可用） |
| 最近切换历史 | 现在只显示上一轮摘要，没有持久化历史 |
| 托盘左键小卡 | 未做，只有右键菜单 |
| 安装包 | `.nsh\out\opencode-fastip.iss` 已生成；需 Inno Setup 6 才能出 installer |

M5 已完成的部分：定时检测、日志按 `log_keep_days` 裁剪、开机自启（`set_launch_at_login`，仅打包产物生效）。

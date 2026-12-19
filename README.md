# 定时提醒（Rust + windui 全屏周期提醒工具）

一个用 Rust 编写的 Windows 桌面小工具：点击“开始计时”后，按照自定义周期循环弹出全屏置顶提醒，提醒文字和是否播放提示音都可以自行设置。

- **现代界面**：基于 Rust + windui 0.40 构建，暖米白 + 深墨绿 + 琥珀橙配色，单个 EXE、无运行时依赖
- **自定义周期与内容**：支持时 / 分 / 秒设置、常用周期预设，提醒内容最多 200 字且支持多行
- **全屏强提醒**：到点弹出全屏置顶提醒，大字号自适应换行，可按需关闭提示音
- **托盘常驻**：关闭窗口只隐藏到系统托盘，计时与提醒在后台继续，右键菜单退出
- **低内存**：复用 QDirLite 的 windui 单缓冲补丁，主界面待机 / 计时中专用工作集约 8.3–8.5 MB

## 界面预览

以下截图使用默认的 5 分钟周期与默认提醒文案。

**主界面（待开始）**

![主界面（待开始）](assets/screenshots/main.png)

**计时中**

![计时中](assets/screenshots/running.png)

**全屏提醒弹窗（预览模式）**

![全屏提醒弹窗](assets/screenshots/reminder.png)

## 直接运行

双击运行打包好的 `定时提醒.exe`（Windows 10 / 11 64 位），或按下文“从源码构建”自行编译。

首次启动的默认设置：

- 提醒周期：5 分钟
- 提醒内容：`该休息一下了，起来活动活动吧！`
- 弹出时播放提示音：开启

不需要安装 Rust 环境或额外的运行库；界面由 windui 直接调用 Windows 自带的字体与绘制 API（Microsoft YaHei UI），启动快、占用低。

## 使用方法

1. **设置提醒周期**：在“提醒周期”卡片里直接修改“小时 / 分钟 / 秒”数字，或点击预设按钮（1 分钟、5 分钟、10 分钟、25 分钟、1 小时）。
2. **设置提醒内容**：在“提醒内容”文本框中输入，最多 200 字，支持多行。全屏弹窗会按屏幕大小自动调整字号并居中显示。
3. **提示音**：左下角开关控制弹出时是否播放系统提示音。
4. **点击“开始计时”**：右侧状态卡开始倒计时，显示剩余时间、圆环进度和下次提醒的具体时刻。
5. **等待触发**：倒计时归零后，自动弹出全屏置顶提醒。

运行后右侧按钮会变为“立即提醒”和“停止定时”：

- **立即提醒**：不等倒计时，马上弹出一次正式提醒。
- **停止定时**：停止当前定时，回到待开始状态，之后可以修改周期和提醒内容。

开始前可以点击“预览全屏弹窗”查看全屏效果；预览不会启动或影响正在进行的倒计时。设置不合法时（周期为 0 或内容为空），状态卡说明文字会直接给出提示。

## 全屏弹窗操作

- **知道了，继续**（或按 `Enter` / `Esc`）：关闭弹窗，并开始一轮完整的新周期倒计时。
- **停止定时**：关闭弹窗并结束定时（仅在正式提醒中显示；预览模式不显示）。
- 弹窗为独立的全屏、无边框、置顶窗口，显示在程序窗口所在的那块显示器上；出现后会主动切到前台，保证在其它软件里打字时 `Enter` / `Esc` 也能直接作用于弹窗。

计时语义：每轮从“关闭弹窗的那一刻”重新计一个完整周期，避免关闭弹窗后立刻再次弹出。

## 关闭与托盘

- 启动后通知区域（系统托盘）常驻“定时提醒”图标。
- 点击主窗口右上角关闭按钮（或按 `Alt+F4`）：**只隐藏到托盘**，程序不会退出；正在进行的倒计时和到点全屏提醒继续生效。
- **左键单击 / 双击**托盘图标（或右键菜单“打开主界面”）：恢复显示主窗口。
- **右键单击**托盘图标：弹出菜单，包含“打开主界面 / 隐藏到托盘 / 退出”；点击 **“退出”** 才会真正结束程序并移除托盘图标。

## 程序图标

图标沿用界面的配色与圆角语言：**深墨绿圆角方形底 + 琥珀橙闹钟圆环 + 奶油白指针**，顶部两只半圆铃铛和外圈粗环在 16 px 托盘尺寸下仍能一眼认出。

- 多尺寸 `assets/timer.ico` 包含 16 / 20 / 24 / 32 / 40 / 48 / 64 / 128 / 256 px 共 9 档 32 位带透明通道图标。
- `app.rc` 定义图标资源（资源 ID 1），预编译为 `app.res`；`build.rs` 把 `app.res` 与 `app.manifest`（PerMonitorV2 高 DPI、Common Controls v6）链接进 EXE。
- 运行时从内嵌 PNG / 原始 RGBA 加载图标：`icon-64.png` 用于窗口大图标（任务栏、Alt+Tab），`icon-32.png` 用于自定义标题栏，`icon-32.rgba` 用于系统托盘。
- 高清原图保存在 `assets/icon.png`（512×512），可用于文档、快捷方式或后续再生成其它尺寸。

## 设置自动保存

修改周期、内容、提示音，或开始 / 停止 / 预览时，设置会自动保存到：

```
%APPDATA%\RustTimerReminder\config.json
```

- 想恢复默认，删除该文件后重启程序即可。
- 配置文件损坏或字段越界时，程序会自动回退到默认值或把数值限制在有效范围内。
- 开发或便携使用时可设置环境变量 `TIMER_REMINDER_CONFIG_DIR` 指定配置目录。

配置文件格式：

```json
{
  "hours": 0,
  "minutes": 5,
  "seconds": 0,
  "message": "该休息一下了，起来活动活动吧！",
  "sound": true
}
```

周期范围为小时 0–99、分钟 0–59、秒 0–59，总时长至少 1 秒；内容为空白时不能开始。

## 从源码构建

环境要求：Rust 稳定版（edition 2024，实测 `rustc 1.97.1`）+ MSVC 工具链（`x86_64-pc-windows-msvc`）。windui 0.40 已以 vendored 形式放在 `vendor/windui`，离线即可构建；图标资源 `app.res` 已随仓库提供，无需额外构建工具。

```powershell
cargo run --release      # 编译并运行
cargo test               # 运行单元测试（16 项）
cargo build --release    # 生成 target\release\timer-reminder.exe
```

Release 构建产物为 `target\release\timer-reminder.exe`（约 2.16 MB，含内嵌图标与 manifest）。如本地打包，可将其复制并重命名为 `dist\定时提醒.exe`；`target/`、`dist/`、`.cargo/` 等本地目录均已写入 `.gitignore`，不会提交到仓库。

> 本机 `target` 目录可重定向到自定义构建缓存（`.cargo/config.toml` 的 `build.target-dir`，该文件不纳入版本管理）。修改图标后可重新生成资源：
> `rc.exe /fo app.res app.rc`（Windows Kits 10 的 `rc.exe`）。

## 项目结构

```
Cargo.toml / Cargo.lock
LICENSE        MIT 开源许可证
build.rs       构建脚本：链接 app.res 图标资源并嵌入 app.manifest（PerMonitorV2 DPI / Common Controls v6）
app.rc         Windows 资源脚本（1 ICON "assets/timer.ico"）
app.res        预编译的资源文件（由 rc.exe 从 app.rc 编译）
app.manifest   应用清单（DPI 感知与通用控件版本）
vendor/windui/ windui 0.40 源码（含 QDirLite 单缓冲优化补丁，MIT）
.gitignore     忽略 target/、dist/、.cargo/ 等本地构建产物
assets/
  timer.ico    多尺寸程序图标（16–256 px，9 档）
  icon.png     512×512 图标原图
  icon-64.png / icon-32.png / icon-32.rgba  运行时窗口与托盘图标资源
  screenshots/
    main.png     主界面（待开始）截图
    running.png  计时中界面截图
    reminder.png 全屏提醒弹窗截图
src/
  main.rs      程序入口
  app.rs       windui 应用初始化、布局、托盘与菜单、周期调度、全屏提醒窗口与焦点处理、提示音
  core.rs      计时核心状态机（开始/停止/到点/续轮/弹窗标记）与单元测试
  widgets.rs   自定义状态卡片（圆环进度、倒计时、按钮）与全屏提醒弹窗视图
  theme.rs     配色方案与 windui Theme 覆盖
  config.rs    配置持久化、格式化与单元测试
```

## 开发说明

- **Agent Harness**：本项目在豆包办公模式（Doubao Work）的 Agent Harness 中开发完成。由单一主 Agent 驱动本地工具调用循环，使用文件读写、PowerShell 命令执行、Cargo 构建与单元测试、界面截图验证与图标资源嵌入检查等能力；构建和测试均在本地 Windows 环境执行。
- **使用模型**：代码生成、问题分析与文档编写由 DeepSeek v4.1 flash 1214 完成。

## 实现说明

- 技术栈：Rust + windui 0.40（`default-features = false, features = ["i18n"]`，通过 path 依赖引入 `vendor/windui`）、`serde` / `serde_json`、`chrono`、`windows-sys`；单个二进制无运行时依赖。
- 界面：自定义无边框标题栏（应用图标 + 标题 + `windui` 标签，右侧最小化/关闭按钮），左侧为“提醒周期”“提醒内容”两张卡片，右侧为自绘深墨绿状态卡。状态卡使用圆环进度条、剩余时间数字与刻度点，每秒做一次局部脏矩形重绘（`mark_dirty_rect`），不整窗刷新。
- 全屏弹窗：独立的无边框、置顶子窗口，逻辑尺寸按所在显示器物理尺寸与缩放计算并铺满整块屏幕；中央文案按 `max_w` 自动选择 10 档字号并逐字换行（最长 7 行），超出则自动缩小，支持多行自定义内容；四角有低透明度装饰弧线。
- 低内存：在 `vendor/windui` 中应用了 QDirLite 的单缓冲补丁——去掉默认软件后端与 `pixmap` 等大的第二份 `upload` 缓冲，呈现前就地交换待上传行的 R/B 通道、上传后换回；并关闭默认 features，只保留 `i18n`。
- 状态提示不再使用 windui 的临时 toast（其显示/消失会触发全窗口重帧并留下约 4 MB 私有内存增长），改为复用状态卡说明行显示错误提示，主界面内存保持平稳且无增长。
- 弹窗出现后由 `ensure_overlay_focus`（Windows：`AttachThreadInput` + `BringWindowToTop` + `SetForegroundWindow` + `SetActiveWindow` + `SetFocus`）在最初约 1 秒内争取一次前台激活，保证 `Enter` / `Esc` 快捷键可靠；成功后即停止尝试，不与用户后续切换窗口冲突。
- 倒计时由 windui `on_interval(100ms)` 驱动；周期结束检测到 `is_due` 后打开全屏子窗口并保持单例（`single("reminder")`），关闭弹窗时重置下一轮计时；提示音调用系统 `MessageBeep`。
- 目标平台为 Windows 10 / 11 64 位；PerMonitorV2 DPI 感知，高分屏下按系统缩放自动适配。
- 已验证：16 项单元测试全部通过；Windows 真机（2560×1600，175% DPI）验证了主界面待开始/计时中/停止状态、自定义周期与文案、全屏提醒自动弹出与按钮/Esc 关闭、预览弹窗、关闭隐藏到托盘；并实测了待机、计时中、弹窗打开/关闭各阶段的内存占用。

## 内存占用

Release 版实测（Windows 11，2560×1600，175% DPI，windui 软件后端 + 单缓冲补丁）：

- **主界面待机**：任务管理器“内存”口径（Private Working Set）约 **8.3 MB**，私有提交约 **9.1 MB**，总工作集约 22.3 MB（含系统共享 DLL 页面）。
- **计时中**：专用工作集约 **8.4–8.5 MB**，私有提交约 **9.1 MB**，运行数分钟无增长。
- **全屏提醒弹窗显示时**：专用工作集约 **25 MB**、私有提交约 **26 MB**，峰值总工作集约 40–42 MB；这是因为 windui 软件渲染需要为 2560×1600 的弹窗保留一张约 16 MB 的整窗 `pixmap` 后备缓冲。关闭弹窗后内存释放回约 9 MB。
- 结论：主界面待机与计时中满足 ≤10 MB 的目标；全屏弹窗阶段受 windui 整窗渲染缓冲的客观限制会短暂超过 10 MB。旧版纯 Win32/GDI 实现（约 1.8–7.5 MB）可做到全程低于 10 MB，本版换用 windui 获得现代化界面，代价就是弹窗阶段这一块全屏缓冲。
- 旧版 eframe/egui 实现实测总工作集 167 MB、专用工作集 120 MB，本版已整体替换。

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
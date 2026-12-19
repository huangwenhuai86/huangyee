# huangyee 精简重构 — 交接笔记

## 目标
仅两个功能：① **ALT+空格** 打开启动器 → Everything 搜索；② **按时间**自动浅/深主题。
路线：复制 `D:\Project\wisp` → `D:\Project\huangyee` → 删模块 → 修引用。**原 wisp 勿动。**

## 当前状态（截至本批）
- 构建绿：`cargo build --release` 成功，`target\release\huangyee.exe` 产出。
- 身份隔离完成：`channel.rs` 常量全部 Huangyee 化（`DATA_DIR="huangyee"`、`LAUNCHER_CLASS`、`INSTANCE_MUTEX`、`RUN_VALUE`、`SETTINGS_CLASS`），与 wisp 共存不冲突（含所有 NIGHTLY 分支）。
- 独立运行验证：huangyee.exe 与 wisp.exe 同时驻留互不干扰。
- **内存基线（Private，排除共享 D3D 纹理）**：huangyee 全新数据目录 **46.5 MiB**；wisp 长期运行 **96.3 MiB**。huangyee 因全新 `DATA_DIR`（无索引/历史）已约为 wisp 一半。目标 30–34 MiB 还需再降 ~12 MiB。

## 2 功能核心（必须保留）
- **① 热键**：`config.hotkey`（默认 `"Alt+Space"`）→ `hotkey::parse` → `RegisterHotKey(HOTKEY_ID=1)`（app.rs:738–785）。
- **① 搜索**：`files` 模块 =「通过 Everything（运行时）+ 内置索引回退」。Everything 集成点在 `files/everything.rs`；`config.file_search_everything` 控制；`FileSearch` worker（app.rs:363）。
- **① 渲染**：`WM_HOTKEY|WM_APP_SHOW`（app.rs:3374–3433）→ `fn show()`（1143）→ `Renderer::draw`（2524）+ `SurfaceFrame`（2508）。`surface`/`render`/`editor` 是渲染核心，必须保留。
- **② 时间主题**：`dark_mode_auto/schedule/light_at/dark_at`（config.rs:172–178，默认 `auto=false`）+ `dark_mode::spawn_worker()`（app.rs:260）+ `theme` 模块。

## 裁剪拓扑（耦合证据）
- **核心保留**：hotkey, search, files(+everything), editor, render, surface, theme, dark_mode, config, i18n, util, system, channel, tray, perf, panic_log, memlog, migration, launch（16 引用，启动选中结果=核心）。
- **可裁簇 A（更新系统，互锁）**：`update`(745) + `update_notice`(352) + `native_settings`(2630)。update 被 native_settings/update_notice 引用；update_notice 被 app.rs(163,345,496,3314–3519) 引用。移除需三者同动 + 修 app.rs。
- **可裁簇 B**：`taskbar`(963)，被 app.rs(37,1054,3390–3833) + proxy.rs:611 引用。
- **可裁单体**：`dock`(4984，app.rs 37 引用，最重但深嵌)、`win_key`(519,2)、`minimize`(323,4)、`drag`(326,3)、`history`(59,2)、`indexer`(493,2，搜索回退——纯 Everything 可裁)、`calc`/`screens`/`install`（app.rs 0 引用，被其他模块引用）、`morph`(176,11)。
- **关键判断**：app.rs 是集成中枢，删模块必伴随 app.rs 手术；且模块互引（update↔native_settings↔update_notice；taskbar↔proxy），需递归处理。

## 两条降内存路线（建议先 2 后 1）
- **路线 1「删模块」**：彻底，二进制最小，但 app.rs 手术 + 级联引用修复量大（dock 4984 行最痛）。
- **路线 2「停用运行时」**：保留模块，禁用重 worker/库（indexer/commands/taskbar/update worker、surface Library 全量加载、dock 渲染），手术小、降内存快，但二进制不减。
- **建议**：先路线 2 快速逼近 30–34 MiB，再按需路线 1 收二进制。

## 测试前置（2 功能验证）
- **Alt+Space 冲突**：wisp 与 huangyee 默认热键同为 Alt+Space，先注册者独占。测 huangyee 须先关 wisp（或改一方热键）。
- **Everything 路径**：全新 `DATA_DIR="huangyee"` 无配置；须设 `file_search_everything=true` 并确认 Everything.exe 运行/路径，否则搜索走内置索引回退。
- **时间主题**：设 `dark_mode_auto=true` + `schedule` 才会按时切换。

## 环境约束
- 会话工作目录 `D:\Documents\deepseek-harness\wisp`；项目 `D:\Project\huangyee`。
- 嵌套 `pwsh -File` 失败 → `Set-ExecutionPolicy -Scope Process Bypass -Force; & 路径`。
- rg 不在 PATH → `Get-ChildItem -Recurse -Filter *.rs | Select-String`。
- cargo stderr 触发 NativeCommandError/exit 1 ≠ 失败，看 `error:`/`Finished`。
- AGENTS.md：Get-Content 取文本、绝对路径、最小改动、结束只回 4 行、单次输出 ≤1500 token。
## 路线2 第一波结果（2026-12-16 23:0x，已验证）
- 改动：indexer worker 停用（indexer.rs 新增 Indexer::disabled()，app.rs:322/361 改用）；dock=false（default-config.toml + 用户 config.toml）；dark_mode_auto=true（功能②激活）。构建 47.8s exit 0。
- 内存：Private 46.5→22.0 MiB（−24.5），WS 91.5→58.6（−32.9）。23 线程全 Wait，Responding=True。对照 wisp(7524) WS 148.9。
- 下一波候选（若目标 WS≤34）：commands/taskbar/update_notice worker 停用、surface Library 延迟加载、dock 模块渲染路径确认已随 dock=false 短路。
- 测试提醒：wisp 与 huangyee 抢 Alt+Space，先注册者赢——测 huangyee 前关 wisp 或改一方热键。

## Wave 2 (2026-12-16 23:05) — DONE
- commands worker: `Commands::disabled()` (commands/mod.rs:190) — detached sender, no thread; app.rs:326 switched. Live audio/battery/wifi polling gone; command_state stays default (surface widgets show defaults until a command runs).
- check_for_updates=false + hide_taskbar=false in src/default-config.toml AND %APPDATA%\huangyee\config.toml. User config already had hide_taskbar=false (taskbar worker was already off).
- Build: exit 0, 43.57s, 111 dead-code warnings (grew: more disabled paths).
- Measured (PID 420, 15s settle): **Private 12.6 MiB, WS 27.0 MiB, 10 threads all Wait, Responding=True**.
- Wave 1 -> Wave 2: Private 22.0 -> 12.6 (-9.4), WS 58.6 -> 27.0 (-31.6), threads 23 -> 10.
- BOTH metrics now under the 30-34 MiB target (WS 27.0, Private 12.6). Target achieved.
- Caveat: old PID 10048 grew to WS 129 / Private 80.5 after ~6 min of interaction — growth under use is from surface/library/Everything activity, not startup. Re-measure after real use if needed.
- Remaining candidates (deprioritized, target already met): surface Library lazy-load, update.rs worker, icon cache trims.

## Wave 3 (2026-12-17) — indexer 恢复 + 端到端 UI 验证 — DONE
- 改动：indexer worker 重新启用（app.rs:361 `Indexer::spawn(hwnd, WM_APP_INDEX, …)`；Wave 1 的 `Indexer::disabled()` 弃用）——内置索引是应用/文件搜索的回退路径，UI 验证需要它。`Commands::disabled()`（app.rs:326）**有意保留**（Wave 2 决策）。
- 差异文件清单（5 个）：app.rs / channel.rs / commands\mod.rs / main.rs / util.rs。
- 构建：exit 0，45.8s，96 warnings（dead code 增多属预期）。
- 内存：Wave 3 测量 Private 21.9 / WS 58.6 MiB；经 UI 测试 + indexer 建索引后（PID 7192，10:35）WS 81 / Private 41 MiB、24 线程、Responding=True——使用中增长来自 indexer/Everything 活动，与 Wave 2 caveat 一致，必要时真实使用后复测。
- 配置核实（%APPDATA%\huangyee\config.toml）：`hotkey="Alt+Space"`、`dark_mode_auto=true`（fixed 07:00–19:00）、`file_search=true`、`file_search_everything=true`。
- **UI 测试（SendMessageW 驱动真实窗口，通过）**：
  - 窗口 class `Huangyee.Launcher` hwnd=131598，用 EnumWindows+GetClassNameW 定位（FindWindowW 不可靠，见下）。
  - WM_HOTKEY(0x312, wParam=1) 切换显隐：显示后窗口从 680x60（空搜索条）展开至 680x487 @(684,288)；再次热键隐藏。✓
  - WM_CHAR(0x102) 逐字符输 "chrome"：搜索框出现文字（顶部区域 28 格亮度差异），结果面板渲染、窗口展开，截图 87KB 富内容。✓ 截图：`D:\Documents\deepseek-harness\wisp\tmp\huangyee-search-test.png`。
  - 注意：当前模型无图像输入，验证靠亮度网格差分 + 像素饱和度分析；**建议用户肉眼确认结果列表含 "Google Chrome"**。
- FindWindowW 假阴性教训：
  - `FindWindowW("Huangyee.Launcher")`=0、按标题 "Huangyee" 也=0，但 EnumWindows 稳定枚举到 131598（GW_HWNDNEXT 链完整）。
  - 非可见性单一因素：161 个隐藏顶层窗口中 FindWindowW 按 class 能找到 61 个（指标粗糙：共享 class 可能解析到别的窗口）；Progman（隐藏）也找不到；Shell_TrayWnd（可见）能找到。机制未查明，低优先级勿再深挖。
  - **对策**：EnumWindows + pid 过滤 + `GetClassNameW`（AllocHGlobal 缓冲 + PtrToStringUni；StringBuilder marshalling 同样产生过假阴性）。
  - pwsh 内 CreateWindowExW 自建测试窗口返回 0（GetLastError 需 kernel32 而非 user32；未深究，已绕过）。
- 剩余：用户实测 Alt+Space（wisp 与 huangyee 默认热键相同，先注册者独占——先关 wisp 或改一方热键）；必要时真实使用后复测内存。
- 复测（10:58，PID 7192，uptime 34min，含 UI 测试 + 首跑建索引）：**WS 154 / Private 97 MiB、14 threads、Responding=True**。增长来自首跑 indexer 建索引 + UI 测试触发的 surface 渲染；线程 24→14 表明 worker 已陆续完成。启动期低占用结论（Wave 2: PM 12.6 / WS 27.0）仍成立；使用中占用与 wisp 同量级（96.3/148.9），索引建完后应趋稳，若持续上涨再查。
- 环境态（10:58）：wisp 未运行（Alt+Space 无冲突，可直接实测）；Everything 运行中（PID 3844 WS 11MB / PID 7296 WS 182MB）；launcher hwnd=131598 隐藏待命（rect 680x487 保留）。
- read_image 仍不可用（qwen4-35b-a3b 无 image input）——截图视觉确认留用户。
- **功能②（时间主题）间接验证（11:02，通过）**：截图 avgLum=231（89.5% 亮像素）→ 浅色渲染；注册表 `Personalize\AppsUseLightTheme=1 / SystemUsesLightTheme=1` → Windows 当前浅色；与 07:00–19:00 浅色区间一致。机制：`theme="system"`（应用跟随 Windows 主题）+ dark_mode worker 按时切 Windows 主题。**Caveat**：无法区分本次浅色是 worker 所设还是手动/系统默认；确证需观察切换时刻——今晚 19:00 后查注册表应变 0（深色），或明早 07:00 后变 1。
- history.toml 有 `[apps."Doubao.ChatApp"] count=1`（last=1797475578）→ 用户曾真实通过 huangyee 启动器启动豆瓣——功能①的「选中即启动」路径已被真实使用验证，不止 SendMessage 模拟。
- update.toml 残留 `failure="invalid updater response"`（Wave 2 设 check_for_updates=false 之前的旧记录，version/last_notified 均空，无害）。

## Wave 4 (2026-12-17 11:35) — git 仓库建立 + 内存复测 — DONE
- **git 仓库**：`D:\Project\huangyee` 此前无版本控制（从 wisp 复制时未带 .git）。`git init -b main`，根提交 `f938036` "Initial import: huangyee slim fork of wisp (waves 1-3)"，137 文件（target/ 与 *.log 排除；build/build2/check.log 为会话产物，wisp 亦不跟踪日志）。**无 remote**——是否推 GitHub（新建 huangyee 仓库）留用户决定。
- **内存复测**：
  - 旧实例 pid 7192（10:25 启动，运行约 1h，含 indexer 建索引与 UI 测试）：Private 95.7 / WS 153.3 MiB、27 线程、Responding=True——与 10:58 测量（97/154）一致，**25 分钟无增长，使用中占用已趋稳**（符合 Wave 3"索引建完后应趋稳"预判）。
  - 全新重启 pid 12956（11:32，indexer 已启用）：Private 22.3 / WS 59.0 MiB、18 线程、Responding=True——与 Wave 3 启动期测量（21.9/58.6）一致；高于 Wave 2（12.6/27.0）因 indexer worker 启用属预期。
  - 单实例互斥（INSTANCE_MUTEX）：重复启动会立即退出；重启须先 Stop-Process 旧进程。
- **剩余（均用户侧/待决定）**：① 实测 Alt+Space 并肉眼确认搜索结果含 Chrome（wisp 未运行，无热键冲突；huangyee.exe 现由本批启动、隐藏待命）；② 今晚 19:00 后查注册表 `Personalize\AppsUseLightTheme` 应为 0（深色）以确证时间主题 worker；③ 是否建 GitHub remote 并推送。

## Wave 5（2026-12-18）— 原生 Settings 窗口与更新检查器移除 — DONE
- 删文件（7）：update.rs、update_notice.rs、native_settings.rs（+pages.rs/controls.rs）、settings_system.rs、settings_config.rs；main.rs 删对应 5 个 mod；channel.rs 删 NATIVE_SETTINGS_MESSAGE/SETTINGS_CLASS（消息号 9/10 废弃勿复用）；search.rs 删 Action::Update；launch.rs 删 settings()/update_settings()/post_settings()；tray.rs 删 CMD_SETTINGS/UPDATE_BALLOON/notify_update/Settings 菜单项；config.rs 与 default-config.toml 删 check_for_updates。
- app.rs（25 处）：删 update_state()、opens_settings、first_run、updates 字段及全部调用点；WM_HOTKEY 直达 toggle；PBT_APMRESUMEAUTOMATIC 块与 NATIVE_SETTINGS/UPDATE_BALLOON/update_notice::MESSAGE/WM_TIMER/通知点击各臂全删；TASKBAR_CREATED 臂内 updates.notify 删；Huangyee Settings 命令改为打开 config.toml（失败回落 Notepad）；tray Settings 菜单项删，Edit config file 保留。
- migration.rs：wisp.exe→huangyee.exe 两处；迁移后 post 改 WM_APP_SHOW(0)。
- 验证：cargo build --release Finished 37s（103 warnings，dead-code 增多属预期；i18n/settings 死 key 无害未动）；cargo test 374 过 / 3 败，3 个失败均为既有（基线 HEAD b3a1108 同样败 commands::finds_power_commands_time_and_settings、dark_mode::new_keys_default_through_the_fallbacks、config::missing_keys_keep_a_config_from_before_the_dock，另基线还败 settings_config::defaults_match_launcher——该文件本批已删）。
- 残留（无害）：%APPDATA%\huangyee\update.toml；用户 config.toml 中的 check_for_updates 键（解析容忍未知键）。
- Batch 2 候选：taskbar（app.rs ~40 处 + tray_host/proxy.rs:611 + dock.set_tray/WM_DOCK_SHOW_TASKBAR）、dock（4984 行）、screens/status_options/minimize/drag/morph/win_key/deferred；history 与 search 耦合。

## Wave 6（2026-12-19）— 内存驱动重构 + v0.13.0 发布 — DONE
- 渲染迁移：render.rs/dock/render.rs 各新增 Backbuffer（GDI 内存 DC+位图绑定 DC RT，EndDraw 后 BitBlt 上窗），ID2D1HwndRenderTarget→ID2D1DCRenderTarget；动机=省掉每渲染器携带的 D3D11 device + DXGI swap chain。dock.rs（draw_on/paint 签名）与 theme.rs（paint_background_with/Rim）随之改。
- indexer 重写：删注册表 PROPERTYKEY 解析（TARGET/INSTALL_PATH、resolve_path、app_aliases、console_target、is_launchable），改 scan_shortcuts 扫开始菜单 .lnk（实测 indexed 217 apps）；launch.rs 对盘符路径 id 直接按文件解析，AUMID 仍走 shell:AppsFolder；files/everything.rs 行为中性清理。
- search.rs：MIN_MIXED_FILE_QUERY_CJK=2 + is_cjk_char（U+4E00-U+9FFF、U+3400-U+4DBF），2 个汉字即触发文件搜索（拉丁仍 3），带测试。
- 调查仪表化保留：main.rs env_on()；HUE_NO_DOCK/HUE_NO_ROWS（app.rs）、HUE_NO_ICONS（commands/tray/files.rs）、HUE_NO_INDEX（indexer.rs）；memlog batch-13（NA 13→32，+Chatterfly IME/TSF、uiautomationcore、voice_input_bundle64）。
- 验证：build --release Finished；cargo test 374 过/3 败（wave 5 同 3 个既有失败，新 CJK 测试过）；冒烟 pid 19332：WM_HOTKEY 显隐双向 OK、"果汁"两汉字输入后截图 LUM mean=39 sd=14 distinct=10（非白屏，Backbuffer 路径正常）、Responding 全程 True。空闲 Private 22.8/WS 45.6 MiB（wave 4 基线 22.3/59.0：WS 显著下降、Private 持平噪声内）；显示+查询后 WS 61.3/Private 33.1。截图 tmp\smoke-v013.png。
- 发布：v0.13.0（minor——indexer 发现方式与 CJK 阈值属行为变化）；CHANGELOG Unreleased→0.13.0；.gitignore +/*.txt（3 个会话产物 txt 不入库）；tag v0.13.0；GitHub 手动流程（仓库无 .github workflow）：remote huangwenhuai86/huangyee，推 main+tag，API 建 Release+exe 资产 huangyee-v0.13.0-x86_64.exe。
- Batch 2 候选不变（见 wave 5 末尾）。

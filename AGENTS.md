# Repository Guidelines

## Project Overview（项目概述）

WSLDesktop 是 Windows 上管理 WSL 发行版、WSLC 容器/资源、任务、配置与终端的桌面应用，本仓库是其 **Native Shell（NSH）TSX + Rust 原生模块** 实现（应用 id `com.wsldesktop.app`，版本 `0.2.0`）。

- 架构分工：TSX 负责页面、状态镜像与交互；Rust 仅承担 Windows 原生能力（注册表、Win32、ConPTY、VHDX、遥测采样、WSL/WSLC CLI、任务引擎、持久化与配置解析）。
- `nsh.json` **不声明 `capabilities`**；URL 白名单、访客配置校验、符号链接/大小检查、脱敏与提权审批全部在 Rust 内部强制执行。
- 项目说明见 `README.md`；权威依据是本文件、`nsh.json`、`theme.json`、`locales/` 与 `.agents/skills/`。

## Architecture & Data Flow（架构与数据流）

**单向数据流**：Rust `AppState`（`ext/wsldesktop-native/src/runtime/state.rs`）是领域状态唯一事实源；TSX `src/store/appStore.ts` 只维护镜像。

1. `App.tsx` → `mount(<AppRoot />)`。`src/app/AppShell.tsx` 创建隐藏标题栏的 `<Window id="main">`（1280×800，最小 960×620，44px 标题栏，`closeOnPress={false}`），初始化顺序：重置镜像与导航 → `subscribeBackend()` → `backend.init()` → 并行拉取 `getSettings / refreshWsl / refreshWslc / tasks / commandLog / hostStatus` → `applyMirrorBatch(...)` → `ready.set(true)`。
2. **TSX → Rust**：`import type { ... } from "wsldesktop-native"`；单例 `backend = new Backend()`。DTO 在 `ext/wsldesktop-native/src/api/`（按域拆分，`api/mod.rs` 重导出；`#[derive(JsObject)]` + `#[serde(rename_all = "camelCase")]`）。
   - 查询/持久化：`pub async fn` + `blocking(...)` 在线程池执行阻塞 I/O。
   - 动作：`wsl_action(req)` / `wslc_action(req)` 同步校验并建任务、返回 `task_id`，后台线程执行；页面只提示已提交，进度/结果经 `tasks` 镜像展示。
3. **Rust → TSX**：工作线程不能直接调 JS，只能 `try_send(UiEvent)` 到 `async_channel`，由引擎线程泵经线程本地 `LISTENERS` 派发（`runtime/events.rs`）。订阅 `on_settings_change / on_wsl_change / on_wslc_change / on_tasks_change / on_command_log_change` 返回 `Stop` 清理函数；`subscribe_logs / subscribe_events / open_terminal_session` 走 `UiEvent::Stream`。
4. **单飞与零唤醒**：`refresh_wsl / refresh_wslc` 经 `SingleFlight` 合并并发探测（`runtime/state.rs`）；`get_wsl / get_wslc` 只读缓存；遥测采样纯 Win32（`platform/telemetry.rs`），**不得唤醒 WSL/WSLC**。
5. **任务引擎**（`runtime/tasks.rs`）：`create_task` 原子获取 `ResourceLock`（WSL 全局/发行版、WSLC 会话/资源、提权、配置目标），冲突返回 `ERR_RESOURCE_LOCKED`；取消用 `CancellationToken`；历史最多 50 条，单任务日志最多 2000 行；进度 100ms 合并；非可中断任务（导入/导出/更新/启用 Windows 特性/提权）以 `ERR_NON_INTERRUPTIBLE` 阻断退出与关窗。
6. **配置编辑**：`.wslconfig` / `/etc/wsl.conf` / WSLC `settings.yaml` 无损补丁（`config/ini.rs`、`config/yaml.rs`、`config/mod.rs`），上限 256 KiB；写前轮转备份（最多 5 份，`config/backup.rs`）；指纹冲突与审批；原子写（临时文件 + `sync_all` + rename）；拒绝符号链接并要求访客身份校验。

## Key Directories（关键目录）

| 路径 | 职责 |
|---|---|
| `App.tsx` | 唯一 TSX 入口（仅 `mount`） |
| `src/app/` | 外壳：`AppShell`、`TitleBar`、`Sidebar`、`StatusBar`、`CommandPalette`、`navigation.ts`（路由/历史栈/面板信号/未保存守卫） |
| `src/pages/` | 页面与对话框：`Overview`、`Distros`、`DistroDetail`、`Wslc`、`Tasks`、`Settings`、`ConfigEditor`、`TerminalDock`、`InstallDialog`、`RunContainerDialog`、`ResourceDialogs`、`WslActionDialogs` |
| `src/ui/` | 复用组合件：`AppIcon`、`AppLogo`、`Layout`、`Form`、`Detail`、`StatusBadge`、`ConfirmDialog`、`Toolbar`、`Toast.ts` |
| `src/lib/` | 无 UI 工具：`constants.ts`、`errors.ts`、`format.ts`、`theme.ts`、`terminal.ts`、`validation.ts`、`imageSearch.ts` |
| `src/store/` | `appStore.ts`：状态镜像、`Backend` 单例、订阅、串行设置写入 |
| `src/components/` | `GlobalDialogs.tsx`：退出/关闭确认与不可中断/未保存守卫 |
| `ext/wsldesktop-native/` | Rust 原生模块（nshm crate，edition 2024，独立 `[workspace]`） |
| `locales/` | 9 个命名空间 yml：`common/shell/overview/wsl/wslc/tasks/config/settings/errors` |
| `.agents/skills/` | 项目技能：`nsh`、`nsh-design-guides`、`nsh-ui`（UI 改动前必读） |
| `assets/` | `icon.svg`（窗口/托盘/Logo 共用） |
| `.codegraph/` | 代码索引（可用 `codegraph explore` 查询） |

**Rust 模块速查**（`ext/wsldesktop-native/src/`）：`lib.rs` 仅声明模块与 `#[native_module("wsldesktop-native")]` 注册；`exports/` 为 NSH 边界（`backend.rs` 的 `#[class] Backend`、`format.rs`、`terminal_session.rs`）；`api/` 按域存放 DTO（`common/config/host/settings/tasks/telemetry/terminal/wsl/wslc`）；`runtime/` 为运行时（`state/events/tasks/settings/command/host/autostart/diagnostics/codec`）；`config/` 为无损配置（`ini.rs`、`yaml.rs`、`backup.rs`、`mod.rs`）；`platform/` 为 Windows 能力（`mod.rs` 数据目录/隐藏进程 + Job Object/超时/取消/UAC、`telemetry.rs`、`virtual_disk.rs`、`fonts.rs`）；`wsl/` 为 `discovery/registry/catalog/migrations/actions/transfer/keepalive`；`wslc/` 为 `mod.rs`（发现/搜索/凭据）+ `resources.rs` + `actions.rs` + `stream.rs`；`terminal.rs` 为外部终端与 ConPTY。

## Development Commands（开发命令）

> 仓库**无 `package.json`、无 Bun/Node 构建步骤、无 npm 脚本、无脚本目录**；一切经 `nsh` CLI 与 `cargo`，CI/发布在 `.github/workflows/`。

```bash
nsh run                                   # 本机后端运行（TSX 热更新，Rust 改动重建重启）
nsh check                                 # 类型检查（tsc + cargo check --all-targets）
nsh build                                 # bundler 校验主题 / locales / 文本等（不替代类型检查）
cargo check --manifest-path ext/wsldesktop-native/Cargo.toml --all-targets
cargo test --manifest-path ext/wsldesktop-native/Cargo.toml
nsh test                                  # TSX headless E2E（真实 Rust 后端）
nsh test src/pages/live-smoke.test.tsx    # 真实宿主冒烟
nsh test --target windows --headless src/pages/screenshots.test.tsx   # 生成 screenshots/
cargo test --release --manifest-path ext/wsldesktop-native/Cargo.toml --test perf -- --ignored --nocapture
cargo test --release --manifest-path ext/wsldesktop-native/Cargo.toml --test memory -- --ignored --nocapture --test-threads=1
```

- `nsh` / `nsh-*` 依赖版本需一致（`nsh-core = 0.11.1`）；新增 crate 用 `cargo new --lib ext/<name>`。
- `.nsh/` 与 `target/` 为生成产物（已 `.gitignore`），**禁止手改 `.nsh/`**（含 `.nsh/tsconfig.json`、`.nsh/types/*.d.ts`）。
- 无 `WSLDESKTOP_LIVE_SMOKE` 之类的实机门控环境变量；`live-smoke.test.tsx` 随 `nsh test` 直接运行，依赖本机已安装 WSL/WSLC 3.0.5.0。

## Code Conventions & Common Patterns（代码约定与模式）

### 命名与目录
- TSX：组件文件与组件 PascalCase（`AppShell.tsx`、`WslActionDialogs.tsx`）；函数/变量 camelCase；props 接口 `XxxProps`；工具函数按领域小写（`pickTerminalFont`、`isValidDistroName`）。
- Rust：模块 snake_case；DTO 字段 snake_case + `#[serde(rename_all = "camelCase")]`；任务 kind 用 snake_case（`wsl_start`、`wslc_registry_login`），TSX 映射 `tasks.kind_<snake>`。
- 错误码：`ERR_*` 大写下划线常量。

### 错误处理
- Rust 统一 `Result<T, String>`，格式 `"ERR_CODE: detail"`；取消判定 `err.starts_with("ERR_CANCELLED")`。
- TSX `src/lib/errors.ts`：`parseErrorCode` / `formatError` 将已知码映射到 `t("errors.<CODE>")`，未知码回退原串；UI 统一 `toastError(t("common.error"), err)`。
- **新增错误码必须三处同步**：Rust 产出点、`src/lib/errors.ts` 的 `KNOWN_CODES`、`locales/errors.yml`（`en` + `zh-CN`）。注意 `ERR_IO`/`ERR_INTERNAL` 当前不在 `KNOWN_CODES`。
- 表单错误用 `FormField error=` 内联展示；`src/lib/validation.ts` 只是与 Rust 镜像的即时反馈，Rust 侧仍二次校验。

### 状态与异步
- 应用级导航/面板状态在 `src/app/navigation.ts`；终端会话表是 `TerminalDock.tsx` 模块级信号（`tabs`、`activeTabId`），跨页面只能调用 `openTerminalTab` / `terminalTabCount` / `closeAllTerminalTabs`。
- 设置写入必须经 `patchSettings`（Promise 链串行队列，避免并发覆盖）或 `persistSettings`，真相由 `saveSettings` 校验返回。
- 页面异步模式：`effect` 内用 `disposed` 标志防卸载后写状态；周期刷新（WSL/WSLC 10s、遥测 2s、容器资源 10s）仅在 `windowFocused() && lifecycle() === "active"` 时启用，cleanup 清理定时器与 interval。

### 主题 / 样式 / 图标 / i18n
- 颜色、圆角、间距、字体、动效时长只来自 `theme.json` 的语义 token（`cssVars.theme/light/dark`）；**禁止硬编码 hex/RGBA/HSLA/palette 类**，用语义类（`bg-background`、`text-muted-foreground`、`bg-surface-sunken`、`border-border-subtle`、`bg-warning/15`）或 `nsh-ui` variant。
- 运行时字体覆盖必须整体 `setTheme({ cssVars: { theme: {...BASE_THEME_CSS_VARS.theme, "font-sans": ...}, light, dark } })`（`setTheme` 替换整份主题）；空字体用 `setTheme(null)`。
- 图标唯一入口 `src/ui/AppIcon.tsx`：`<AppIcon name="..." size={14..20} class="text-..." />`；底层为 `kubai-icons-nsh/line`；禁止直接用图标组件、字符或 emoji；新图标在 `AppIcon.tsx` 补导入与映射。
- 组件只能组合 `src/ui/` 或 `nsh-ui`，不得用 `nsh/base` 原生控件重新实现。
- 文案：`import { t } from "nsh/i18n"`，键在 `locales/*.yml`（扁平点分 `<域>.<snake_case>`，每键同时有 `en` 与 `zh-CN`，`_version: 2`，参数用 `%{name}`）。**禁止硬编码界面文本**（品牌名 `WSLDesktop`、`WSL`/`WSLC`、快捷键符号除外）。
- 动态键回退惯用法：`const text = t(key as ...); return text === key ? fallback : text;`（见 `ConfigEditor.tsx`、`StatusBadge.tsx`）。
- UI 规范以 `.agents/skills/` 为准：`nsh-design-guides`（布局/颜色/动效/文案）与 `nsh-ui`（组件用法），改动前必读。

### 已知 UI 陷阱（已固化模式，新代码必须沿用）
- **AlertDialogAction 卸载竞态**：`onOpenChange` 首行 `if (!open && reason === "select") return;`，避免按钮 `onPress` 因立即卸载被丢弃（`src/ui/ConfirmDialog.tsx`、`src/components/GlobalDialogs.tsx`、`src/pages/WslActionDialogs.tsx`）。
- **ConfigEditor 重载竞态**：模块内 `loadSeq` 自增，异步返回后 `if (seq !== loadSeq) return`，仅最新请求写 `backups/loadError/loading`。
- **长对话框必须可滚动**：套 `DialogBody` 或 `Scroll class="flex-auto min-h-0"`，确保 footer 不被挤出窗口。
- **右侧 Sheet 顶部偏移** `TITLE_BAR_HEIGHT`（44px），避免与系统 caption 按钮重叠（`src/ui/Detail.tsx`）。
- **标题栏几何**：隐藏系统标题栏，自绘 44px `TitleBar`，右侧预留约 138px 给系统按钮；窗口 `closeOnPress={false}` 由 `onClosePress` 接管。
- **终端标签**：`terminalTabCount() === 0` 时状态栏终端按钮先 `openTerminalTab({ kind: "defaultWsl" })`；活动任务指示（`TitleBar` 徽标、`StatusBar` 内联进度、`Sidebar` 系统项徽标）统一读 `activeTasks()`。
- **尺寸常量三份同步**：TSX `src/lib/constants.ts`、Rust（`api/settings.rs` 默认值 + `runtime/settings.rs` clamp）与 `theme.json` CSS 变量必须一致（侧栏 64/180/248/420、终端 180/280/520、标题栏 44）。

### Rust 侧约定
- Windows 专属模块保持 `#[cfg(windows)]` 与 `#[cfg(not(windows))]` 双分支可编译（非 Windows 返回 `ERR_UNSUPPORTED_PLATFORM`），改代码时同步检查两分支。
- 外部进程一律经 `platform::run_hidden_command_raw`（`CREATE_NO_WINDOW` + kill-on-close Job Object + 超时/取消）；流式路径（`wslc/stream.rs`、`terminal.rs`）单独以 `CREATE_NO_WINDOW` 派生。
- 新增持久化字段要考虑 schema 版本与 `#[serde(default)]`；设置损坏隔离、原子写（`runtime/settings.rs`）。
- 数据目录解析顺序：`WSLDESKTOP_DATA_DIR` → 可执行旁 `portable.flag`（`<exeDir>/data`）→ `nsh_core::data_dir()`（`~/.wsldesktop`）→ 临时目录兜底（`platform/mod.rs`）。

## Important Files（重要文件）

- `nsh.json` — 应用身份/窗口（1280×800，最小 960×620，隐藏标题栏 44）/本地化/依赖（`wsldesktop-native`、`nsh-ui`、`kubai-icons-nsh`）/更新源（`huanghanye0/wsldesktop`）；**无 `capabilities`**。
- `nsh.lock`、`skills-lock.json` — 依赖与技能锁。
- `theme.json` — 全部语义 token 唯一来源（light/dark）。
- `tsconfig.json` — 仅 `extends "./.nsh/tsconfig.json"` + `include ["**/*.ts", "**/*.tsx"]`；自有设置写这里，勿改 `.nsh/`。
- `ext/wsldesktop-native/Cargo.toml` + `Cargo.lock` — Rust crate 依赖（`nsh-core 0.11.1`，`windows 0.62` 指定 features）。
- `App.tsx`、`src/app/AppShell.tsx`、`src/store/appStore.ts`、`ext/wsldesktop-native/src/lib.rs` — 四大链路核心。
- `src/pages/ConfigEditor.tsx`、`src/pages/Wslc.tsx`、`src/pages/Settings.tsx` — 最复杂页面组件。
- `src/lib/constants.ts`、`src/lib/errors.ts`、`src/lib/theme.ts` — 尺寸、错误码与主题基础。
- `assets/icon.svg` — 应用图标。
- `README.md` / `README.en.md` — 中英文项目说明（功能、下载、开发命令、架构速览）。

## Runtime/Tooling Preferences（运行时与工具链）

- **唯一工具链**：`nsh` CLI + `cargo`；无 `package.json`、无 Bun/Node 脚本、无 `rust-toolchain.toml`。
- Rust edition 2024（需 Rust ≥ 1.85）；主目标 Windows（大量 `#[cfg(windows)]`），非 Windows 仅保证可编译并返回明确错误。
- 修改 UI 前按 `.agents/skills/` 读取对应技能：`nsh`（工具链/混合构建/测试）、`nsh-design-guides`（设计规范）、`nsh-ui`（组件用法）。
- 新依赖需同步 `nsh.json` / `Cargo.toml` 与 lock 文件，`nsh-*` 版本须与 `nsh` CLI 一致。

## Testing & QA（测试与质量门禁）

**分层**：Rust 确定性单测 → TSX headless E2E（真实 Rust 后端，**无 UI mock**）→ 性能/内存基准 → 真实宿主冒烟/截图（需 Windows + 已安装 WSL/WSLC 3.0.5.0）。

| 文件 | 用途 | 命令 |
|---|---|---|
| `App.test.tsx` | 应用级导航/主题/语言/字体/侧栏/命令面板/对话框与抽屉布局 | `nsh test` |
| `src/pages/pages.test.tsx` | Distros/Install/镜像搜索/WSLC/Tasks/Settings/终端 dock/配置重载 | `nsh test` |
| `src/pages/command-log-detail.test.tsx` | Tasks → Command Log 详情加载捕获输出 | `nsh test` |
| `src/pages/live-smoke.test.tsx` | 真实宿主只读冒烟（WSL/WSLC 3.0.5.0、ConPTY 回显） | `nsh test src/pages/live-smoke.test.tsx` |
| `src/pages/screenshots.test.tsx` | 生成 `screenshots/`（1280×800 light/dark、960×620 light；非 headless 自动跳过） | `nsh test --target windows --headless src/pages/screenshots.test.tsx` |
| `src/pages/performance.test.tsx` | `app.workCounts()` 节点预算（主题切换 `mountItems ≤120`、命令面板 `≤800`） | `nsh test` |
| `ext/wsldesktop-native/tests/unit.rs` | Rust 单测 + 真实宿主集成（配置解析、任务锁、脱敏、设置往返、VHDX、ConPTY、lxss 注册表） | `cargo test` |
| `ext/wsldesktop-native/tests/perf.rs` | `#[ignore]` 基准 + 并行发现 ≤45ms、通知合并 ≤10 断言 | `cargo test --release ... --test perf -- --ignored --nocapture` |
| `ext/wsldesktop-native/tests/memory.rs` | `#[ignore]` 常驻堆基准（`CountingAlloc`） | `cargo test --release ... --test memory -- --ignored --nocapture --test-threads=1` |

**测试约定**：
- TSX 测试用 `nsh/test`：`open("./App.tsx", { width: 1280, height: 800, platform: "windows", locale: "en", colorScheme: "light" })`，`waitReady(app)` 等加载骨架消失；选择器优先 `label:` / `text:` / `id:` / `role:`，布局断言经 `app.layoutTree()` 的 frame，忙碌/选中经 `app.accessibility()`。
- 测试会真实修改设置/状态，**结束时必须恢复默认**（语言回 English、主题回 Light、侧栏宽度回 248、字体恢复默认），保证串行可复现。
- 修复缺陷遵循红绿闭环：先写必现失败的复现测试，再根因修复。禁止用 sleep/轮询/放宽断言掩盖失败。
- 新增测试只在被要求或覆盖边界场景时添加；测试断言真实可观察行为（布局、状态、输出），不测 wiring/源码文本/恒定默认值。
- 截图命名：`screenshots/NN-<page>-<light|dark>-<width>.png`，强制英文/浅色确定性，结束时恢复 Light。

**交付门禁**：`nsh check`（零报错）、`nsh build`、`cargo test`、`nsh test`。禁止无真实运行证据宣称完成。

## CI 与发布（CI & Release）

- `.github/workflows/ci.yml`：`windows-latest`（自带 WSL/WSLC 3.0.5.0）安装 Debian 发行版后执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、版本一致性校验、`nsh check`、锁文件未变更校验（`nsh.lock` / `Cargo.lock`）、`nsh build`、`cargo test --locked`、`nsh test -j 1`（各测试文件共享持久化设置，必须串行）、`nsh package --target windows` 试打包与产物/签名 `latest.json` 校验（未配置 `NSH_UPDATE_SECRET` 时跳过签名校验）。
- `.github/workflows/release.yml`：`CI` 在 `main` 上成功后，若 `nsh.json` 版本对应的标签 `v<version>` 与 Release 尚不存在则自动打包并发布（自动创建带注释标签）；也支持推送 `v*` 标签立即触发（不等 CI）或 `workflow_dispatch` 指定已有标签重发。校验标签、`nsh.json` 与 `Cargo.toml` 版本一致；`windows-latest` 自带 Inno Setup 6.7.1（`ISCC.exe` 在 `PATH`），执行 `nsh package --target windows` 一次产出更新包（`WSLDesktop-<version>-windows-x86_64.zip`）、免安装包（`WSLDesktop.zip`）与安装包（`WSLDesktop-setup.exe`），再由 `nsh update-manifest --key` 写出签名的 `latest.json` 与 `latest.json.sig`；Release 仅发布安装包、免安装包、更新包、`latest.json` 与 `latest.json.sig`（不上传 source map 与校验和文件）；含 `-` 的预发布版本标记为 prerelease。产物仅支持 x64（NSH 无 32 位 Windows 运行时）。
- 更新签名密钥：`nsh keygen keys/update` 生成 `keys/update.secret` 与 `keys/update.pub`（`keys/` 已 `.gitignore`，**禁止提交 secret**）；`keys/update.pub` 内容写入 `nsh.json` 的 `updater.publicKey`；`keys/update.secret` 内容配置到 GitHub 仓库 Secret `NSH_UPDATE_SECRET`（`gh secret set NSH_UPDATE_SECRET --repo huanghanye0/wsldesktop < keys/update.secret`）。GitHub Secret 只写不可读回，`keys/update.secret` 是唯一可复制的本地备份，必须离线妥善保存。`updater.publicKey` 会固化进已发布应用：发布后轮换密钥会导致旧版应用拒绝新签名的 `latest.json`，用户必须手动下载安装一次新版才能恢复自动更新；尚未发布过使用该公钥的版本时轮换安全。
- 更新说明只包含 `上一标签..当前提交` 的提交条目（无历史维护模板），同一份 `notes.md` 同时写入 GitHub Release 正文与 `latest.json` 的 `notes`；重复发布同一标签会覆盖资产与说明。
- 版本以 `nsh.json` 的 `version` 为应用版本来源（`appInfo().version` 用于 Settings 显示与诊断导出 `system.json` 的 `appVersion`）；`ext/wsldesktop-native/Cargo.toml` 的 crate 版本必须同步（单测 `app_version_matches_nsh_manifest`、CI 与发布流程均校验）。发版时同步改两处后运行 `nsh check`（自动更新 `nsh.lock` 与 `Cargo.lock`）并推送 `main`，`CI` 通过后自动发布 `v<version>`；也可手动推送带注释标签 `v<version>` 立即触发。

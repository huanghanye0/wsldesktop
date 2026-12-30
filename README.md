# WSLDesktop

Windows 上的 WSL 与 WSLC 桌面管理器，基于 Native Shell（NSH）的 TSX + Rust 原生实现。

简体中文 | [English](README.en.md)

[下载最新版本](https://github.com/huanghanye0/wsldesktop/releases/latest) · [问题反馈](https://github.com/huanghanye0/wsldesktop/issues)

## 功能

| 模块 | 能力 |
|---|---|
| 发行版 | 状态与磁盘占用、启动/停止/重启/终止、设为默认、安装（在线目录 / 本地导入）、注销、迁移、VHDX 整理与导出 |
| WSLC | 会话、容器、镜像、卷、网络与注册表凭据；拉取镜像、运行容器、资源清理 |
| 终端 | 内嵌 ConPTY 多标签终端（默认发行版 / 指定发行版 / WSLC 会话与容器），最大化与拖拽调高，外部终端模板 |
| 配置 | `.wslconfig`、`/etc/wsl.conf`、WSLC `settings.yaml` 无损编辑：备份轮转、冲突检测、提权审批、原子写入 |
| 任务 | 资源锁冲突校验、取消、最近 50 条历史、单任务 2000 行日志、命令日志脱敏与详情 |
| 系统 | 纯 Win32 遥测采样（不唤醒 WSL/WSLC）、诊断导出、主题/语言/字体、签名自动更新 |

- 界面：`nsh-ui` 组件 + `theme.json` 语义 Token，浅色 / 深色 / 跟随系统，English / 简体中文。
- 安全：`nsh.json` 不声明 `capabilities`；路径、符号链接、大小、脱敏与提权审批全部在 Rust 内强制执行。

## 下载

仅支持 Windows x64，从 [Releases](https://github.com/huanghanye0/wsldesktop/releases/latest) 获取：

| 文件 | 用途 |
|---|---|
| `WSLDesktop-setup.exe` | 安装包 |
| `WSLDesktop.zip` | 免安装包 |
| `WSLDesktop-<version>-windows-x86_64.zip` | 自动更新包（配合 `latest.json`） |

运行环境：Windows 10/11 x64；WSL 2（管理发行版需已安装 WSL）；WSLC 3.0.5.0 可选（容器功能）。

## 开发

工具链：`nsh` CLI 0.11.1、Rust ≥ 1.85（edition 2024）；无 `package.json` 与 Bun/Node 构建步骤。

```bash
nsh run                    # 本机运行（TSX 热更新，Rust 改动自动重建）
nsh check                  # 类型检查（tsc + cargo check）
nsh build                  # 资源 / 文案 / 主题打包校验
nsh test -j 1              # TSX headless E2E（真实 Rust 后端，串行）
cargo test --manifest-path ext/wsldesktop-native/Cargo.toml
nsh package --target windows
```

## 架构

单向数据流：Rust `AppState` 是唯一事实源，TSX 只维护镜像。

```text
TSX: App.tsx → src/app/AppShell → src/pages/* → src/store/appStore.ts（Backend 单例）
                                               ↑ on_* 订阅 / UiEvent 流
Rust: ext/wsldesktop-native（nshm）
      api/ DTO · runtime/（state/events/tasks/settings） · config/ 无损配置
      platform/ Win32 · wsl/ 发行版 · wslc/ 容器 · terminal.rs ConPTY
```

| 路径 | 职责 |
|---|---|
| `src/app/` | 外壳、导航、命令面板、标题栏、侧栏、状态栏 |
| `src/pages/` | 页面与对话框（Overview / Distros / Wslc / Tasks / Settings / ConfigEditor / TerminalDock…） |
| `src/ui/`、`src/lib/` | 复用组件与无 UI 工具 |
| `ext/wsldesktop-native/` | Rust 原生模块（nshm crate） |
| `locales/`、`theme.json` | 9 个命名空间文案（en / zh-CN）、语义主题 Token |
| `.github/workflows/` | CI、CodeQL、自动发布 |

## 发布

推送 `main` 且 `CI` 通过后，`Release` 工作流自动读取 `nsh.json` 版本：若对应标签与 Release 尚不存在，则打包三套产物、生成签名的 `latest.json` / `latest.json.sig`，并创建带注释标签与 GitHub Release。也可手动推送 `v*` 标签立即发布，详见 `AGENTS.md`。

## 许可

[MIT](LICENSE)

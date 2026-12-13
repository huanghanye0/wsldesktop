# WSLDesktop

[English](README.md) | 简体中文

**WSLDesktop** 是一款基于 Rust 与 `gpui-kit` 构建的 Windows 10/11 原生桌面客户端，用于统一管理 **WSL 发行版（WSL Distro）** 与微软 **WSLC**（`wslc >= 3.0.1`）容器工作负载。

## 项目介绍

- **WSL 发行版管理**：支持发行版发现、启动、停止、强制终止、在线安装、本地归档/VHDX 导入、导出、克隆、跨盘迁移、VHDX 磁盘压缩，以及打开内置或外部终端。
- **微软 WSLC 管理**：支持 WSLC 会话、容器（创建运行、详情检查、实时资源统计、日志查看、交互式终端）、镜像（搜索、拉取、推送、保存、加载、删除）、存储卷（含 VHD 卷）、网络与镜像仓库凭据管理。
- **零唤醒与休眠友好**：冷启动、概览/列表/设置浏览、诊断导出和托盘驻留均不会唤醒已停止的 WSL 发行版或休眠中的 WSLC 会话；实时事件流与日志流在隐藏或空闲时自动释放。
- **无损配置编辑**：安全编辑 `.wslconfig`、`/etc/wsl.conf` 和 `settings.yaml`，保留原有注释与编码，支持并发冲突检测与轮转备份恢复。
- **原生桌面体验**：默认以非提权（`asInvoker`）模式运行，提供系统托盘驻留、任务中心与脱敏诊断日志、浅色/深色主题以及简体中文 / 英文界面切换。

## 安装方式

可通过 [GitHub Releases](https://github.com/huanghanye0/wsldesktop/releases) 选择以下三种方式之一安装或使用：

### 1. WinGet 安装

```powershell
winget install --id HuangHanye.WSLDesktop --exact
```

默认执行当前用户安装（`/CURRENTUSER`）；如需为所有用户安装，可附加 `--scope machine`（`/ALLUSERS`）。

也可以直接下载 Release 中附带的 WinGet 清单包（`WSLDesktop-<version>-winget-manifests.zip`）进行本地清单安装：

```powershell
Expand-Archive .\WSLDesktop-<version>-winget-manifests.zip -DestinationPath .\winget-manifests
winget install --manifest .\winget-manifests
```

### 2. 安装包执行（`WSLDesktop-<version>-x64-setup.exe`）

前往 [Releases](https://github.com/huanghanye0/wsldesktop/releases) 页面下载并运行 Inno Setup 安装程序：

- 默认免 UAC 安装到当前用户目录 `%LOCALAPPDATA%\Programs\WSLDesktop`。
- 传入 `/ALLUSERS` 可安装到 `Program Files`（所有用户，需 UAC 确认）。
- 传入 `/LANG=chinesesimplified` 或 `/LANG=english` 可指定安装向导语言。

### 3. 免安装便携版（`WSLDesktop-<version>-x64-portable.zip`）

下载 `WSLDesktop-<version>-x64-portable.zip`，解压到任意可写目录后直接运行 `wsldesktop.exe`：

- 压缩包仅包含 `wsldesktop.exe`、`LICENSE` 和 `portable.flag`。
- 配置、任务历史与日志均保存在可执行文件同级的 `./data` 目录中，不会写入 `%LOCALAPPDATA%\WSLDesktop`。

## License

本项目基于 MIT 许可证开源，详见 [LICENSE](LICENSE)。

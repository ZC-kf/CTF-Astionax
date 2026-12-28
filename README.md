# CTF-Astionax中枢

<div align="center">
  <img src="docs/assets/banner.png" alt="CTF-Astionax中枢 · Astrionax 星冽（AX）" width="100%">
</div>

<div align="center">

**本地 CTF 比赛档案 · 协作 · 解题工作台**  
作者：**凛枫 (Linfeng)** · **Astrionax 星冽（AX）**

[![License](https://img.shields.io/badge/license-GPL--3.0--or--later-9A72F5?style=for-the-badge)](LICENSE)
[![Release](https://img.shields.io/github/v/release/ZC-kf/CTF-Astionax?style=for-the-badge&label=release&color=9A72F5)](https://github.com/ZC-kf/CTF-Astionax/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-2B2B33?style=for-the-badge)](#运行要求)
[![Tauri](https://img.shields.io/badge/Tauri-2.x-24C8DB?style=for-the-badge&logo=tauri&logoColor=white)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-2024-000000?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![React](https://img.shields.io/badge/React-19-61DAFB?style=for-the-badge&logo=react&logoColor=0B0B0D)](https://react.dev)

[**下载最新版**](https://github.com/ZC-kf/CTF-Astionax/releases/latest) · [安装说明](#下载与安装) · [从源码构建](#从源码构建) · [功能概览](#功能概览) · [免责声明](#使用范围与免责声明) · [许可与署名](#开源许可与署名)

</div>

---

CTF-Astionax中枢 是一款面向 Windows 的本地 CTF 比赛档案与协作工作台：使用 **Rust + Tauri 2 + React** 构建，用于赛事与题目档案整理、平台题目状态同步、人工复核、材料导出与录制状态管理等本地工作流。程序默认把一切数据保存在本机，不预填演示数据，不内置账号或密钥。

当前版本：**v2026.12.28.2**（首个公开开源版本）

- 项目维护：凛枫 (Linfeng) · Astrionax 星冽（AX）
- GitHub：[ZC-kf](https://github.com/ZC-kf)
- 项目仓库：<https://github.com/ZC-kf/CTF-Astionax>
- 开源许可证：**GPL-3.0-or-later**，见 [LICENSE](LICENSE)
- 版权与署名要求：见 [NOTICE.md](NOTICE.md)
- 第三方组件致谢与清单：见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)

## 界面预览

| 启动免责声明（每次启动必读，不可跳过） | 关于页面与核心组件致谢 |
|:---:|:---:|
| ![启动免责声明](docs/screenshots/disclaimer.png) | ![关于页面](docs/screenshots/about.png) |

![主界面](docs/screenshots/main.png)

> 界面截图来自干净构建产物；程序不预置任何比赛数据。首次启动必须阅读并勾选确认免责声明后才能进入。

## 使用范围与免责声明

本软件**仅用于 CTF 竞赛解题学习与网络安全技术学习交流**。严禁将本软件用于任何未经授权的攻击、扫描、入侵、破坏或其他违法用途。使用者应自行确认并遵守所在地区法律法规及竞赛规则，并对使用本软件的全部行为及后果负责；作者不对因使用、误用或滥用本软件造成的任何直接或间接损失承担责任。

本程序按“现状”提供，不提供任何明示或默示担保。程序**每次启动**都会显示不可跳过的免责声明确认页，必须勾选“我已阅读并同意”并点击“确认并进入”后方可进入主界面。

## 功能概览

- **赛事与题目档案**：本地工作区、赛事计时、题目登记、材料归档、人工复核与回执。
- **平台同步与交接**：平台题目状态同步、答题进度留档、困难题交接与提交网关（需用户自行配置平台连接，凭据只保存在本机）。
- **内置 Agent 与模型中心**：支持配置第三方模型 API，提供本地工具调用与审批；密钥使用 Windows DPAPI 加密保存。
- **屏幕墙与录像**：OBS 录制状态同步、录制控制与录像索引（OBS 为可选外部组件，本仓库不打包）。
- **导出与备份**：整库备份核验、单题/全场私人副本、CSV/XLSX 等导出。
- **自动更新**：关于页从本项目 GitHub Releases 检查版本，下载安装包并校验 SHA-256 后启动安装程序。
- **开源合规**：关于页内置作者信息、GPL 许可声明、核心组件引用、369 项第三方依赖清单与免责声明。

> 程序的具体能力以当前版本界面与随附文档为准；详细命令行与后台使用说明见 [DESKTOP.md](DESKTOP.md) 与 [docs/CLI-REFERENCE.md](docs/CLI-REFERENCE.md)。本仓库不包含任何比赛数据、账号、API Key 或私人档案。

## 下载与安装

前往 [**GitHub Releases**](https://github.com/ZC-kf/CTF-Astionax/releases/latest) 下载最新发布包：

| 文件 | 说明 |
|:---|:---|
| `CTF-Astionax中枢-Setup-<版本>.exe` | **推荐**。Windows 安装包，内置桌面程序与许可证文档，当前用户安装，无需管理员权限 |
| `CTF-Astionax-v<版本>-source.zip` | 完整源码快照（不含 `.git`、`target`、`node_modules` 等构建目录） |
| `<文件>.sha256` / `SHA256SUMS` | 校验文件，安装包自动更新会下载并校验对应 `.sha256` |

**普通安装**：双击 `Setup.exe`，确认注意事项、选择安装位置（默认 `%LOCALAPPDATA%\Programs\CTF-Astionax中枢`），点击“立即安装”。安装器会创建桌面与开始菜单快捷方式，升级只覆盖程序与文档，不删除工作区、设置、录像、日志等用户数据。

**静默安装**：

```powershell
CTF-Astionax中枢-Setup-2026.12.28.2.exe --target D:\Apps\CTF-Astionax中枢 --silent --no-launch
```

更多参数与安装布局见 [installer/README.md](installer/README.md)。

**校验下载文件**：

```powershell
Get-FileHash .\CTF-Astionax中枢-Setup-2026.12.28.2.exe -Algorithm SHA256
Get-Content .\CTF-Astionax中枢-Setup-2026.12.28.2.exe.sha256
```

## 核心协作组件致谢与引用

本项目的蜂群协同解题与困难题交接能力，建立在这两个独立组件的工作之上，谨向作者与贡献者致谢：

- **[1] 蜂群（VeriaLabs ctf-agent）** — MIT License，Veria Labs, Inc.。多模型并行自主 CTF 解题蜂群；本项目通过本机适配层调用，快照 `@3366d56`。来源：<https://github.com/VeriaLabs/ctf-agent>
- **[2] CTF-BTFly 1.3.1** — AGPL-3.0，drulong。困难题单题解题工作台与守护进程；本项目通过本机交接目录与进程接口对接。来源：<https://github.com/drulong/CTF-BTFly>

以上两个组件为独立外部组件，**不随本仓库源码或发行包分发**，其版权与许可归各自作者所有；完整说明见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) 与程序「关于」页面。

## 自动更新

程序「关于」页面内置更新接口：打开页面时自动通过 GitHub Releases 检查新版本；发现更新后可下载并按发布方提供的 SHA-256 校验文件校验，Windows 安装包支持一键启动安装程序并退出当前进程。更新包只从本项目 GitHub Releases 下载，不上传任何本地数据；没有发布版本或网络不可用时只做友好提示，不影响本地功能。发布约定与接口说明见 [docs/UPDATER.md](docs/UPDATER.md)。

## 运行要求

- Windows 10/11 x64
- Microsoft Edge WebView2 Runtime
- 源码构建需要：Rust 1.89+、Node.js 20+（含 npm）
- 构建安装包需要：.NET 10 SDK（WinForms 单文件发布）
- 可选：OBS Studio 31+（仅使用录制功能时需要，由用户自行安装）

## 从源码构建

```powershell
# 1. 安装前端依赖并构建界面
npm --prefix ui ci
npm --prefix ui run build

# 2. 构建 Rust 工作区（三个程序：ccb-desktop / ccb-archive-host / ccb-archive-cli）
cargo build --release --workspace --locked

# 3. 或一键构建便携版（本地已有 Cargo 缓存与依赖时）
pwsh -File tools/portable-build.ps1

# 4. 构建干净的 Windows 安装包（输出 dist/CTF-Astionax中枢-Setup-<版本>.exe 与 .sha256）
python tools/build_installer.py
```

构建产物位于 `target/release/` 或 `target/portable/release/`；桌面入口为 `ccb-desktop.exe`，需与 `ccb-archive-host.exe`、`ccb-archive-cli.exe` 放在同一目录。`tools/pack-dev.ps1` 可生成自校验开发包；`tools/notices.ps1` 可重新生成第三方组件清单。

> 说明：`tools/portable-build.ps1` 当前为离线可复现构建使用 `--offline --locked`；首次在全新机器构建请先按上面的 `cargo build --release --workspace --locked` 拉取并编译依赖，或使用已缓存的 Cargo 环境。安装器构建脚本会校验 `ui/src/legal.ts` 与 `installer/Program.cs` 的版本号一致。

## 仓库结构

```text
apps/desktop/           Tauri 2 桌面壳、归档后台与更新接口（Rust）
crates/                 平台适配与归档核心 crate
ui/                     React 前端界面与关于页/免责声明
installer/              Windows 安装器源码（WinForms 单文件，GPL-3.0-or-later）
tools/                  构建、界面回归、安装包构建、第三方清单脚本
docs/                   更新协议、CLI 参考、界面截图与横幅资源
.github/                Issue 模板与 Pull Request 模板
DESKTOP.md              桌面端使用说明
LICENSE / NOTICE.md     许可证与作者署名要求
THIRD-PARTY-*           第三方组件致谢与 369 项依赖清单
```

## 数据与隐私

- 程序不内置任何真实平台账号、API Key、赛事档案或题目附件。
- 模型 API Key、平台会话等凭据使用 Windows DPAPI 加密后保存在当前用户目录，不随源码或发行包分发。
- 工作区数据由用户选择本地目录保存；发布问题或截图前请自行清理个人路径、赛事数据与凭据。
- 安装器只解压内置载荷，不联网、不请求管理员权限；安装包只包含开源桌面程序与文档，不包含蜂群、BTFLy、FFmpeg、OBS 或任何账号/密钥/比赛数据。

## 参与贡献与安全反馈

欢迎通过 [Issues](https://github.com/ZC-kf/CTF-Astionax/issues) 反馈问题或提出建议；提交代码前请阅读 [CONTRIBUTING.md](CONTRIBUTING.md)。安全问题请按 [SECURITY.md](SECURITY.md) 私下报告，不要在公开 Issue 中粘贴凭据或敏感数据。

## 开源许可与署名

本项目依据 **GNU General Public License v3.0 or later（GPL-3.0-or-later）** 开源，与作者的其他开源项目保持一致。

- 你可以自由使用、研究、修改和再分发本程序，但必须遵守 GPL-3.0-or-later 的条款。
- **任何使用、修改、分发本程序或其衍生作品的行为，都必须在程序界面、文档或发行物的显眼位置标注原作者信息：凛枫 (Linfeng) · Astrionax 星冽（AX），并保留 GPL-3.0-or-later 许可声明。**
- 不得移除、遮挡或隐去程序「关于」页面、启动确认页及 `NOTICE.md` 中的署名与许可信息；修改版本须标注修改内容与日期。
- 第三方开源项目版权归各自作者所有，详见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) 与程序「关于」页面。

Copyright (C) 2026 凛枫 (Linfeng) · Astrionax 星冽（AX）

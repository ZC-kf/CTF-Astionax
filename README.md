# CTF-Astionax中枢

作者：**凛枫 (Linfeng)** · Astrionax 星冽（AX）

CTF-Astionax中枢 是一款面向 Windows 的本地 CTF 比赛档案与协作工作台：使用 Rust + Tauri 2 + React 构建，用于赛事与题目档案整理、平台题目状态同步、人工复核、材料导出与录制状态管理等本地工作流。程序默认把一切数据保存在本机，不预填演示数据，不内置账号或密钥。

当前构建：**v2026.12.28.2**

- 项目维护：凛枫 (Linfeng) · Astrionax 星冽（AX）
- GitHub：[ZC-kf](https://github.com/ZC-kf)
- 项目仓库：https://github.com/ZC-kf/CTF-Astionax
- 开源许可证：**GPL-3.0-or-later**（GNU General Public License v3 或更高版本），见 [LICENSE](LICENSE)
- 版权与署名要求：见 [NOTICE.md](NOTICE.md)
- 第三方组件致谢与清单：见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)

## 使用范围与免责声明

本软件**仅用于 CTF 竞赛解题学习与网络安全技术学习交流**。严禁将本软件用于任何未经授权的攻击、扫描、入侵、破坏或其他违法用途。使用者应自行确认并遵守所在地区法律法规及竞赛规则，并对使用本软件的全部行为及后果负责；作者不对因使用、误用或滥用本软件造成的任何直接或间接损失承担责任。

本程序按“现状”提供，不提供任何明示或默示担保。程序**每次启动**都会显示不可跳过的免责声明确认页，必须勾选确认后才能进入主界面。

## 功能概览

- **赛事与题目档案**：本地工作区、赛事计时、题目登记、材料归档、人工复核与回执。
- **平台同步与交接**：平台题目状态同步、答题进度留档、困难题交接与提交网关（需用户自行配置平台连接，凭据只保存在本机）。
- **内置 Agent 与模型中心**：支持配置第三方模型 API，提供本地工具调用与审批；密钥使用 Windows DPAPI 加密保存。
- **屏幕墙与录像**：OBS 录制状态同步、录制控制与录像索引（OBS 为可选外部组件，本仓库不打包）。
- **导出与备份**：整库备份核验、单题/全场私人副本、CSV/XLSX 等导出。

> 程序的具体能力以当前版本界面与随附文档为准；详细命令行与后台使用说明见 [DESKTOP.md](DESKTOP.md) 与 [docs/CLI-REFERENCE.md](docs/CLI-REFERENCE.md)。本仓库不包含任何比赛数据、账号、API Key 或私人档案。

## 核心协作组件致谢与引用

本项目的蜂群协同解题与困难题交接能力，建立在这两个独立组件的工作之上，谨向作者与贡献者致谢：

- **[1] 蜂群（VeriaLabs ctf-agent）** — MIT License，Veria Labs, Inc.。多模型并行自主 CTF 解题蜂群；本项目通过本机适配层调用，快照 `@3366d56`。来源：https://github.com/VeriaLabs/ctf-agent
- **[2] CTF-BTFly 1.3.1** — AGPL-3.0，drulong。困难题单题解题工作台与守护进程；本项目通过本机交接目录与进程接口对接。来源：https://github.com/drulong/CTF-BTFly

以上两个组件为独立外部组件，**不随本仓库源码或发行包分发**，其版权与许可归各自作者所有；完整说明见 `THIRD-PARTY-NOTICES.md` 与程序「关于」页面。

## 检查更新与发布

程序「关于」页面内置更新接口：打开页面时自动通过 GitHub Releases 检查新版本；发现更新后可下载并按发布方提供的 SHA-256 校验文件校验，Windows 安装包支持一键启动安装程序并退出当前进程。更新包只从本项目 GitHub Releases 下载，不上传任何本地数据；没有发布版本或网络不可用时只做友好提示，不影响本地功能。发布约定与接口说明见 [docs/UPDATER.md](docs/UPDATER.md)。

## 运行要求

- Windows 10/11 x64
- Microsoft Edge WebView2 Runtime
- 源码构建需要：Rust 1.89+、Node.js 20+（含 npm）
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
```

构建产物位于 `target/release/` 或 `target/portable/release/`；桌面入口为 `ccb-desktop.exe`，需与 `ccb-archive-host.exe`、`ccb-archive-cli.exe` 放在同一目录。`tools/pack-dev.ps1` 可生成自校验开发包；`tools/notices.ps1` 可重新生成第三方组件清单。

> 说明：`tools/portable-build.ps1` 当前为离线可复现构建使用 `--offline --locked`；首次在全新机器构建请先按上面的 `cargo build --release --workspace --locked` 拉取并编译依赖，或使用已缓存的 Cargo 环境。

## 数据与隐私

- 程序不内置任何真实平台账号、API Key、赛事档案或题目附件。
- 模型 API Key、平台会话等凭据使用 Windows DPAPI 加密后保存在当前用户目录，不随源码或发行包分发。
- 工作区数据由用户选择本地目录保存；发布问题或截图前请自行清理个人路径、赛事数据与凭据。

## 开源许可与署名

本项目依据 **GNU General Public License v3.0 or later（GPL-3.0-or-later）** 开源，与作者的其他开源项目保持一致。

- 你可以自由使用、研究、修改和再分发本程序，但必须遵守 GPL-3.0-or-later 的条款。
- **任何使用、修改、分发本程序或其衍生作品的行为，都必须在程序界面、文档或发行物的显眼位置标注原作者信息：凛枫 (Linfeng) · Astrionax 星冽（AX），并保留 GPL-3.0-or-later 许可声明。**
- 不得移除、遮挡或隐去程序「关于」页面、启动确认页及 `NOTICE.md` 中的署名与许可信息；修改版本须标注修改内容与日期。
- 第三方开源项目版权归各自作者所有，详见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) 与程序「关于」页面。

Copyright (C) 2026 凛枫 (Linfeng) · Astrionax 星冽（AX）

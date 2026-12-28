# Third-party notices · 第三方组件说明

CTF-Astionax中枢 依据 GPL-3.0-or-later 发布。本文件列出程序直接使用的主要开源项目；锁定文件对应的完整第三方组件清单共 **369 项**（Cargo 291 项，npm 78 项，含构建期依赖），逐项名称、版本与许可证标识见程序「关于」页面的完整清单以及 `ui/src/third-party.json`。

完整的许可证文本、来源摘要与锁定依赖清单由 `tools/notices.ps1` 依据 `Cargo.lock`、`ui/package-lock.json` 与 `tools/licenses/` 生成，并随程序以 `THIRD-PARTY.txt` 形式发布。第三方组件的版权归各自作者所有，此处致谢不构成任何背书。

## 核心协作组件致谢与引用（独立分发，不随本仓库源码）

除下述依赖组件外，本项目的蜂群协同与困难题交接能力依赖以下两个独立项目，在此优先致谢并给出引用：

- **[1] 蜂群（VeriaLabs ctf-agent）** — MIT License，Copyright Veria Labs, Inc.，快照 `@3366d56`。多模型并行自主 CTF 解题蜂群；本项目通过本机适配层调用，原程序及其扩展不随本仓库分发。来源：https://github.com/VeriaLabs/ctf-agent
- **[2] CTF-BTFly 1.3.1** — AGPL-3.0，drulong。困难题单题解题工作台与守护进程；本项目通过本机交接目录与进程接口对接，不包含其源码或二进制，按 AGPL-3.0 单独授权。来源：https://github.com/drulong/CTF-BTFly

引用格式：

- `[1] Veria Labs. ctf-agent（蜂群）[CP/OL]. MIT License. https://github.com/VeriaLabs/ctf-agent`
- `[2] drulong. CTF-BTFly 1.3.1 [CP/OL]. AGPL-3.0. https://github.com/drulong/CTF-BTFly`

以上项目不计入下方 `369 项` 锁文件依赖清单；其版权与许可归各自作者所有。

## 主要开源项目

### 桌面框架与界面

- **Tauri 2.11.6** — Apache-2.0 OR MIT，tauri-apps。桌面应用框架与 WebView2 宿主。
- **React 19.3.1 / React DOM 19.3.1** — MIT，Meta Platforms。界面渲染。
- **@tauri-apps/api 2.13.0** — Apache-2.0 OR MIT，tauri-apps。前端与桌面壳通信。
- **lucide-react 0.577.0** — ISC，Lucide Contributors。界面图标。
- **wry 0.55.1 / tao 0.35.3** — Apache-2.0 OR MIT，tauri-apps。Tauri 的 WebView 与窗口抽象层。

### 核心、数据与系统

- **Rust / Cargo 1.89+** — MIT OR Apache-2.0，Rust Project Developers。后台、命令行与构建工具链。
- **SQLite** — 公有领域，SQLite Consortium；通过 **rusqlite 0.32.1**（MIT）内置使用。本地归档索引与数据库。
- **serde 1.0.230 / serde_json 1.0.157** — MIT OR Apache-2.0，Serde Developers。数据序列化。
- **tokio 1.54.2** — MIT，Tokio Contributors。异步网络与定时任务。
- **sha2 0.10.9** — MIT OR Apache-2.0，RustCrypto Developers。SHA-256 摘要。
- **windows-sys 0.61.2** — MIT OR Apache-2.0，Microsoft。Windows 系统 API 绑定。
- **rust_xlsxwriter 0.106.0** — MIT OR Apache-2.0，John McNamara。Excel 表格导出。
- **base64 0.22.1** — MIT OR Apache-2.0，Alice Ryhl。Base64 编解码。
- **chrono 0.4.46** — MIT OR Apache-2.0，Chrono Contributors。时间与日期处理。
- **png 0.18.1** — MIT OR Apache-2.0，PNG-RS Contributors。PNG 图像处理。
- **getrandom 0.4.4** — MIT OR Apache-2.0，Rust Random Contributors。安全随机数。
- **tauri-plugin-dialog 2.7.3 / tauri-plugin-single-instance 2.4.5** — Apache-2.0 OR MIT，tauri-apps。文件对话框与单实例控制。

### 前端构建与开发工具（不随运行时打包）

- **Node.js** — MIT，Node.js Contributors。前端构建运行时。
- **npm** — Artistic-2.0，npm, Inc.。依赖管理。
- **Vite 7.3.8** — MIT，Vite Contributors。前端开发服务器与打包。
- **TypeScript 5.9.3** — Apache-2.0，Microsoft。类型检查。
- **@vitejs/plugin-react** — MIT，Vite Contributors。React 的 Vite 插件。
- **@types/react / @types/react-dom** — MIT，DefinitelyTyped Contributors。React 类型声明。

## Windows 安装包组件（Setup.exe 内置）

- **Microsoft .NET 10 Runtime / Windows Forms** — Microsoft .NET Library License（MIT 风格条款），Copyright (c) .NET Foundation and Contributors / Microsoft Corporation。安装包为单文件自包含发布，内置 .NET 运行时以运行安装器；许可全文见 `THIRD-PARTY-DOTNET-LICENSE.txt`，运行时第三方声明见 `THIRD-PARTY-DOTNET-ThirdPartyNotices.txt`。

## 可选外部组件（不随本软件分发）

- **OBS Studio 31+** — GPL-2.0，OBS Project。可选的本机录制底座；如启用 OBS 录制，需由用户在本机安装并遵守 GPL-2.0 条款。
- **FFmpeg** — 具体许可证取决于本机构建（常见为 GPL-3.0-or-later 或 LGPL-2.1-or-later），FFmpeg Project。可选的旧版录制/媒体处理工具，本项目不打包其二进制。
- **Microsoft Edge WebView2 Runtime** — Microsoft 专有系统组件，用于在 Windows 上承载界面；不作为本项目源码分发。

## 项目素材

`ui/src/assets/ax-brand.png`、`apps/desktop/icons/` 中的 AX 星空标志与程序图标由项目作者提供，Copyright (C) 2026 凛枫 (Linfeng)，按 GPL-3.0-or-later 随本程序发布；再分发时须保留作者署名。

## 许可证文本

- `LICENSE`：GNU General Public License v3（GPL-3.0-or-later 的完整正文）。
- `THIRD-PARTY.txt`：由 `tools/notices.ps1` 生成的完整第三方组件清单与许可证文本汇编。
- `tools/licenses/`：构建脚本使用的许可证补充文本与来源校验记录。

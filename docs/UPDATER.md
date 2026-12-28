# 更新接口与发布约定

项目仓库：https://github.com/ZC-kf/CTF-Astionax

「关于」页面内置自动更新：打开关于页时自动查询 GitHub Releases 最新正式版本；发现新版本后可一键下载、校验并启动安装。本文档定义发布约定与前后端接口，供后续版本持续使用。

## 发布约定

1. 版本号以界面 `ui/src/legal.ts` 的 `APP_VERSION` 为准，格式如 `2026.12.28.2`。
2. GitHub Release 使用带前缀 `v` 的 tag，例如 `v2026.12.28.2`；`tag_name` 去掉首个 `v` 后与 `APP_VERSION` 按点分数字比较。
3. Release 资产命名建议（按优先级自动挑选推荐资产）：
   - Windows 安装包：`CTF-Astionax-Setup-<版本>.exe`（优先；使用 ASCII 文件名，避免 GitHub 自动替换非 ASCII 字符导致发布资产名与校验文件名不一致）
   - 或 Windows 便携包：`CTF-Astionax中枢-<版本>-windows-x64.zip`
4. 必须同时上传校验文件（否则关于页会禁止自动安装）：
   - 推荐 `<资产文件名>.sha256`，内容为 64 位十六进制 SHA-256；
   - 或 `SHA256SUMS` / `SHA256SUMS.txt` / `checksums.txt` / `checksums.sha256`，每行 `<sha256>  <文件名>`；
   - 也兼容 `SHA256 (文件名) = <sha256>` 形式。
5. 发布正文（Release notes）会显示在关于页的「查看更新说明」折叠区。

## 发布步骤

```powershell
# 1) 更新版本号（ui/src/legal.ts 的 APP_VERSION 及 README 当前构建）
# 2) 构建界面与 Rust 程序
npm --prefix ui ci
npm --prefix ui run build
cargo build --release --workspace --locked
# 或使用本地缓存一键构建便携版
pwsh -File tools/portable-build.ps1

# 3) 生成校验文件（以安装包为例）
Get-FileHash .\CTF-Astionax-Setup-<版本>.exe -Algorithm SHA256 |
  ForEach-Object { "$($_.Hash.ToLower())  CTF-Astionax-Setup-<版本>.exe" } |
  Set-Content -Encoding ascii CTF-Astionax-Setup-<版本>.exe.sha256

# 4) 创建 GitHub Release 并上传资产
gh release create v<版本> --repo ZC-kf/CTF-Astionax --title "CTF-Astionax中枢 v<版本>" --notes-file <说明文件> <安装包> <安装包.sha256>
```

发布前请确认源码与发行物已按 GPL-3.0-or-later 附带 `LICENSE`、`NOTICE.md`、`THIRD-PARTY-NOTICES.md`、`THIRD-PARTY.txt`，且不含真实凭据、个人路径与比赛数据。

## 后台命令（Tauri invoke）

前端封装位于 `ui/src/updater.ts`，Rust 实现位于 `apps/desktop/src/updater.rs`。

| 命令 | 参数（JS → Rust） | 返回 |
|---|---|---|
| `update_check` | `current`（当前 `APP_VERSION`） | `state`: `update_available` / `latest` / `no_release`；含 `latest`、`tag`、`name`、`notes`、`html_url`、`published_at`、`assets`、`recommended`（含 `checksum_url`） |
| `update_download` | `url`、`name`、`version`、`checksumUrl`（可选） | 本地路径 `path`、字节数、`sha256`、`verified`（是否通过发布方校验文件） |
| `update_install` | `path` | `.exe` 启动安装程序并退出当前进程；`.zip` 打开所在文件夹供手动解压覆盖 |
| `update_open_release` | `url`（仅本项目 Releases） | 在系统浏览器打开更新说明/发布页 |

## 安全约束

- 仅查询 `https://api.github.com/repos/ZC-kf/CTF-Astionax/releases/latest`；仅下载 `https://github.com/ZC-kf/CTF-Astionax/releases/download/...` 下的资产，拒绝其他地址。
- 下载缓存固定位于 `%LOCALAPPDATA%\CCB-ZC\updates\<版本>\`；安装仅允许运行该目录内且 SHA-256 校验通过的文件。
- 未提供或未通过 SHA-256 校验时，关于页禁止自动安装。
- 自动更新只做读取与下载，不上传本地工作区、凭据或赛事数据；使用现有 WinHTTP 封装，不新增第三方 Rust crate。
- 网络失败、GitHub 限流（403/429）或仓库尚无 Release 时只显示友好提示，不影响本地功能。

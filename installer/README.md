# CTF-Astionax中枢 安装程序

轻量 Windows 安装器源代码：WinForms（.NET 10）+ 内嵌 `payload.zip`，安装到当前用户目录，不请求管理员权限。

## 构建

先在仓库根目录构建桌面程序（`target/portable/release` 下的三个 exe），再执行：

```powershell
python tools/build_installer.py
```

脚本会：

1. 校验 `ui/src/legal.ts` 的 `APP_VERSION` 与 `installer/Program.cs` 的 `Version` 一致；
2. 将三个 exe、README、`LICENSE`、`NOTICE.md`、`THIRD-PARTY-NOTICES.md`、`THIRD-PARTY.txt`、`THIRD-PARTY-DOTNET-LICENSE.txt`、`THIRD-PARTY-DOTNET-ThirdPartyNotices.txt`、`DESKTOP.md` 与 `docs/` 关键文档放入载荷；
3. 生成 `installer/payload.zip` 并嵌入安装器；
4. 输出 `dist/CTF-Astionax中枢-Setup-<版本>.exe` 与同名 `.sha256`。

构建需要 .NET 10 SDK（从 `PATH` 查找 `dotnet`，可用环境变量 `DOTNET_EXE` 指定完整路径）。

## 安装布局

默认安装到 `%LOCALAPPDATA%\Programs\CTF-Astionax中枢`：

```text
02-Control/app/ccb-desktop.exe
02-Control/app/ccb-archive-host.exe
02-Control/app/ccb-archive-cli.exe
02-Control/app/README.md / LICENSE / NOTICE.md / THIRD-PARTY-*.md/.txt / docs/
README.md / LICENSE / NOTICE.md / THIRD-PARTY-*.md/.txt / docs/
```

程序按 `安装根目录/02-Control/app` 结构定位数据目录；升级只覆盖程序与文档文件，不删除工作区、设置、录像、日志等用户数据。

## 静默参数

```powershell
CTF-Astionax中枢-Setup-<版本>.exe --target D:\some\dir --silent --no-shortcuts --no-launch
```

- `--target <目录>`：安装位置（默认 `%LOCALAPPDATA%\Programs\CTF-Astionax中枢`）
- `--silent`：不显示界面；失败时写 `%TEMP%\CTF-Astionax-setup-error.log` 并返回非零退出码
- `--no-shortcuts`：不创建桌面/开始菜单快捷方式
- `--launch`：静默安装完成后启动程序
- `--version`：仅显示版本（WinExe 无控制台输出）

## 安全与许可

- 安装器只解压内置载荷，不联网、不下载额外组件、不请求管理员权限。
- 内置载荷仅包含开源桌面程序与文档，不包含蜂群、BTFLy、FFmpeg、OBS 或任何账号/密钥/比赛数据。
- 安装器与主程序同为 GPL-3.0-or-later；再分发须保留作者署名与 `LICENSE`/`NOTICE.md`。

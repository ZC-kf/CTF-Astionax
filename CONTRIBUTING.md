# 参与贡献

感谢愿意改进 CTF-Astionax中枢。提交代码前请先阅读本说明。

## 基本原则

- 仅用于 CTF 竞赛解题学习与合法安全技术学习；不接受绕过授权、反检测、规避风控或未经授权攻击相关功能。
- 不要提交真实密钥、Token、Cookie、个人路径、比赛档案、题目附件、录像或本机配置。
- 不要在发行包或仓库中打包蜂群、BTFLy、FFmpeg、OBS 等外部组件；如需对接，仅保留适配层并遵守上游许可。
- 保持 `LICENSE`、`NOTICE.md`、关于页与启动免责声明中的作者署名和许可信息完整。

## 开发流程

1. 从 `main` 创建分支；
2. 修改后运行相关测试：
   - 前端：`npm --prefix ui run build`，按需运行 `tools/check_*.cjs`（需 `playwright-core`）；
   - Rust：`cargo test -p ccb-desktop --offline --locked`、`cargo fmt --all --check`；
   - 安装器：`python tools/build_installer.py`；
3. 确认 `git diff` 不包含个人路径、密钥或构建产物（`target/`、`dist/`、`build/`、`node_modules/`、`installer/payload.zip` 等已忽略）；
4. 提交 Pull Request，说明改动、验证方式与是否涉及界面/协议/安装器。

## 许可

贡献代码即表示同意按 **GPL-3.0-or-later** 授权，并保留原作者署名：凛枫 (Linfeng) · Astrionax 星冽（AX）。

# 安全策略

## 支持的版本

仅对最新 GitHub Release 版本提供安全修复。

## 报告安全问题

请通过 GitHub 私密 Security Advisory 提交：

<https://github.com/ZC-kf/CTF-Astionax/security/advisories/new>

请勿在公开 Issue 中发布以下内容：

- 真实 API Key、平台 Token、Cookie、会话文件或 DPAPI 密文；
- 个人路径、账号信息、比赛档案或未公开题目；
- 可直接利用的细节（在修复发布前）。

报告中请尽量包含：影响版本、复现步骤、影响范围，以及脱敏后的日志或截图。

## 范围说明

- 本项目只用于 **CTF 竞赛解题学习与合法安全技术学习**，不接受用于未授权攻击的需求或利用讨论。
- 「蜂群（VeriaLabs ctf-agent）」与「CTF-BTFly」是独立外部组件，不随本仓库分发；其安全问题请向各自上游报告。
- 程序不会自动上传本地数据；关于页更新只从本项目 GitHub Releases 下载并校验 SHA-256。如发现更新链路或安装器存在校验绕过、路径穿越等问题，请优先私密报告。

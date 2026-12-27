# CCB 本地比赛档案 · 0.1.0

本项目包含 Windows 桌面开发版、独立归档后台、录制窗口与命令行。可以手工建赛、按题存档、登记复核与回执、生成材料底稿、核算本地用量、导出并独立验包。无需网络、模型账户或外部应用。没有预填题目或演示开关。录制需要另选可信 FFmpeg 并明确授权。不要指向原软件目录。所有材料均按私人资料保管。

## 桌面入口

在已构建的 target/release 目录双击 ccb-desktop.exe。保留 ccb-archive-host.exe 和 ccb-archive-cli.exe 在同一目录。操作指南见 DESKTOP.md。

## 命令行入口

在本目录打开 PowerShell 7。以下每个命令都操作真实文件。选择一个全新空目录。赛事、题号与名称按实际情况输入。已有档案从 `list` 开始，不要重新初始化。

```powershell
$cli = (Resolve-Path '.\target\release\ccb-archive-cli.exe').Path
& $cli --help
$root = Read-Host '新档案目录的完整路径'
$contest = Read-Host '赛事短编号'
$task = Read-Host '题号'
& $cli init $root
& $cli contest $root $contest (Read-Host '赛事名称')
& $cli task $root $contest $task (Read-Host '类别') (Read-Host '题名')
& $cli list $root
```

检查上一条命令退出码为 0 后再继续。标准输出是 JSON，错误和暂存警告写入标准错误。编号、阶段、操作键只用 1–48 位小写英文字母、数字、短横线和下划线。题名和分类可以使用中文。题号在本场中唯一，同名题可分开归档。

## 保存一份材料

```powershell
$source = Read-Host '工作区外已关闭的原件完整路径'
$rev = (& $cli status $root $contest $task | ConvertFrom-Json).revision
$key = [guid]::NewGuid().ToString('N')
& $cli import $root $contest $task attachment $source $key $rev
& $cli verify $root $contest $task
```

同一次操作遇到中断时保留操作键、原文件名、内容、类型和原修订号，恢复后用相同参数重试。新操作重新读取修订号并生成新键。`STALE` 表示版本过期，`CONFLICT` 表示旧键与新内容冲突。不要自动更换键绕开冲突。

| 来源 | 归档内容 |
| --- | --- |
| attachment、swarm、btfly | 题面附件、手工选取的蜂群记录、手工选取的 BTFly 记录 |
| note、artifact、screenshot | 个人说明、过程文件、截图 |
| receipt、video、usage、report | 未分类凭证、录像索引、未对账用量文件、WP 材料 |

`list` 返回工作区相对路径。每题独立目录下的 `manifest.json` 记录原文件名与修订，原件以分类目录下的 `r序号/摘要.bin` 保存。要使用文件时先校验，将副本另存到工作区外，保留存档原件。不要运行来源不明的附件。

`10-WP/WP材料底稿.md` 按清单生成，历史稿在 `10-WP/底稿历史`。人工成文请另存为 `10-WP/WP正式版.md`，它不由程序重写，也不自动保存每一次人工编辑。底稿只整理已登记事实，未生成解题正文。缺项提示只覆盖指定分类，无法证明所有日志齐全。

## 复核、回执和报告

登记命令的完整参数见 `--help`。每项都需非空原件，并遵守相同的修订与操作键规则。

- `tool-report` 仅接受 swarm 或 btfly，以及有效的运行和阶段 ID。confirmed、unresolved、in-progress、unknown 表示人工登记的工具自报。记录计数不影响日志运行次数、人工复核或回执。
- `receipt-proof` 支持由队员标记的来源 platform-export、platform-screenshot 或 other。凭证时间填 Unix 毫秒，未知填 `-`。旧 `receipt` 保持原序列化，缺失的来源与时间均不作推断。升级前备份旧库，不能假设旧程序能读新增类型。
- `evidence` 按题查询自报、人工复核、回执及未分类凭证，末参数传 0 取最新 20 条，继续传返回的 next 直至其为空。仅返回本机登记元数据，不取正文、不代替原件摘要核验。这三项均未向外部摘要工具开放。

- 复核可用 pending、in-review、deferred、done。结束复核与题目是否答对分别记载。
- 每份回执写明阶段 ID，队员标注 correct、already-solved、incorrect 或 unknown。历史观察全部保留，同阶段有多种结果时提示核对。没有平台联查。直接 `import receipt` 保存的文件属于未分类凭证。
- `status` 核对单题原件，返回复核、回执、缺项与 WP 状态。`list` 只核对结构、文件大小和索引，不做逐字节核验。
- `report` 写入工作区外全新的 .html 文件。浏览器离线打开，点击材料时间线展开。报告包含题名、文件名、人工状态和本地费用等私人信息，时间为 UTC。快照不会自动刷新。

```powershell
& $cli status $root $contest $task
& $cli report $root $contest (Read-Host '工作区外新的 .html 完整路径')
```

## 按题登记用量

`usage` 每次接收一个 UTF-8 无 BOM JSON 对象，对应一次调用最终统计。只用别名，禁止填密钥。以下仅说明文件格式。

```json
{
  "provider": "provider-a",
  "account": "team",
  "request_id": "req-001",
  "model": "model-a",
  "tokens": 1250,
  "cost": {"basis": "actual", "currency": "CNY", "micros": 16500}
}
```

```powershell
$rev = (& $cli status $root $contest $task | ConvertFrom-Json).revision
$key = [guid]::NewGuid().ToString('N')
& $cli usage $root $contest $task (Read-Host '用量 JSON 文件完整路径') $key $rev
& $cli usage-summary $root $contest
```

金额为原币百万分之一，16500 对应 0.0165 元。估算使用 estimated，未知时省略整个 cost。只登记最终总 Token，不能累加流式累计片段。没有可靠请求 ID 时用 `import usage` 留存待核。不会自动访问模型接口或检查账户余额。

同一赛事按 provider、account、request_id 去重。已有实付时取实付。题号、模型、Token 数或同优先级金额冲突时，整笔列入 conflicts，不计入合计。分币种列 actual_micros 与 estimated_micros，unknown_cost 为费用未知的请求数。没有可计请求时 tokens 为 null。汇总仅覆盖已导入记录。

## 导出与恢复

```powershell
$out = Read-Host '工作区外尚不存在的单题副本目录'
$copy = & $cli export $root $contest $task $out | ConvertFrom-Json
if ($LASTEXITCODE -eq 0) {
    $copy.manifest_sha256
    & $cli verify-export $out $copy.manifest_sha256
}
```

请将命令返回的清单摘要独立保存。副本可脱离原工作区验证。详见包内 `导出范围.txt`。导出不追溯录像索引所指的外部视频，不包含底稿历史，也未脱敏，不能直接发给裁判或队员。摘要用于发现文件差异，无法证明来源身份。副本不能替代完整工作区备份。

中断后先停止所有写入，将整个工作区复制到另一个本机目录保全，再在副本上运行 `& $cli rebuild $root`，其中 $root 应改为副本路径。之后用 list、verify 和 status 逐题核查。重建会核对已封存的原件并恢复派生索引、缺失清单和确认标记。未登记的 staging 残留只提示保留。若原件损坏、摘要冲突或目录不合法，保留现场，另查可信备份。不要删除 .history 或自行改摘要。

## 整库备份与恢复

停止后台与所有文件编辑器后，在工作区外操作。backup 复制所有已选工作区内的普通文件与目录，根锁文件除外。仅支持带稳定编号的工作区。清单上限 16 MiB。verify-backup 比对真实目录树及文件摘要，restore-backup 仅在新位置重建。程序不通过清单字符串构造写入路径。副本含个人资料，不能打进程序包。

```powershell
$private = & $cli backup $root $newBackup | ConvertFrom-Json
if ($LASTEXITCODE) { throw '备份失败，请保留原库' }
$sha = $private.manifest_sha256
& $cli verify-backup $newBackup $sha
if ($LASTEXITCODE) { throw '核验失败' }
& $cli restore-backup $newBackup $sha $newRoot
```

许可清单以 Cargo.lock 和 ui/package-lock.json 为输入。tools/licenses/sources.json 记录本地依赖缺失正文的上游提交与补充文件摘要。selectors 的源码声明引用 MPL 2.0，标准正文复用同一依赖树中的 cssparser 0.36.0 LICENSE。打包前 tools/notices.ps1 离线检查补充文件并生成第三方清单。清单不构成发布许可审查结论。

## 文本、账单与录制验收

单题日志通过 `log-page <工作区> <赛事> <题号> <修订号> <从 0 开始的页码>` 在本机查看。页面取自核对摘要后的遮盖文本。使用 `preview-logs` 与 `export-logs` 导出，另存 SHA-256 后以 `verify-logs` 核对。CLI 帮助包含参数顺序。MCP 没有正文命令。账单使用 `bill-file` 并指定新文件名。详见 DESKTOP.md。

`tools/check_exports.py <三个程序所在目录>` 使用 Python 和 openpyxl 独立检查复核副本及账单。界面性能复现时先设置 `$env:CCB_TEST_LATENCY='1'`，再运行 ui-check.cjs，将 20 批各 500 行从文件追加到页面修订号变化的实测写入 target/ui-qa/latency.json。仅在临时目录使用合成数据。

默认跳过的测试可单独运行。设置 CCB_FFMPEG 指向可信的本机 ffmpeg.exe 后，合成视频测试不连接显示器或声音设备。

```powershell
cargo test -p ccb-capture --locked --offline --release ffmpeg_segment_roundtrip -- --ignored --nocapture
cargo test -p ccb-archive --locked --offline --release batch_baseline -- --ignored --nocapture
```

## 独立自检与用量明细

- `preflight <工作区>` 返回 JSON，退出成功表明检查结束。逐项读取 issues、write_ok、index_ok 和 staging。此检查会进行临时写入，不修改已有记录。若发现索引异常，保留现场，先核对完整备份，在恢复副本中重建。
- `model-csv <工作区> <赛事编号> <新文件.csv>` 输出按服务商、账户、模型、题号汇总的请求、Token、实付与估算。bill-file 生成的 XLSX 第二张工作表和 JSON 的 breakdown 采用相同的去重结果。原始全场包 v1 的费用校验结构保留。MCP 不返回分组字段或账户名。
- 工具 tools/check_exports.py 使用 openpyxl 与 Python CSV 模块独立核对两张表、明细行、重复与未知计费、金额单位和文本前缀。tools/ui-check.cjs 另测试读取失败的重试路径。

## 多来源回归

通过 `node tools/multi-watch.cjs <程序目录>` 在临时目录生成 8 份 UTF-8 文件，分 5 轮给每份追加 250 行。测量每轮落盘至本地快照可见的时间，重启后拼接各题片段核对完整内容，验证原有追踪授权没有跨重启恢复。记录写入 target/ui-qa/multi-watch.json。这个指标不含浏览器绘制时间。单来源页面测试可另外设置 CCB_QA_BIN 指定三个程序所在目录。

## 开发验证

```powershell
npm --prefix ui ci
npm --prefix ui run build
cargo fmt --all --check
cargo clippy --release --workspace --locked --offline --all-targets -- -D warnings
cargo test --workspace --locked --offline
cargo test --workspace --locked --offline --release
cargo build --workspace --locked --offline --release
.\tools\smoke.ps1
.\tools\native-check.ps1
node tools/ui-check.cjs
```

离线构建需要已缓存依赖。使用 Rust 1.100.1 与 Windows MSVC 本机验证。smoke.ps1 默认在系统临时目录运行后清理，传 -Keep 可保留检查材料。使用单机独占锁，导入按前版摘要追加到 SQLite，建题与重建仍需扫描。浏览器联调脚本需要可解析的 Playwright 与 Chrome。原生测试应在没有桌面实例时运行。元数据文件上限 16 MiB。当前适用于手工归档，未测大规模吞吐、断电、磁盘耗尽、网络盘、跨机迁移或多进程长期运行。

## 复核预算和交付

- `budget <工作区> <赛事ID> <币种> <金额或-> <操作键> <赛事事件修订号>` 追加本场预算，金额允许零和至多六位小数。用短横线停用。usage-summary 和 bill-file 的 JSON 返回 budgets，金额以六位小数字符串传递。XLSX 只在存在有效预算时增加「本场预算」。预算只触发本机提醒，未授权 MCP 查看。
- 用可信脚本运行 `.\tools\verify-package.ps1 -Archive .\dist\文件名.zip -ExpectedSHA256 "独立记录的摘要"`，校验外层摘要、内部文件集合及每项内容。随包的摘要文件和脚本无法替代独立来源。开发包未签名。
- 将 CCB_FFMPEG 指向本机已经核实的 ffmpeg.exe，在源码目录运行 `cargo test -p ccb-capture --release --locked --offline ffmpeg_ -- --ignored --nocapture`。仅测试构建支持合成输入，其中小时切段测试使用加速媒体，预期报告时间异常。实际录制时需复核此类提示。
- 同组测试包括状态写入异常与封段中断。后者只终止测试自行启动的独立合成录像进程，监听编码器句柄退出，复读已封存段，核对原目录未被修改。测试中的中断点仅编入测试二进制。可用 `ccb-archive-cli.exe audit-recording "本机录像会话完整路径"` 脱离工作区复查。continuous_us 是从起点连续核验的末端，end_us 为最后核验位置。缺失或无法解析的封存信息会进入待核清单，文件系统错误或原片摘要不符仍返回错误。

## 归档性能与分项对账

- `tools/resource_pair.py <开发包解压目录>` 使用 Windows Python 标准库对子进程做一次未关联和一次关联日志的同输入测量，每轮 11 秒。输出在 target/ui-qa/对应包名/resource-pair.json。包含启动到首份快照、CPU 时间、峰值工作集、进程 I/O 和工作区净增。实际磁盘写放大、浏览器进程和全机负载均未计入。
- 单次用量 JSON 新增可选 token_detail，参见 DESKTOP.md。分项按缓存、推理的包含关系拆成五个互斥量后再去重。usage-summary 和账单 JSON 的 token_parts.requests 为有明细的请求数。model-csv 与 Excel 模型明细有数据时才追加覆盖计数及五列分项。不据此推断各厂商余额或单价。保存新格式后请避免降级打开。

## 录像定位与单题复读

- `link-video` 和 `video-reference` 的位置参数为自录制开始的整数微秒，左闭右开。选择的 CCB-recording 目录和已封存片段须位于本地。题目中保存结构化索引和相对路径。与现场时间的关系需由人工确认。桌面在主写入进程外读片，MCP 仅能查询原有摘要。
- 要导出本题含原片副本，先在 `preview-media` 核对范围、敏感信息、未关联数与字节。确认复制所有列出的完整片段后，以同一预览码运行 `stage-media` 和 `finish-media`。后者仅处理前者返回的专用暂存目录，独立复读完成后才改为正式副本名。请另存 manifest_sha256，使用 `verify-media` 脱离工作区核验。各命令参数见 CLI --help。原片不经剪辑，可能含其他私人内容，只做本机留存。
- `tools/check_video.py <开发包目录> [可信的本地 ffmpeg.exe 路径]` 在临时目录检查关联、修订冲突、离线副本、备份恢复、清单外文件、摘要异常及复制失败。带 FFmpeg 路径时通过 lavfi 合成 2 个小时片段，分别核验导出后的解码帧数。未用真实屏幕。另用 `tools/check_upgrade.py <旧开发包目录> <新开发包目录>` 检查旧档恢复、继续入档和恢复前后账单不变。

## 价格版本与批量入档验证

- 在项目目录运行 `python tools/check_usage_batch.py <开发包解压目录>`。只使用临时目录，读取对应版本 DESKTOP.md 的价格示例，验证 500 条同题用量、BOM、CRLF、超限退回、原件 SHA-256、重试、全场副本和整库恢复。需要本机 Python 3.10 或更高版本。价格以五个互斥分项和 1、1000 或 1000000 Token 为单位，价格字段为原币百万分之一的整数。CSV 和 Excel 使用精确合计，兼容读取方仍可取舍入到六位的 estimated_micros。
- `tools/check-permissions.ps1 -BinDir <解压目录>` 使用新建临时库，在 staging 临时拒绝三种创建权限，检查自检与真正入档同时报错、旧档可读、恢复权限重试和遗留暂存提示，并在 finally 还原 ACL。脚本不会更改用户现有档案目录，已加入开发打包流程。

## 跨题摘录与复算

`excerpt <工作区> <赛事ID> <目标题号> <来源JSON> <操作键> <目标当前修订>` 的来源 JSON 为包含 task、revision、sha256、first 和 last 的对象。行号从 1 开始，含两端。表单只提交来源定位，正文由档案服务从同场已有原件复算。撤销使用 `withdraw-excerpt <工作区> <赛事ID> <目标题号> <摘录修订号> <操作键> <目标当前修订>`。两项均为仅限本机的命令。没有扩展 MCP 权限。

执行 `cargo test -p ccb-archive --release --locked --offline excerpt` 验证同名异题、重复请求、遮盖块中途开始、中文与 CRLF 的原始偏移、长行分页、来源缺失与错位、离线单题和全场复读。校验和重建会使用第一版隐藏规则复算摘录。后续扩展隐藏规则时需要按历史版本保留旧算法。工作区写入新注解后不能降级打开，升级前先冻结独立备份。

## 本机收件箱

存放于 `contests/c-<赛事ID>/inbox/<收件编号>/`。编号由工作区、赛事、材料类型、文件名、内容摘要和长度共同决定。每件包含 original.bin、entry.json 和 seal。写入采用同卷暂存、校验再安装。归题副本与撤销都复用单题修订链，分配情况从记录计算，无第二套可变状态。整库恢复会核验全部收件，单题独立导出保留实体副本和来源编号。

- `receive <工作区> <赛事ID> <类别> <本地文件>` 支持 attachment、swarm、btfly、note、artifact、screenshot。
- `inbox <工作区> <赛事ID> <页码>` 从 0 开始，每页最多 30 件。每件列出最多 10 个有效归属，count 为完整数量。
- `file-material <工作区> <赛事ID> <题号> <收件编号> <操作键> <当前修订>` 核对内容并登记完整副本。
- `unfile <工作区> <赛事ID> <题号> <归档修订> <操作键> <当前修订>` 保留历史。向旧版本降级须使用写入新注解之前冻结的独立备份。

专项用例为 `cargo test --release --offline --locked -p ccb-archive inbox_assignment`。界面验收和备份复读见 tools/ui-check.cjs。

## 本场日志全文搜索与序号复核

- `search-logs <工作区> <赛事ID> <题号> <JSON>` 使用 text、revision 和 head，后两项取自 snapshot。可选 source 为 swarm、btfly、note。将 next 作为同一条件的 cursor 继续查。按修订倒序、行号升序，每批最多 40 行，通常每批最多检查 24 个修订或 4 MiB，较大单个修订单独读取。多题查询由界面轮询。后台为活动工作区按需建立内存三字节索引，使用 16 MiB 位图预算和 8192 项上限，按修订封印区分上下文，候选仍需原件校验和逐行匹配。关闭进程即释放。
- `log-sequence <工作区> <赛事ID> <题号> <修订> <字段名>` 手工核查 JSONL。只返回计数、区间与异常位置，不返回日志正文。序号以字符串返回以避免丢失精度。上限和计数语义见 DESKTOP.md。
- 桌面归档请求改用 `ccb-archive-host request-stdin <工作区编号> <操作>`，传入 UTF-8 JSON 字符串数组并关闭标准输入。人工 CLI 仍支持原参数接口，请避免在命令行提供敏感信息。搜索和序号核对未开放至 MCP。
- `tools/check_log_review.py <程序目录>` 检查 25 万行边界、原文件离线、500 页检索、缓存排除、前后工作区文件摘要一致。tools/ui-check.cjs 使用同一标准输入命令，对第 501 行跳转、51 行分页、隐藏和序号缺口进行界面验证。

## 本机 MCP 会话与断线

会话与 Windows 命名管道已校验的客户端进程句柄绑定。在新的会话操作开始前检查原句柄是否已终止，并核对授权时限。仅在收到 notifications/initialized 后可批准，桥进程重启不继承旧授权。登录会话校验不替代软件签名。设置页 bridge-events 仅读取最近 64 KiB 的审计尾部，展示至多 50 条已知类型，不能由 MCP 调用。

`cargo test --release -p ccb-archive-host --offline --locked --test lifecycle` 覆盖协商阶段拒绝授权、同名会话隔离、强退一个客户端、旧会话清理、未知工具拒绝、审计展示范围。tools/ui-check.cjs 还会启动真实 stdio 测试进程验证授权、读取与异常退出。没有向外部客户端发送题目数据。

## 单题底稿验收

从源码根目录运行 `python tools/check_wp.py <开发包目录> <空白界面QA截图.png>`，选用已知不含私人信息的本机测试截图。脚本只读取该图，在临时目录验证追加截图、原件和历史、重复导入、两次重建、手写稿字节、同名题目隔离、过期修订拒绝、离线单题复读和整库恢复。测试不会调用屏幕采集。脚本需要支持断言的 Python 3 环境。

## A13 选择性文本导出

`preview-review`、`export-review` 和离线 `verify-review` 的参数顺序见 CLI 帮助。选择 JSON 包含 status 或 snapshot 提供的 head 及 items 数组。每项提供 revision，first 和 last 是可选的原件行号，hide 为不重复的原件行号数组。用预览时同一份 JSON 和返回的 preview 生成本地副本，再用独立保存的 manifest_sha256 核对。明文选择条件不含正文。桌面应用经本机 IPC 传递，MCP 不开放这三项操作。

`python tools/check_review.py <开发包目录>` 验证 6 个修订、撤销、编码、二进制隔离、文字与清单一致、原件变动拒绝、脱离原库核验及异常清单。浏览器流程另覆盖手动选择、取消保存、输出与预览逐字比对和本地校验入口。复核副本不作对外交付承诺，详见 DESKTOP.md。

## A11 本机接口档案

`profile <工作区> <赛事ID> <本地接口档案JSON> <操作键> <当前赛事修订号>` 写入赛事事件历史。JSON 只接受 alias、vendor、product、protocol、provider、account、model 和布尔值 enabled。可选分类见 crates/archive/src/ledger.rs。不要传入凭据、真实账户或 URL。命令参数可能进入系统历史，别名及模型会进入私人备份。校验拒绝未知字段和部分常见密钥前缀，无法识别全部敏感值。

账单的 breakdown 在有档案时提供 link，state 可为 linked、unbound、unmatched 或 ambiguous。仅 linked 返回唯一钱包，匹配按本场最新关联回看历史。profile_revision 为采用的赛事事件修订号。无档案时旧账单明细列保持兼容。MCP 仅允许费用汇总，不提供钱包或档案的读写工具。

`python tools/check_profiles.py <开发包目录>` 使用临时工作区核对精确匹配、共享钱包、停用与冲突、阈值、表格、全场复读和离线恢复。tools/ui-check.cjs 还覆盖从账单填入、钱包复用、低额定位、精确筛选和备份恢复。未连接实际服务商。

## A11 独立配额窗口

- 先登记本场钱包。只有窗口时，wallet 命令的余额项用 windows，剩余和总量均为 -，有效分钟仍给 1 到 1440 的整数。原来的普通钱包事件保持序列化兼容。
- `quota <工作区> <赛事ID> <配额窗口JSON> <操作键> <当前赛事修订号>` 追加记录。JSON 严格包含 wallet、window、reading。前两者为短别名。reading 为显式 null 表示停用，不能省略。对象内必填 observed_ms、unit、remaining、valid_minutes。选填 reset_ms、limit。时间为 Unix 毫秒，unit 为 requests、tokens 或 credits，数量为十进制 u64 字符串。未知总量、重置时刻用 null。不得提供密钥。
- 读取本场快照 wallets[].windows。state 取 fresh、unknown、future、expired、reset。低额只在 fresh 时判断，比较时升至 u128。主界面和赛前自检还按当前时间使旧快照失效。相同窗口的旧读数只追加到历史，停用后若需重新开始须提供晚于停用时刻的新观测。费用汇总不相加独立窗口，导出账单 JSON 另附 quota_windows，XLSX 另附配额窗口表。外部摘要工具不开放此操作或明细。
- 运行 `python tools/check_quota.py <开发包目录>`，验证严格阈值、重置、过期、迟到记录、防止停用后旧读数复活、64 位整数字符串、账单导出、私人副本和整库迁移。另有 Rust 单元测试和 tools/ui-check.cjs 桌面交互流程。

## A12 本机只读分页

apps/archive-host/src/pages.rs 将分页状态保存在单个 Client 内。题目列表绑定本场有序题号与各题最新修订摘要，时间线绑定单题修订摘要。主控不接受任意偏移、跨题、跨工具或跨会话的续读请求。继续读取时重新核对归档版本，不一致返回重新读取提示。会话结束后不持久化翻页凭据。任务与时间线共用 16 个最近的分页凭据，每个存活 120 秒。凭据失效先丢弃已缓存页，再重新请求第一页。会话授权范围与人工核对步骤见 DESKTOP.md。

从源码目录运行 `python tools/check_mcp_pages.py <开发包目录>`，通过本机临时命名管道与独立 stdio 子进程核对 103 道题、53 项单题登记、续读及排序、资料变更、两个同名会话的授权隔离、撤销、限流和审计。加 --small 只测 4 题和 4 项，不能代替大页验收。自动化未调用真实客户端或模型。Rust 测试 cursor_expiry_and_cache_bound 覆盖缓存容量与过期边界，tools/ui-check.cjs 另检桌面审计原因。

## A11 账期汇总核对

`statement <工作区> <赛事ID> <本地账期汇总JSON> <操作键> <当前赛事修订号>` 只接受 id、source、provider、account、currency、start_ms、end_ms、amount、enabled。source 为 vendor、organization 或 harness。时间为 Unix 毫秒，区间左闭右开，结束不能在未来。金额为非负十进制字符串，最多六位小数。首次 enabled 为 true。同一编号只可改金额，或保持当前金额并将 enabled 改为 false 撤回。命令参数可能进入历史，不得输入凭据或真实账号。

用量条目新增可选 billed_ms。缺省值不写回历史序列化结果。以稳定请求合并观测，唯一已知计费时间才能参与账期匹配。全场汇总不叠加账期金额，usage-summary 的 statements 列出当前核对结果与历史。桌面私有 JSON 保留历史，Excel 及 `statement-csv <工作区> <赛事ID> <目标.csv>` 列出每份最新状态。MCP 费用工具不返回该明细。运行 `python tools/check_statements.py <开发包目录>` 检查账期边界、修订、撤回、冲突、补录、跨币种、导出与恢复，另用 tools/ui-check.cjs 检查桌面路径。

## 开发包迁移验收

在独立可信的源码目录运行。将 $v 和 $sha 设置为独立记录的完整版本号和 64 位摘要。先运行第一条核验，成功后才解压至新的空目录 $destination。最后两行只用于已确认来源的本地开发构建，迁移测试会启动临时副本的 CLI 和后台。

```powershell
$zip = ".\dist\$v.zip"
.\tools\verify-package.ps1 -Archive $zip -ExpectedSHA256 $sha -ExpectedVersion $v
# 解压后再运行
.\tools\verify-package.ps1 -Archive $zip -ExpectedSHA256 $sha -ExpectedVersion $v -InstalledDirectory $destination
python tools/test_package.py $zip $sha
python tools/test_install.py $zip $sha
python tools/check_relocation.py $zip $sha
```

外部核验要求当前版本固定格式的清单，安装目录七项逐一对照 ZIP，包括清单本身。允许 Windows 保留 Zone.Identifier，不修改文件属性或执行策略。封装前的内部检查还会拒绝所有附加文件流。目录检查仅反映核验时的内容。开发包与赛前最终空白备份分开管理，后者待全套完成、首次真实测试前另行封存。

## 启动与进度检查

`python tools/check_startup.py target/release` 在临时目录建 12 题，验证正常启动、单项材料等长损坏时拒绝启动、还原该测试材料后重开且修订链不变。后台进度只发送阶段和计数，单独限流，桌面中断读取时不阻止重建。tools/ui-check.cjs 单独控制等待和首次快照错误，验证提示及重连。该流程不读取真实比赛档案。

## 录像恢复回归

运行 `python tools/check_recording_audit.py target/release`。用临时字节夹具覆盖缺原片、缺封存、等长以外的原片变动、30 fps 的正负偏移、旧记录、过程统计缺损、整行丢失、丢帧与重复帧、时间回退及未封存末尾。每次审计前后比较文件字节摘要及修改时间。FFmpeg 合成片段的解码由 check_video.py 与 ccb-capture 中的独立用例负责。

过程统计按行读取，最多 32 MiB、100000 条，每行包含换行不超过 4096 字节。遇到异常仅使用此前完整行，标记待复核。新录制将 progress_format 置为 1，并在结束记录保存 progress_samples。旧格式无该字段时仍能核对原片。丢帧统计取报告的累计最大值。检查不会回写录像，不会根据进度数字生成录像引用。

## 困难题交接与 CTF-BTFLy 对接

`crates/archive/src/handoff.rs` 把「蜂群自报未解 → 中控台生成提示词与交接包 → 解题方回传 flag 与数据 → 中控台提交」做成任务修订链上的一条可复核流水：`handoff`（提示词，`04-人工记录`）→ `handoff-dispatch`（投递记录）→ `btfly-result`（回传原文，`03-BTFly记录`）→ `receipt{stage:platform-h0001, origin:platform-api}`（平台响应原文，`07-回执`）；任一步之前可 `handoff-cancel`。快照 `tasks[].handoff` 给出最近一张交接单的状态，`receipt_label`/`receipt_conflict`/`needs_receipt_review` 沿用既有回执规则。

赛事级配置写事件账 `handoff-config <工作区> <赛事ID> <工作区外的交接目录> <http(s)平台地址> <true|false 自动值守> <操作键> <赛事事件修订号>`；平台令牌用 `handoff-token <工作区> <赛事ID> <令牌>` 保存为当前 Windows 用户的 DPAPI 密文（`%LOCALAPPDATA%\CCB-ZC\platform`，也可用 `CCB_CREDENTIAL_DIR` 改目录），不进工作区与事件账；`handoff-submit` 用 `-` 表示读取已保存的令牌。

交接目录约定：`<交接目录>/inbox/<赛事>/<题号>/<h0001>/{handoff.json,prompt.md,files/,READY}`，回传写到 `<交接目录>/outbox/<赛事>-<题号>-<handoff>.json`（`{"handoff","contest","task","status":"solved|unsolved|error","flag","data","solver"}`）。提交只做 `GET /api/v1/challenges`（按题名匹配）与一次 `POST /api/v1/challenges/attempt`，网络走系统 WinHTTP（`crates/win-platform/src/net.rs`）。

档案后台的空闲时钟每 `CCB_HANDOFF_TICK_MS`（默认 20 秒）对 `auto=true` 的赛事推进同一条流水：为「最后一条蜂群自报为未解决且尚无交接单、尚无已解回执」的题建单并投递，收取 `outbox` 回传，对 `solved` 的回传提交；结果在快照 `handoff_tick.last`。取消过的交接单不会自动重建。

`python tools/check_handoff.py target/release` 用本机回环桩 `tools/mock_ctfd.py` 跑完整链路：建单幂等、交接包内容、各类错误回传不落记录、错令牌 403、取消与重建 `h0002`、自动值守一轮完成四步；不使用真实平台或真实账号。设计与边界见开发文档 10。

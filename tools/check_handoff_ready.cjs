// 29 号 / batch12 契约命名的就绪与自动交接闭环回归入口。
// 实际用例在 check_handoff_v04.cjs：真实 release archive-host/archive-cli + mock BTFLy/CTFd + 本地信号文件。
// 运行: CCB_QA_BIN=target/release node tools/check_handoff_ready.cjs
require('./check_handoff_v04.cjs')

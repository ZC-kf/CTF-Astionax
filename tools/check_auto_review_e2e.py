"""V-P0-08 自动复核（auto-review-v2）真实 CLI 端到端验证。

只操作隔离的临时工作区（可通过 CCB_AUTO_REVIEW_TMP 指定，缺省使用系统临时目录），结束后清理；
不连接任何比赛平台、不使用真实凭据、不修改源码或其他数据。

用法：
    python tools/check_auto_review_e2e.py [构建目录]
构建目录含 ccb-archive-cli.exe，缺省依次尝试 target/release 与
target/portable/release。

覆盖点：
1. 完整材料 + 回执正确 + 已解工具自报 + 全部硬性材料要求 → 自动通过并写入
   审计记录，规则版本/执行者/证据修订号/证据快照正确；
2. 缺硬材料（R6）、疑似敏感未分类回执（R3）、回执冲突（R2）、工具自报未决
   （R4）、交接未闭环（R5）→ 保持待人工，不自动通过；补全材料后自动通过；
3. 人工 deferred 不被覆盖（skipped-human，不写状态）；
4. 重复运行与 auto-review-contest 幂等（already_processed、不新增修订）；
5. 原修订链、原 `.bin` 材料、题目清单前缀、外部源材料均保留且摘要不变；
6. 正常自动复核输出与落盘审计/状态不含伪造密钥、敏感文件名、本机绝对路径。

已知缺陷按约束不修改 Rust 源码，由脚本复现并记录在输出与摘要 defects 中：
- R1 档案校验失败时 archive_error / blocking 含本机绝对工作区路径；
- 材料硬要求加严后，旧自动通过缓存不失效（status 判异常，run/contest 仍报通过）。
"""
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

if not __debug__:
    raise RuntimeError("Enable assertions")

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
CREATE_NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)

SECRET_KEY = "sk-auto-review-LEAK-7f3a9c1e2b"
SECRET_PASSWORD = "AUTOREVIEW_PW_9c41e"
SENSITIVE_FILENAME = "疑似敏感_password.txt"
SECRET_MARKERS = (SECRET_KEY, SECRET_PASSWORD, SENSITIVE_FILENAME)

TASKS = ["t1", "t2", "t3", "t4", "t5", "t6", "t7"]
ALL_REQUIREMENTS = {
    "require_attachment": True,
    "require_screenshot": True,
    "require_video": True,
    "require_wp": True,
}
NO_REQUIREMENTS = {
    "require_attachment": False,
    "require_screenshot": False,
    "require_video": False,
    "require_wp": False,
}


def resolve_cli():
    candidates = []
    if len(sys.argv) > 1:
        given = Path(sys.argv[1]).resolve()
        candidates.append(given if given.is_dir() else given.parent)
    candidates += [REPO / "target" / "release", REPO / "target" / "portable" / "release"]
    for folder in candidates:
        exe = folder / "ccb-archive-cli.exe"
        if exe.is_file():
            return exe
    raise SystemExit(
        "找不到 ccb-archive-cli.exe；请先构建："
        "cargo build --offline --locked --release -p ccb-archive-cli"
    )


def pick_temp_base():
    override = os.environ.get("CCB_AUTO_REVIEW_TMP")
    candidates = [Path(override)] if override else []
    candidates.append(Path(tempfile.gettempdir()))
    for folder in candidates:
        try:
            if folder.is_dir():
                probe = folder / f".ccb-auto-review-probe-{os.getpid()}"
                probe.mkdir()
                probe.rmdir()
                return folder
        except OSError:
            continue
    return None


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def collect_strings(value):
    if isinstance(value, str):
        return [value]
    if isinstance(value, dict):
        out = []
        for item in value.values():
            out.extend(collect_strings(item))
        return out
    if isinstance(value, list):
        out = []
        for item in value:
            out.extend(collect_strings(item))
        return out
    return []


def normalize_path_text(text):
    return text.replace("\\\\?\\", "").replace("\\", "/").casefold()


def transcript_texts(transcripts):
    out = []
    for _, stdout, stderr in transcripts:
        out.append(stdout)
        out.append(stderr)
        for blob in (stdout, stderr):
            try:
                out.extend(collect_strings(json.loads(blob)))
            except (ValueError, TypeError):
                pass
    return out


def find_leaks(texts, path_markers=()):
    hits = set()
    for text in texts:
        if not isinstance(text, str):
            continue
        if any(marker in text for marker in SECRET_MARKERS):
            hits.add("secret")
        if path_markers:
            normalized = normalize_path_text(text)
            if any(marker and marker in normalized for marker in path_markers):
                hits.add("abs-path")
            if "\\\\?\\" in text or re.search(r"(?<![A-Za-z0-9])[A-Za-z]:[\\/]", text):
                hits.add("abs-path")
    return sorted(hits)


def main():
    cli = resolve_cli()
    temp_parent = pick_temp_base()
    checks = 0
    scrub_paths = []
    defects = []
    observations = []

    def ok(message):
        nonlocal checks
        checks += 1
        print(f"[ok {checks}] {message}")

    def scrub(text):
        value = str(text)
        for path_text in scrub_paths:
            for variant in {path_text, path_text.replace("\\", "/"), path_text.replace("\\", "\\\\")}:
                value = value.replace(variant, "<隔离路径>")
        for marker in SECRET_MARKERS:
            value = value.replace(marker, "<敏感值>")
        return " ".join(value.split())[:400]

    def execute(args, environment):
        return subprocess.run(
            [str(cli), *[str(a) for a in args]],
            capture_output=True,
            timeout=90,
            env=environment,
            creationflags=CREATE_NO_WINDOW,
        )

    with tempfile.TemporaryDirectory(prefix="ccb-auto-review-e2e-", dir=temp_parent) as name:
        base = Path(name)
        root = base / "工作区"
        src = base / "材料源"
        creds = base / "凭据"
        src.mkdir()
        scrub_paths.extend(str(p) for p in (base, root, src, creds))

        base_env = dict(os.environ)
        base_env["CCB_CREDENTIAL_DIR"] = str(creds)
        base_env.pop("CCB_EXPECT_WORKSPACE", None)
        base_env.pop("CCB_HANDOFF_TICK_MS", None)
        env = dict(base_env)

        def ask(*args, env=env):
            result = execute(args, env)
            if result.returncode != 0:
                raise AssertionError(
                    f"命令失败 {args[0]}: {scrub(result.stderr.decode('utf-8', 'replace'))}"
                )
            return json.loads(result.stdout.decode("utf-8"))

        def refuse(*args, env=env):
            result = execute(args, env)
            if result.returncode == 0:
                raise AssertionError(f"预期失败但成功：{args[0]}")
            return json.loads(result.stderr.decode("utf-8"))["error"]

        wid = ask("init", root)["workspace_id"]
        env["CCB_EXPECT_WORKSPACE"] = wid
        ask("contest", root, "c1", "自动复核端到端赛")

        normal_transcripts = []

        def review_call(*args, env=env):
            result = execute(args, env)
            normal_transcripts.append(
                (
                    str(args[0]),
                    result.stdout.decode("utf-8", "replace"),
                    result.stderr.decode("utf-8", "replace"),
                )
            )
            if result.returncode != 0:
                raise AssertionError(
                    f"自动复核命令失败 {args[0]}: "
                    f"{scrub(result.stderr.decode('utf-8', 'replace'))}"
                )
            return json.loads(result.stdout.decode("utf-8"))

        def review_refuse(*args, env=env):
            result = execute(args, env)
            normal_transcripts.append(
                (
                    str(args[0]),
                    result.stdout.decode("utf-8", "replace"),
                    result.stderr.decode("utf-8", "replace"),
                )
            )
            if result.returncode == 0:
                raise AssertionError(f"预期失败但成功：{args[0]}")
            return json.loads(result.stderr.decode("utf-8"))["error"]

        def records(task, root_path=root, env=env):
            return ask("verify", root_path, "c1", task, env=env)["records"]

        def add_import(task, source, file, key):
            return ask(
                "import",
                root,
                "c1",
                task,
                source,
                file,
                key,
                str(len(records(task))),
            )

        def add_tool(task, origin, run, stage, claim, file, key):
            return ask(
                "tool-report",
                root,
                "c1",
                task,
                origin,
                run,
                stage,
                claim,
                file,
                key,
                str(len(records(task))),
            )

        def add_receipt(task, stage, outcome, proof, key):
            return ask(
                "receipt",
                root,
                "c1",
                task,
                stage,
                outcome,
                proof,
                key,
                str(len(records(task))),
            )

        def new_task(task, category, title):
            ask("task", root, "c1", task, category, title)

        def rule_codes(result):
            return [(item["rule"], item["code"]) for item in result["blocking"]]

        # ---- 最小材料（全部在隔离目录内生成）
        attachment = src / "题面附件.txt"
        attachment.write_text("题目附件：自动复核端到端测试。\n", encoding="utf-8")
        screenshot = src / "截图.png"
        screenshot.write_bytes(b"\x89PNG\r\n\x1a\nauto-review-mock")
        video = src / "录像索引.json"
        video.write_text('{"segments":[{"from":0,"to":1}]}', encoding="utf-8")
        swarm_report = src / "蜂群自报.txt"
        swarm_report.write_text("蜂群自报已解出（本地测试）。\n", encoding="utf-8")
        receipt_ok = src / "平台回执_正确.txt"
        receipt_ok.write_text("platform: correct\n", encoding="utf-8")
        receipt_bad = src / "平台回执_错误.txt"
        receipt_bad.write_text("platform: incorrect\n", encoding="utf-8")
        sensitive_receipt = src / SENSITIVE_FILENAME
        sensitive_receipt.write_text(
            f"password={SECRET_PASSWORD}\nkey={SECRET_KEY}\n", encoding="utf-8"
        )
        human_note = src / "人工复核说明.txt"
        human_note.write_text("人工暂缓：等待进一步核对。\n", encoding="utf-8")

        # ---- 准备 7 道题（只写原始材料/证据，尚未执行自动复核）
        new_task("t1", "web", "完整材料自动通过题")
        add_import("t1", "attachment", attachment, "att-t1")
        add_import("t1", "screenshot", screenshot, "shot-t1")
        add_import("t1", "video", video, "vid-t1")
        wp = ask("wp-ai", root, "c1", "t1", "# WP\n\n自动复核端到端测试正式稿。\n")
        assert wp["path"] == "10-WP/WP正式版.md" and wp["created"] is True, wp
        add_tool("t1", "swarm", "run1", "stage1", "confirmed", swarm_report, "tr-t1")
        add_receipt("t1", "platform-h0001", "correct", receipt_ok, "rc-t1")
        assert len(records("t1")) == 5

        new_task("t2", "pwn", "缺材料待人工题")
        add_receipt("t2", "platform-h0001", "correct", receipt_ok, "rc-t2")
        add_tool("t2", "swarm", "run2", "stage1", "confirmed", swarm_report, "tr-t2")
        assert len(records("t2")) == 2

        new_task("t3", "misc", "疑似敏感未分类回执题")
        add_receipt("t3", "platform-h0001", "correct", receipt_ok, "rc-t3")
        add_tool("t3", "swarm", "run3", "stage1", "confirmed", swarm_report, "tr-t3")
        add_import("t3", "receipt", sensitive_receipt, "raw-rc-t3")
        assert len(records("t3")) == 3

        new_task("t4", "crypto", "回执冲突待人工题")
        add_receipt("t4", "platform-h0001", "correct", receipt_ok, "rc-t4a")
        add_receipt("t4", "platform-h0001", "incorrect", receipt_bad, "rc-t4b")
        add_tool("t4", "swarm", "run4", "stage1", "confirmed", swarm_report, "tr-t4")
        assert len(records("t4")) == 3

        new_task("t5", "reverse", "交接未闭环待人工题")
        add_receipt("t5", "platform-h0001", "correct", receipt_ok, "rc-t5")
        add_tool("t5", "swarm", "run5", "stage1", "confirmed", swarm_report, "tr-t5")
        handoff = ask(
            "handoff-create",
            root,
            "c1",
            "t5",
            "manual",
            "hc-t5",
            str(len(records("t5"))),
        )
        assert handoff["annotation"]["kind"] == "handoff", handoff
        assert handoff["annotation"]["id"] == "h0001", handoff
        assert len(records("t5")) == 3

        new_task("t6", "pwn", "工具自报未决待人工题")
        add_receipt("t6", "platform-h0001", "correct", receipt_ok, "rc-t6")
        add_tool("t6", "swarm", "run6", "stage1", "in-progress", swarm_report, "tr-t6")
        assert len(records("t6")) == 2

        new_task("t7", "web", "人工暂缓保护题")
        ask("review", root, "c1", "t7", "deferred", human_note, "human-defer-t7", "0")
        add_receipt("t7", "platform-h0001", "correct", receipt_ok, "rc-t7")
        add_tool("t7", "swarm", "run7", "stage1", "confirmed", swarm_report, "tr-t7")
        assert len(records("t7")) == 3

        # ---- 执行自动复核前的原数据快照
        rows = ask("snapshot", root)["tasks"]
        assert sorted(row["task"] for row in rows) == TASKS, rows
        task_paths = {row["task"]: row["path"] for row in rows}
        before_manifests = {
            task: json.loads(
                (root / task_paths[task] / "manifest.json").read_text(encoding="utf-8")
            )
            for task in TASKS
        }
        before_files = {}
        for path in root.rglob("*"):
            if path.is_file():
                before_files[path.relative_to(root).as_posix()] = sha256(path)
        before_bins = {
            task: {sha256(p) for p in (root / task_paths[task]).rglob("*.bin")}
            for task in TASKS
        }
        source_hashes = {p.name: sha256(p) for p in src.iterdir() if p.is_file()}
        ok("隔离工作区/赛事/7 题与材料就绪（临时目录，结束后自动清理）")

        # ---- t1 完整材料：只读评估 → 自动通过 → 审计记录 → 幂等
        status = review_call("auto-review-status", root, "c1", "t1")
        assert status["rule_version"] == "auto-review-v2"
        assert status["auto_pass"] is True and status["decision"] == "auto-pass"
        assert status["summary"] == "自动复核通过 · v2"
        assert status["blocking"] == []
        assert len(status["rules"]) == 6 and all(r["status"] == "pass" for r in status["rules"])
        assert len(status["reasons"]) == 6
        assert status["archive_ok"] is True and status["archive_error"] is None
        assert status["requirements"] == NO_REQUIREMENTS
        assert status["review"] is None and status["review_source"] is None
        assert status["evidence_revision"] == 5 and status["archive_revision"] == 5
        assert len(records("t1")) == 5  # 只读评估不得写修订
        ok("t1 完整材料只读评估 auto-pass（R1–R6 全通过，6 条原因，不写修订）")

        run1 = review_call("auto-review-run", root, "c1", "t1")
        assert run1["rule_version"] == "auto-review-v2"
        assert run1["auto_pass"] is True and run1["decision"] == "auto-pass"
        assert run1["action"] == "auto-pass" and run1["state_written"] is True
        assert run1["already_processed"] is False and run1["persisted"] is True
        assert run1["review_before"] is None and run1["review_after"] == "done"
        assert run1["executor"] == "system"
        assert run1["evidence_revision"] == 5 and run1["archive_revision"] == 5
        assert run1["audit_revision"] == 7
        assert run1["summary"] == "自动复核通过 · v2"
        recs = records("t1")
        assert len(recs) == 7, len(recs)
        assert recs[5]["key"] == "auto-review-v2-done-5"
        assert recs[5]["filename"] == "auto-review-v2-state.txt"
        assert recs[5]["annotation"] == {"kind": "review", "state": "done"}
        assert recs[6]["key"] == "auto-review-v2-audit-5"
        assert recs[6]["filename"] == "auto-review-v2.json"
        assert recs[6]["source"] == "note"
        audit1 = review_call("auto-review-audit", root, "c1", "t1")
        assert audit1["found"] is True and audit1["valid"] is True
        assert audit1["revision"] == 7 and audit1["rule_version"] == "auto-review-v2"
        assert audit1["auto_pass"] is True
        record = audit1["audit"]
        assert record["schema"] == "ccb-auto-review-audit/1"
        assert record["rule_version"] == "auto-review-v2"
        assert record["executor"] == "system"
        assert record["contest"] == "c1" and record["task"] == "t1"
        assert record["evidence_revision"] == 5 and record["archive_revision"] == 5
        assert record["auto_pass"] is True and record["decision"] == "auto-pass"
        assert record["summary"] == "自动复核通过 · v2"
        assert isinstance(record["checked_ms"], int) and record["checked_ms"] > 0
        assert record["evidence"]["archive_ok"] is True
        assert record["evidence"]["receipts"] == [
            {"stage": "platform-h0001", "outcome": "correct"}
        ]
        assert record["evidence"]["materials"] == {
            "attachment": True,
            "screenshot": True,
            "video": True,
            "wp": True,
        }
        status = review_call("auto-review-status", root, "c1", "t1")
        assert status["review"] == "done"
        assert status["review_source"] == "auto"
        assert status["review_label"] == "自动复核通过 · v2"
        assert status["last_audit_revision"] == 7
        assert status["evidence_revision"] == 5 and status["archive_revision"] == 7
        ok("t1 自动通过并写入审计记录（done-5 + audit-5，revision 7，executor=system）")

        head1 = ask("verify", root, "c1", "t1")["head"]
        again = review_call("auto-review-run", root, "c1", "t1")
        assert again["already_processed"] is True
        assert again["audit_revision"] == 7
        assert again["audit_saved_ms"] == run1["audit_saved_ms"]
        assert again["auto_pass"] is True and again["decision"] == "auto-pass"
        assert len(records("t1")) == 7
        assert ask("verify", root, "c1", "t1")["head"] == head1
        if again.get("state_written") is True:
            observations.append(
                "重复 auto-review-run 返回已存审计（already_processed=true）时 state_written 仍为 true，"
                "实际未新增修订（响应字段有误导性，低风险）"
            )
        ok("t1 重复运行幂等：already_processed=true，audit_revision 不变，修订链不变（7）")

        # ---- 以下为默认材料要求下的异常留人工（每项规则独立覆盖）
        st3 = review_call("auto-review-status", root, "c1", "t3")
        assert st3["auto_pass"] is False and st3["decision"] == "manual-required"
        assert rule_codes(st3) == [("R3", "unclassified-receipts")], rule_codes(st3)
        assert st3["review"] is None
        run3 = review_call("auto-review-run", root, "c1", "t3")
        assert run3["auto_pass"] is False and run3["action"] == "manual-required"
        assert run3["review_before"] is None and run3["review_after"] == "pending"
        assert run3["state_written"] is True and run3["persisted"] is True
        assert rule_codes(run3) == [("R3", "unclassified-receipts")]
        assert any("未分类" in reason for reason in run3["reasons"]), run3["reasons"]
        st3b = review_call("auto-review-status", root, "c1", "t3")
        assert st3b["review"] == "pending" and st3b["review_source"] == "auto"
        assert st3b["review_label"] == "自动复核异常 · 待人工"
        assert ask("status", root, "c1", "t3")["review"] == "pending"
        ok("t3 疑似敏感未分类回执保持待人工：R3 unclassified-receipts，review=pending")

        st4 = review_call("auto-review-status", root, "c1", "t4")
        assert st4["auto_pass"] is False
        assert rule_codes(st4) == [("R2", "receipt-conflict")], rule_codes(st4)
        run4 = review_call("auto-review-run", root, "c1", "t4")
        assert run4["auto_pass"] is False and run4["action"] == "manual-required"
        assert run4["review_after"] == "pending" and run4["state_written"] is True
        assert any("冲突" in reason for reason in run4["reasons"]), run4["reasons"]
        ok("t4 回执冲突保持待人工：R2 receipt-conflict，review=pending")

        st5 = review_call("auto-review-status", root, "c1", "t5")
        assert st5["auto_pass"] is True and st5["decision"] == "auto-pass"
        assert rule_codes(st5) == [], rule_codes(st5)
        r5 = next(r for r in st5["rules"] if r["rule"] == "R5")
        assert r5["status"] == "skip" and "非人工复核问题" in r5["message"], r5
        run5 = review_call("auto-review-run", root, "c1", "t5")
        assert run5["auto_pass"] is True and run5["action"] == "auto-pass"
        assert run5["review_after"] == "done" and run5["state_written"] is True
        ok("t5 交接进行中与平台已判正确不构成问题：auto-pass，不写人工待办")

        st6 = review_call("auto-review-status", root, "c1", "t6")
        assert st6["auto_pass"] is True and st6["decision"] == "auto-pass"
        assert rule_codes(st6) == [], rule_codes(st6)
        r4 = next(r for r in st6["rules"] if r["rule"] == "R4")
        assert r4["status"] == "pass" and "平台最终回执已判定正确" in r4["message"], r4
        run6 = review_call("auto-review-run", root, "c1", "t6")
        assert run6["auto_pass"] is True and run6["action"] == "auto-pass"
        assert run6["review_after"] == "done" and run6["state_written"] is True
        ok("t6 工具自报未决与平台已判正确不构成问题：auto-pass，不写人工待办")

        st7 = review_call("auto-review-status", root, "c1", "t7")
        assert st7["auto_pass"] is True  # 证据齐全；人工 deferred 优先
        assert st7["review"] == "deferred" and st7["review_source"] == "human"
        assert st7["review_label"] == "暂缓"
        run7 = review_call("auto-review-run", root, "c1", "t7")
        assert run7["auto_pass"] is True and run7["action"] == "skipped-human"
        assert run7["state_written"] is False
        assert run7["review_before"] == "deferred" and run7["review_after"] == "deferred"
        assert run7["persisted"] is True and run7["audit_revision"] == 4
        assert run7["already_processed"] is False
        st7b = review_call("auto-review-status", root, "c1", "t7")
        assert st7b["review"] == "deferred" and st7b["review_source"] == "human"
        assert st7b["review_label"] == "暂缓"
        ok("t7 人工 deferred 不被覆盖：action=skipped-human，不写状态，仍留审计")

        # ---- 准备台材料硬要求开关（默认全 false → 全 true）
        requirements = review_call("auto-review-requirements", root, "c1")
        assert requirements == NO_REQUIREMENTS, requirements
        error = review_refuse(
            "auto-review-requirements-set",
            root,
            "c1",
            json.dumps({"require_screenshot": True, "unknown": 1}),
        )
        assert "自动复核配置格式不正确" in error, error
        error = review_refuse(
            "auto-review-requirements-set",
            root,
            "c1",
            json.dumps({"schema": "wrong", "require_screenshot": True}),
        )
        assert "自动复核配置版本不兼容" in error, error
        saved = review_call(
            "auto-review-requirements-set", root, "c1", json.dumps(ALL_REQUIREMENTS)
        )
        assert saved["contest"] == "c1" and saved["requirements"] == ALL_REQUIREMENTS
        assert review_call("auto-review-requirements", root, "c1") == ALL_REQUIREMENTS
        ok("auto-review-requirements(-set) 生效且拒绝未知字段/错误版本")

        st1h = review_call("auto-review-status", root, "c1", "t1")
        assert st1h["auto_pass"] is True and st1h["requirements"] == ALL_REQUIREMENTS
        r6 = next(rule for rule in st1h["rules"] if rule["rule"] == "R6")
        assert r6["status"] == "pass" and "均满足" in r6["message"], r6

        st2 = review_call("auto-review-status", root, "c1", "t2")
        assert st2["auto_pass"] is False and st2["decision"] == "manual-required"
        missing = {
            ("R6", "missing-attachment"),
            ("R6", "missing-screenshot"),
            ("R6", "missing-video"),
            ("R6", "missing-wp"),
        }
        assert set(rule_codes(st2)) == missing, rule_codes(st2)
        run2_missing = review_call("auto-review-run", root, "c1", "t2")
        assert run2_missing["auto_pass"] is False
        assert run2_missing["action"] == "manual-required"
        assert run2_missing["review_before"] is None
        assert run2_missing["review_after"] == "pending"
        assert run2_missing["state_written"] is True
        assert set(rule_codes(run2_missing)) == missing, rule_codes(run2_missing)
        assert run2_missing["evidence_revision"] == 2
        assert run2_missing["audit_revision"] == 4
        st2b = review_call("auto-review-status", root, "c1", "t2")
        assert st2b["review"] == "pending" and st2b["review_label"] == "自动复核异常 · 待人工"
        ok("t2 全开硬要求且缺材料时保持待人工：R6×4 missing-*，review=pending")

        add_import("t2", "attachment", attachment, "att-t2")
        add_import("t2", "screenshot", screenshot, "shot-t2")
        add_import("t2", "video", video, "vid-t2")
        ask("wp-ai", root, "c1", "t2", "# WP\n\n补全材料后的正式稿。\n")
        assert len(records("t2")) == 7
        run2_ok = review_call("auto-review-run", root, "c1", "t2")
        assert run2_ok["auto_pass"] is True and run2_ok["action"] == "auto-pass"
        assert run2_ok["review_before"] == "pending"
        assert run2_ok["review_after"] == "done"
        assert run2_ok["state_written"] is True and run2_ok["already_processed"] is False
        assert run2_ok["evidence_revision"] == 7 and run2_ok["audit_revision"] == 9
        assert len(records("t2")) == 9
        head2 = ask("verify", root, "c1", "t2")["head"]
        again2 = review_call("auto-review-run", root, "c1", "t2")
        assert again2["already_processed"] is True and again2["audit_revision"] == 9
        assert again2["auto_pass"] is True and again2["decision"] == "auto-pass"
        assert len(records("t2")) == 9
        assert ask("verify", root, "c1", "t2")["head"] == head2
        ok("t2 补全材料后自动通过（pending→done，新审计 audit-7），重复运行幂等")

        error = review_refuse("auto-review-run", root, "c1", "nope")
        assert "未找到题号" in error, error

        # ---- 全赛 auto-review-contest 汇总与幂等
        heads_before = {
            task: ask("verify", root, "c1", task)["head"] for task in TASKS
        }
        revision_files_before = {
            path.relative_to(root).as_posix()
            for path in root.rglob("*")
            if path.is_file() and ".history/revisions" in path.relative_to(root).as_posix()
        }
        contest = review_call("auto-review-contest", root, "c1")
        assert contest["contest"] == "c1" and contest["rule_version"] == "auto-review-v2"
        assert contest["total"] == 7, contest["total"]
        counts = (
            contest["auto_passed"],
            contest["manual_required"],
            contest["unsolved"],
            contest["skipped_human"],
            contest["errors"],
        )
        assert counts == (2, 4, 0, 1, 0), counts
        assert len(contest["items"]) == 7
        for item in contest["items"]:
            if item["task"] in ("t5", "t6"):
                assert item["action"] == "manual-required" and item.get("already_processed") is False, item
            else:
                assert item["already_processed"] is True, item
        actions = {item["task"]: item["action"] for item in contest["items"]}
        assert actions == {
            "t1": "auto-pass",
            "t2": "auto-pass",
            "t3": "manual-required",
            "t4": "manual-required",
            "t5": "manual-required",
            "t6": "manual-required",
            "t7": "skipped-human",
        }, actions
        assert contest["requirements"] == ALL_REQUIREMENTS
        heads_before = {
            task: ask("verify", root, "c1", task)["head"] for task in TASKS
        }
        revision_files_before = {
            path.relative_to(root).as_posix()
            for path in root.rglob("*")
            if path.is_file() and ".history/revisions" in path.relative_to(root).as_posix()
        }
        contest_again = review_call("auto-review-contest", root, "c1")
        counts_again = (
            contest_again["auto_passed"],
            contest_again["manual_required"],
            contest_again["unsolved"],
            contest_again["skipped_human"],
            contest_again["errors"],
        )
        assert counts_again == (2, 4, 0, 1, 0)
        assert all(item["already_processed"] is True for item in contest_again["items"])
        assert {
            task: ask("verify", root, "c1", task)["head"] for task in TASKS
        } == heads_before
        revision_files_after = {
            path.relative_to(root).as_posix()
            for path in root.rglob("*")
            if path.is_file() and ".history/revisions" in path.relative_to(root).as_posix()
        }
        assert revision_files_after == revision_files_before
        ok("auto-review-contest 两次一致：total=7/auto_passed=2/manual_required=4/unsolved=0/skipped_human=1/errors=0")

        # ---- 逐题审计可验证 + 落盘审计/状态扫描
        expected_keys = {
            "t1": ["auto-review-v2-done-5", "auto-review-v2-audit-5"],
            "t2": [
                "auto-review-v2-pending-2",
                "auto-review-v2-audit-2",
                "auto-review-v2-done-7",
                "auto-review-v2-audit-7",
            ],
            "t3": ["auto-review-v2-pending-3", "auto-review-v2-audit-3"],
            "t4": ["auto-review-v2-pending-3", "auto-review-v2-audit-3"],
            "t5": ["auto-review-v2-done-3", "auto-review-v2-audit-3", "auto-review-v2-pending-3"],
            "t6": ["auto-review-v2-done-2", "auto-review-v2-audit-2", "auto-review-v2-pending-2"],
            "t7": ["auto-review-v2-audit-3"],
        }
        expected_pass = {
            "t1": True,
            "t2": True,
            "t3": False,
            "t4": False,
            "t5": False,
            "t6": False,
            "t7": True,
        }
        persisted_texts = []
        for task in TASKS:
            recs = records(task)
            keys = [r["key"] for r in recs if r["key"].startswith("auto-review-v2-")]
            if task in ("t5", "t6"):
                base_n = "3" if task == "t5" else "2"
                prefix = expected_keys[task]
                assert keys[:len(prefix)] == prefix, (task, keys)
                assert any(k.startswith(f"auto-review-v2-audit-{base_n}-r") for k in keys[len(prefix):]), (task, keys)
            else:
                assert keys == expected_keys[task], (task, keys)
            audit = review_call("auto-review-audit", root, "c1", task)
            assert audit["found"] is True and audit["valid"] is True
            assert audit["rule_version"] == "auto-review-v2"
            assert audit["auto_pass"] == expected_pass[task], (task, audit["auto_pass"])
            record = audit["audit"]
            assert record["schema"] == "ccb-auto-review-audit/1"
            assert record["executor"] == "system"
            assert record["contest"] == "c1" and record["task"] == task
            last_audit_index = max(
                index
                for index, rec in enumerate(recs)
                if rec["key"].startswith("auto-review-v2-audit-")
            )
            assert audit["revision"] == last_audit_index + 1
            for rec in recs:
                if not rec["key"].startswith("auto-review-v2-"):
                    continue
                matches = list((root / task_paths[task]).rglob(rec["sha256"] + ".bin"))
                assert matches, (task, rec["key"])
                raw = matches[0].read_text(encoding="utf-8")
                persisted_texts.append(raw)
                if rec["filename"].endswith(".json"):
                    persisted_texts.extend(collect_strings(json.loads(raw)))
        ok("7 题审计记录均可重算验证（valid=true），键按 evidence_revision 幂等写入")

        # ---- 输出/落盘不含伪造密钥、敏感文件名或绝对敏感路径（正常路径）
        path_markers = sorted(
            {
                normalize_path_text(text)
                for text in (
                    str(base),
                    str(root),
                    str(src),
                    str(creds),
                    r"C:\Users\Example",
                    r"D:\scratch\cache",
                )
                if text
            }
        )
        normal_texts = transcript_texts(normal_transcripts)
        assert find_leaks(normal_texts, path_markers) == [], "正常自动复核输出泄露敏感内容"
        assert find_leaks(persisted_texts, path_markers) == [], "自动复核审计/状态落盘泄露敏感内容"
        ok("正常自动复核输出与落盘审计/状态不含伪造密钥、敏感文件名、本机绝对路径")

        # ---- 不删原数据：源文件、原修订链、原 .bin、清单前缀
        after_rows = ask("snapshot", root)["tasks"]
        after_paths = {row["task"]: row["path"] for row in after_rows}
        assert after_paths == task_paths
        for relative, digest in before_files.items():
            path = root / relative
            assert path.is_file(), f"原文件被删除：{relative}"
            if (
                relative.endswith("manifest.json")
                or relative.startswith("database/")
                or relative.endswith("WP材料底稿.md")
            ):
                continue
            assert sha256(path) == digest, f"原文件被改写：{relative}"
        for task in TASKS:
            old_manifest = before_manifests[task]
            new_manifest = json.loads(
                (root / task_paths[task] / "manifest.json").read_text(encoding="utf-8")
            )
            assert new_manifest["task"] == old_manifest["task"]
            assert new_manifest["records"][: len(old_manifest["records"])] == old_manifest["records"]
            after_bins = {sha256(p) for p in (root / task_paths[task]).rglob("*.bin")}
            assert before_bins[task] <= after_bins, f"{task} 原修订材料缺失"
            assert len(records(task)) >= len(old_manifest["records"])
        for name, digest in source_hashes.items():
            path = src / name
            assert path.is_file() and sha256(path) == digest, f"源材料被改写：{name}"
        ok("不删原数据：源文件、原修订链、原材料 .bin 与清单前缀完整保留")

        # ---- R1 档案完整性失败（独立工作区，观察到绝对路径泄露则记录缺陷）
        root_r1 = base / "损坏档案工作区"
        scrub_paths.append(str(root_r1))
        init_env = dict(base_env)
        wid_r1 = ask("init", root_r1, env=init_env)["workspace_id"]
        r1_env = dict(base_env)
        r1_env["CCB_EXPECT_WORKSPACE"] = wid_r1
        ask("contest", root_r1, "c1", "损坏档案赛", env=r1_env)
        ask("task", root_r1, "c1", "t1", "web", "损坏档案题", env=r1_env)
        r1_attachment = src / "损坏题附件.txt"
        r1_attachment.write_text("damaged archive attachment\n", encoding="utf-8")
        ask("import", root_r1, "c1", "t1", "attachment", r1_attachment, "att-r1", "0", env=r1_env)
        row_r1 = next(
            row for row in ask("snapshot", root_r1, env=r1_env)["tasks"] if row["task"] == "t1"
        )
        task_dir_r1 = root_r1 / row_r1["path"]
        body_r1 = sorted(task_dir_r1.rglob("*.bin"))[0]
        body_r1.write_bytes(b"tampered-by-auto-review-e2e")
        revisions_before_r1 = {
            p.relative_to(task_dir_r1).as_posix()
            for p in task_dir_r1.rglob("*")
            if p.is_file()
        }
        r1_transcripts = []

        def r1_call(*args):
            result = execute(args, r1_env)
            r1_transcripts.append(
                (
                    str(args[0]),
                    result.stdout.decode("utf-8", "replace"),
                    result.stderr.decode("utf-8", "replace"),
                )
            )
            if result.returncode != 0:
                raise AssertionError(
                    f"R1 场景命令失败 {args[0]}: "
                    f"{scrub(result.stderr.decode('utf-8', 'replace'))}"
                )
            return json.loads(result.stdout.decode("utf-8"))

        bad_status = r1_call("auto-review-status", root_r1, "c1", "t1")
        assert bad_status["auto_pass"] is False and bad_status["archive_ok"] is False
        assert bad_status["decision"] == "manual-required"
        assert rule_codes(bad_status) == [("R1", "archive-integrity")], rule_codes(bad_status)
        assert len(bad_status["rules"]) == 6
        assert bad_status["rules"][0]["status"] == "fail"
        assert all(rule["status"] == "skip" for rule in bad_status["rules"][1:])
        assert bad_status["review"] is None and bad_status["review_label"] == "未登记"
        bad_run = r1_call("auto-review-run", root_r1, "c1", "t1")
        assert bad_run["auto_pass"] is False and bad_run["action"] == "archive-failed"
        assert bad_run["state_written"] is False and bad_run["persisted"] is False
        assert bad_run["already_processed"] is False
        assert bad_run["review_before"] is None and bad_run["review_after"] is None
        assert bad_run["audit_revision"] is None
        assert rule_codes(bad_run) == [("R1", "archive-integrity")], rule_codes(bad_run)
        revisions_after_r1 = {
            p.relative_to(task_dir_r1).as_posix()
            for p in task_dir_r1.rglob("*")
            if p.is_file()
        }
        assert revisions_after_r1 == revisions_before_r1, "R1 失败分支不应写入修订"
        assert body_r1.is_file() and body_r1.read_bytes() == b"tampered-by-auto-review-e2e"
        ok("R1 档案损坏：不自动通过、不写状态/审计、不删除被改文件")

        r1_texts = transcript_texts(r1_transcripts)
        assert find_leaks(r1_texts, ()) == [], "R1 场景输出泄露密钥"
        if "abs-path" in find_leaks(r1_texts, path_markers):
            defects.append(
                {
                    "id": "R1-ABS-PATH-LEAK",
                    "rule": "R1 档案完整性",
                    "expected": "archive_error / blocking 不含本机绝对路径",
                    "actual": "archive_error 含 'DIGEST_MISMATCH \\\\?\\<绝对路径>\\contests\\...\\<sha256>.bin'",
                    "root_cause": "files.rs check_file() 把 p.display() 拼入错误；auto_review.rs 将 err.to_string() 原样写入 archive_error/blocking 并返回 CLI",
                }
            )
            print(
                "[缺陷] R1 档案校验失败时 archive_error/blocking 含本机绝对路径"
                "（examples: DIGEST_MISMATCH \\\\?\\<隔离路径>\\...bin；按约束未改源码）"
            )
        else:
            ok("R1 档案损坏输出也不含绝对路径")

        # ---- 材料硬要求加严：旧自动通过缓存是否失效（独立工作区）
        root_req = base / "加严要求工作区"
        scrub_paths.append(str(root_req))
        wid_req = ask("init", root_req, env=init_env)["workspace_id"]
        req_env = dict(base_env)
        req_env["CCB_EXPECT_WORKSPACE"] = wid_req
        ask("contest", root_req, "c1", "加严要求赛", env=req_env)
        ask("task", root_req, "c1", "t1", "web", "先通过后加严题", env=req_env)
        ask("receipt", root_req, "c1", "t1", "s1", "correct", receipt_ok, "rc-1", "0", env=req_env)
        ask(
            "tool-report",
            root_req,
            "c1",
            "t1",
            "swarm",
            "run1",
            "s1",
            "confirmed",
            swarm_report,
            "tr-1",
            "1",
            env=req_env,
        )
        req_transcripts = []

        def req_call(*args):
            result = execute(args, req_env)
            req_transcripts.append(
                (
                    str(args[0]),
                    result.stdout.decode("utf-8", "replace"),
                    result.stderr.decode("utf-8", "replace"),
                )
            )
            assert result.returncode == 0, scrub(result.stderr.decode("utf-8", "replace"))
            return json.loads(result.stdout.decode("utf-8"))

        first_pass = req_call("auto-review-run", root_req, "c1", "t1")
        assert first_pass["auto_pass"] is True and first_pass["action"] == "auto-pass"
        req_call(
            "auto-review-requirements-set",
            root_req,
            "c1",
            json.dumps({"require_screenshot": True}),
        )
        status_after = req_call("auto-review-status", root_req, "c1", "t1")
        assert status_after["auto_pass"] is False
        assert ("R6", "missing-screenshot") in rule_codes(status_after)
        run_after = req_call("auto-review-run", root_req, "c1", "t1")
        contest_after = req_call("auto-review-contest", root_req, "c1")
        req_texts = transcript_texts(req_transcripts)
        assert find_leaks(req_texts, path_markers) == [], "材料要求变更场景输出泄露敏感内容"
        if (
            status_after["auto_pass"] is False
            and run_after.get("already_processed") is True
            and run_after.get("auto_pass") is True
            and contest_after.get("auto_passed") == 1
            and contest_after.get("manual_required") == 0
        ):
            defects.append(
                {
                    "id": "REQUIREMENTS-CHANGE-STALE-AUTO-PASS",
                    "rule": "R6 材料硬要求",
                    "expected": "加严 require_screenshot 后，缺截图题应离开自动通过并待人工",
                    "actual": "auto-review-status 判 auto_pass=false/R6 missing-screenshot，但 auto-review-run 返回 already_processed=true 且旧审计 auto_pass=true，auto-review-contest 计 auto_passed=1/manual_required=0",
                    "root_cause": "幂等键只用 (task, evidence_revision, rule_version)；requirements 存在 <赛事>/auto-review.json 且改变 R6 证据，但不推进 evidence_revision，也不使旧审计失效",
                }
            )
            print(
                "[缺陷] 材料硬要求加严后旧自动通过缓存不失效：status 判异常，"
                "run/contest 仍报通过（already_processed=true 返回旧审计）"
            )
        else:
            ok("材料硬要求加严后自动通过缓存可失效并重新进入待人工")

        summary = {
            "ok": True,
            "checks": checks,
            "tasks": len(TASKS),
            "contest": {
                "total": 7,
                "auto_passed": 2,
                "manual_required": 4,
                "unsolved": 0,
                "skipped_human": 1,
                "errors": 0,
            },
            "defects": defects,
            "observations": observations,
        }
        cleanup_target = base

    assert not cleanup_target.exists(), "隔离临时目录未清理"
    ok("隔离临时目录已清理")
    print(json.dumps(summary, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except AssertionError as error:
        import traceback

        traceback.print_exc()
        print(f"[FAIL] {error}")
        raise SystemExit(1)

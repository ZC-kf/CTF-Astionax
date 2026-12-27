"""End-to-end check: swarm-unresolved → handoff prompt → bridge dir → solver result → platform submit.

Runs against a localhost mock CTFd (tools/mock_ctfd.py) and a temporary archive workspace.
No real contest platform, account or token is used.
Usage: python tools/check_handoff.py target/release
"""
import json
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
import socket
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

if not __debug__:
    raise RuntimeError("Enable assertions")
folder = Path(sys.argv[1]).resolve(strict=True)
cli = folder / "ccb-archive-cli.exe"
host = folder / "ccb-archive-host.exe"
mock = Path(__file__).resolve().parent / "mock_ctfd.py"
TOKEN = "ctfd-token-local-123456"
FLAG1 = "flag{local-handoff-0001}"
FLAG2 = "flag{local-handoff-0002}"
FLAG3 = "flag{local-handoff-0003}"
FLAG6 = "flag{local-handoff-0006}"
TITLES = ["签到题一", "错题二", "换令牌题", "缺字段题", "自动值守题"]
FLAGS = [FLAG1, FLAG2, FLAG3, FLAG3, FLAG6]


def ask(*args, env=None):
    out = subprocess.run(
        [str(a) for a in args],
        capture_output=True,
        timeout=60,
        env=env,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    if out.returncode != 0:
        raise RuntimeError(out.stderr.decode("utf-8", "replace").strip() or f"exit {out.returncode}")
    return json.loads(out.stdout)


def fails(*args, env=None):
    try:
        ask(*args, env=env)
    except RuntimeError as error:
        text = str(error)
        try:
            return json.loads(text).get("error", text)
        except ValueError:
            return text
    raise AssertionError("expected failure: %r" % (args,))


with tempfile.TemporaryDirectory(prefix="ccb-handoff-") as name:
    tmp = Path(name)
    root = tmp / "交接 档案"
    bridge = tmp / "btfly-bridge"
    cred = tmp / "creds"
    source = tmp / "题面.txt"
    source.write_text("题目：把给出的口令原样写成 flag。\n", encoding="utf-8")
    report = tmp / "蜂群自报未解.txt"
    report.write_text("五路解题全部耗尽预算，自报未解决。\n", encoding="utf-8")
    env = dict(os.environ, CCB_CREDENTIAL_DIR=str(cred))
    env.pop("CCB_HANDOFF_TICK_MS", None)

    server = subprocess.Popen(
        [sys.executable, str(mock), "--token", TOKEN]
        + [x for i, (t, f) in enumerate(zip(TITLES, FLAGS), 1) for x in ("--challenge", f"{i}|{t}|{f}")],
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    try:
        line = server.stdout.readline().decode("ascii").split()
        assert line[0] == "PORT", line
        platform = f"http://127.0.0.1:{line[1]}"

        def attempts():
            with urllib.request.urlopen(platform + "/__state", timeout=10) as reply:
                return json.load(reply)["attempts"]

        wid = ask(cli, "init", root)["workspace_id"]
        ask(cli, "contest", root, "c1", "交接测试赛")

        # ---- t1: swarm unresolved → prompt → dispatch → result → submit(correct)
        ask(cli, "task", root, "c1", "t1", "web", TITLES[0])
        ask(cli, "import", root, "c1", "t1", "attachment", source, "att-t1", "0")
        ask(cli, "tool-report", root, "c1", "t1", "swarm", "run1", "stage1", "unresolved", report, "tr-t1", "1")
        configured = ask(cli, "handoff-config", root, "c1", bridge, platform, "false", "cfg-1", "0", env=env)
        assert configured["revision"] == 1
        assert ask(cli, "handoff-token", root, "c1", TOKEN, env=env)["saved"] is True
        created = ask(cli, "handoff-create", root, "c1", "t1", "swarm-unresolved", "hc-t1", "2", env=env)
        assert created["revision"] == 3
        assert created["annotation"] == {"kind": "handoff", "id": "h0001", "reason": "swarm-unresolved"}
        same = ask(cli, "handoff-create", root, "c1", "t1", "swarm-unresolved", "hc-t1", "2", env=env)
        assert same["revision"] == 3 and same["sha256"] == created["sha256"]

        def row(task, snapshot=None):
            snapshot = snapshot or ask(cli, "snapshot", root)
            return next(t for t in snapshot["tasks"] if t["contest"] == "c1" and t["task"] == task)

        first = row("t1")
        assert first["handoff"]["state"] == "queued" and first["handoff"]["id"] == "h0001"
        view = ask(cli, "handoff-view", root, "c1", "t1", env=env)
        assert "签到题一" in view["prompt"] and "h0001" in view["prompt"]
        assert "c1-t1-h0001.json" in view["prompt"] and view["config"]["auto"] is False
        assert view["has_token"] is True and "result" not in view
        assert "只有已投递的交接单可以收取回传" in fails(cli, "handoff-collect", root, "c1", "t1", "hr-early", "3", env=env)

        dispatched = ask(cli, "handoff-dispatch", root, "c1", "t1", "hd-t1", "3", env=env)
        assert dispatched["revision"] == 4 and dispatched["annotation"]["kind"] == "handoff-dispatch"
        inbox = bridge / "inbox" / "c1" / "t1" / "h0001"
        assert (inbox / "READY").is_file() and (inbox / "prompt.md").is_file()
        manifest = json.loads((inbox / "handoff.json").read_text(encoding="utf-8"))
        assert manifest["handoff"] == "h0001"
        assert manifest["prompt_sha256"] == hashlib.sha256((inbox / "prompt.md").read_bytes()).hexdigest()
        assert (inbox / "prompt.md").read_text(encoding="utf-8") == view["prompt"]
        assert len(manifest["files"]) == 1 and manifest["files"][0]["filename"] == "题面.txt"
        copied = sorted((inbox / "files").iterdir())
        assert len(copied) == 1 and copied[0].read_bytes() == source.read_bytes()
        assert manifest["outbox"].endswith("c1-t1-h0001.json")
        assert row("t1")["handoff"]["state"] == "dispatched"
        assert "只有待投递的交接单可以投递" in fails(cli, "handoff-dispatch", root, "c1", "t1", "hd-t1-again", "4", env=env)

        outbox = bridge / "outbox" / "c1-t1-h0001.json"
        outbox.write_text(
            json.dumps(
                {
                    "handoff": "h0001",
                    "contest": "c1",
                    "task": "t1",
                    "status": "solved",
                    "flag": FLAG1,
                    "data": "按题面口令得到 flag",
                    "solver": "CTF-BTFLy",
                },
                ensure_ascii=False,
            ),
            encoding="utf-8",
        )
        collected = ask(cli, "handoff-collect", root, "c1", "t1", "hr-t1", "4", env=env)
        assert collected["revision"] == 5
        assert collected["annotation"] == {"kind": "btfly-result", "id": "h0001", "status": "solved", "flag": FLAG1}
        returned = row("t1")["handoff"]
        assert returned["state"] == "returned" and returned["status"] == "solved" and returned["flag"] == FLAG1
        submitted = ask(cli, "handoff-submit", root, "c1", "t1", "-", "hs-t1", "5", env=env)
        assert submitted["revision"] == 6
        assert submitted["annotation"] == {
            "kind": "receipt",
            "stage": "platform-h0001",
            "outcome": "correct",
            "origin": "platform-api",
            "handoff": "h0001",
            "official_ms": submitted["annotation"]["official_ms"],
        }
        done = row("t1")
        assert done["handoff"]["state"] == "submitted" and done["handoff"]["outcome"] == "correct"
        assert "platform-h0001 / 本次正确" in done["receipt_label"] and done["needs_receipt_review"] is False
        assert attempts() == [{"challenge_id": 1, "status": "correct"}]
        verified = ask(cli, "verify", root, "c1", "t1")
        assert len(verified["records"]) == 6

        # ---- t2: wrong flag → receipt records incorrect
        ask(cli, "task", root, "c1", "t2", "pwn", TITLES[1])
        ask(cli, "tool-report", root, "c1", "t2", "swarm", "run2", "stage1", "unresolved", report, "tr-t2", "0")
        ask(cli, "handoff-create", root, "c1", "t2", "swarm-unresolved", "hc-t2", "1", env=env)
        ask(cli, "handoff-dispatch", root, "c1", "t2", "hd-t2", "2", env=env)
        (bridge / "outbox" / "c1-t2-h0001.json").write_text(
            json.dumps({"handoff": "h0001", "status": "solved", "flag": "flag{wrong-guess}"}), encoding="utf-8"
        )
        ask(cli, "handoff-collect", root, "c1", "t2", "hr-t2", "3", env=env)
        ask(cli, "handoff-submit", root, "c1", "t2", "-", "hs-t2", "4", env=env)
        second = row("t2")
        assert second["handoff"]["outcome"] == "incorrect" and "platform-h0001 / 本次错误" in second["receipt_label"]
        assert attempts()[-1] == {"challenge_id": 2, "status": "incorrect"}

        # ---- t3: wrong token rejected, saved token then succeeds
        ask(cli, "task", root, "c1", "t3", "crypto", TITLES[2])
        ask(cli, "handoff-create", root, "c1", "t3", "manual", "hc-t3", "0", env=env)
        ask(cli, "handoff-dispatch", root, "c1", "t3", "hd-t3", "1", env=env)
        (bridge / "outbox" / "c1-t3-h0001.json").write_text(
            json.dumps({"handoff": "h0001", "status": "solved", "flag": FLAG3}), encoding="utf-8"
        )
        ask(cli, "handoff-collect", root, "c1", "t3", "hr-t3", "2", env=env)
        refused = fails(cli, "handoff-submit", root, "c1", "t3", "bad-token-value", "hs-t3-bad", "3", env=env)
        assert "HTTP 403" in refused
        assert row("t3")["handoff"]["state"] == "returned"
        ask(cli, "handoff-submit", root, "c1", "t3", "-", "hs-t3", "3", env=env)
        assert row("t3")["handoff"]["outcome"] == "correct"
        assert attempts()[-1] == {"challenge_id": 3, "status": "correct"}

        # ---- t4: malformed results are rejected without touching the chain
        ask(cli, "task", root, "c1", "t4", "misc", TITLES[3])
        ask(cli, "handoff-create", root, "c1", "t4", "manual", "hc-t4", "0", env=env)
        ask(cli, "handoff-dispatch", root, "c1", "t4", "hd-t4", "1", env=env)
        bad = bridge / "outbox" / "c1-t4-h0001.json"
        bad.write_text(json.dumps({"handoff": "h0001", "status": "solved"}), encoding="utf-8")
        assert "solved 必须带 flag" in fails(cli, "handoff-collect", root, "c1", "t4", "hr-t4-a", "2", env=env)
        bad.write_text(json.dumps({"handoff": "h0099", "status": "solved", "flag": FLAG3}), encoding="utf-8")
        assert "交接单编号" in fails(cli, "handoff-collect", root, "c1", "t4", "hr-t4-b", "2", env=env)
        bad.write_text(json.dumps({"handoff": "h0001", "status": "unsolved", "flag": FLAG3}), encoding="utf-8")
        assert "其它状态不能带 flag" in fails(cli, "handoff-collect", root, "c1", "t4", "hr-t4-c", "2", env=env)
        bad.write_text(json.dumps({"handoff": "h0001", "status": "unsolved", "data": "做不出来"}), encoding="utf-8")
        ask(cli, "handoff-collect", root, "c1", "t4", "hr-t4", "2", env=env)
        assert row("t4")["handoff"]["status"] == "unsolved"
        assert "不是「已解出」" in fails(cli, "handoff-submit", root, "c1", "t4", "-", "hs-t4", "3", env=env)

        # ---- t5: cancel and restart with a new id; active handoff blocks a second create
        ask(cli, "task", root, "c1", "t5", "reverse", "取消重来题")
        ask(cli, "handoff-create", root, "c1", "t5", "manual", "hc-t5-1", "0", env=env)
        ask(cli, "handoff-cancel", root, "c1", "t5", "换人重来", "hx-t5-1", "1", env=env)
        assert row("t5")["handoff"]["state"] == "cancelled"
        again = ask(cli, "handoff-create", root, "c1", "t5", "manual", "hc-t5-2", "2", env=env)
        assert again["annotation"]["id"] == "h0002"
        assert "已有进行中的交接单 h0002" in fails(cli, "handoff-create", root, "c1", "t5", "manual", "hc-t5-3", "3", env=env)
        ask(cli, "handoff-cancel", root, "c1", "t5", "收尾", "hx-t5-2", "3", env=env)
        assert "只有待投递的交接单可以投递" in fails(cli, "handoff-dispatch", root, "c1", "t5", "hd-t5", "4", env=env)

        # ---- t6: automatic tick inside the local host finishes the whole chain
        ask(cli, "task", root, "c1", "t6", "misc", TITLES[4])
        ask(cli, "import", root, "c1", "t6", "attachment", source, "att-t6", "0")
        ask(cli, "tool-report", root, "c1", "t6", "swarm", "run6", "stage1", "unresolved", report, "tr-t6", "1")
        ask(cli, "handoff-config", root, "c1", bridge, platform, "true", "cfg-2", "1", env=env)
        (bridge / "outbox" / "c1-t6-h0001.json").write_text(
            json.dumps({"handoff": "h0001", "contest": "c1", "task": "t6", "status": "solved", "flag": FLAG6}),
            encoding="utf-8",
        )
        before = len(attempts())
        hostenv = dict(env, CCB_HANDOFF_TICK_MS="250")
        daemon = subprocess.Popen(
            [str(host), "serve", str(root), wid],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=hostenv,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        try:
            deadline = time.monotonic() + 30
            state = None
            while time.monotonic() < deadline:
                try:
                    state = ask(host, "request", wid, "snapshot", env=hostenv)
                except RuntimeError:
                    time.sleep(0.1)
                    continue
                t6 = row("t6", state)["handoff"]
                if t6 and t6.get("state") == "submitted":
                    break
                time.sleep(0.15)
            assert state is not None and row("t6", state)["handoff"]["outcome"] == "correct", "自动值守未在 30 秒内完成"
            tick = state["handoff_tick"]["last"]["results"]
            steps = [(a["step"], a["ok"]) for c in tick if c["contest"] == "c1" for a in c["actions"] if a.get("task") == "t6"]
            assert steps == [("create", True), ("dispatch", True), ("collect", True), ("submit", True)], steps
            assert len(attempts()) == before + 1 and attempts()[-1] == {"challenge_id": 5, "status": "correct"}
            view6 = ask(host, "request", wid, "handoff-view", "c1", "t6", env=hostenv)
            assert view6["config"]["auto"] is True and "蜂群自报未解决" in view6["prompt"]
            assert len(view6["handoffs"]) == 1
            ask(host, "request", wid, "shutdown", env=hostenv)
            daemon.wait(timeout=15)
        finally:
            if daemon.poll() is None:
                daemon.kill()

        # ---- t7: network error during submit -> outcome unknown, not a flag error
        # mock 只给出题列表（定位题目成功），但提交 attempt 时直接断开连接制造网络错误。
        class FlakyHandler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *rest):
                pass

            def do_GET(self):
                body = json.dumps({"success": True, "data": [{"id": 9, "name": "网络异常题", "category": "misc", "value": 100}]}, ensure_ascii=False).encode("utf-8")
                if self.path.split("?")[0] != "/api/v1/challenges":
                    body = json.dumps({"success": False, "errors": ["not found"]}).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                self.close_connection = True
                try:
                    self.connection.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

        flaky = ThreadingHTTPServer(("127.0.0.1", 0), FlakyHandler)
        threading.Thread(target=flaky.serve_forever, daemon=True).start()
        try:
            ask(cli, "task", root, "c1", "t7", "misc", "网络异常题")
            ask(cli, "tool-report", root, "c1", "t7", "swarm", "run7", "stage1", "unresolved", report, "tr-t7", "0")
            ask(cli, "handoff-config", root, "c1", bridge, f"http://127.0.0.1:{flaky.server_address[1]}", "false", "cfg-3", "2", env=env)
            ask(cli, "handoff-create", root, "c1", "t7", "swarm-unresolved", "hc-t7", "1", env=env)
            ask(cli, "handoff-dispatch", root, "c1", "t7", "hd-t7", "2", env=env)
            (bridge / "outbox" / "c1-t7-h0001.json").write_text(
                json.dumps({"handoff": "h0001", "contest": "c1", "task": "t7", "status": "solved", "flag": "flag{local-handoff-0007}"}),
                encoding="utf-8",
            )
            ask(cli, "handoff-collect", root, "c1", "t7", "hr-t7", "3", env=env)
            before = len(attempts())
            unknown = ask(cli, "handoff-submit", root, "c1", "t7", "-", "hs-t7", "4", env=env)
            assert unknown["annotation"]["outcome"] == "unknown", unknown
            t7 = row("t7")["handoff"]
            assert t7["state"] == "submitted" and t7["outcome"] == "unknown", t7
            assert len(attempts()) == before, "网络错误时不应误报为平台已收到提交"
            assert "未知" in row("t7")["receipt_label"], row("t7")["receipt_label"]
        finally:
            flaky.shutdown()
            flaky.server_close()

        assert ask(cli, "rebuild", root)["rebuilt_tasks"] == 7
        for task in ("t1", "t2", "t3", "t4"):
            assert ask(cli, "verify", root, "c1", task)["records"]
        summary = {
            "tasks": 7,
            "attempts": attempts(),
            "handoff_t1": row("t1")["handoff"],
            "receipt_label_t1": row("t1")["receipt_label"],
            "handoff_t6": row("t6")["handoff"],
            "prompt_bytes": len(view["prompt"].encode("utf-8")),
        }
        print(json.dumps(summary, ensure_ascii=False))
    finally:
        if server.poll() is None:
            server.kill()
            server.wait(timeout=5)

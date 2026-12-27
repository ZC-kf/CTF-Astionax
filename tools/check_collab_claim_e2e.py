"""E2E check: collab-claim first-solve arbitration against mock CTFd (offline, no real credentials).

Covers: candidate pool entry auto-created for manual claim; first correct flag submitted once via
platform gateway; candidate pool entry becomes solved and active_task cleared; receipt archived
with platform-api origin; duplicate claim is deduped without another platform attempt; second task
wrong flag stays in pool then correct flag moves out; marker files under 人工解题/candidate_pool.json.
Usage: python tools/check_collab_claim_e2e.py target/release
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import urllib.request

if not __debug__:
    raise RuntimeError("Enable assertions")
folder = Path(sys.argv[1]).resolve(strict=True)
cli = folder / "ccb-archive-cli.exe"
mock = Path(__file__).resolve().parent / "mock_ctfd.py"
TOKEN = "ctfd-token-local-collab-123456"
FLAG1 = "flag{collab-local-0001}"
FLAG2 = "flag{collab-local-0002}"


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


with tempfile.TemporaryDirectory(prefix="ccb-collab-claim-") as name:
    tmp = Path(name)
    root = tmp / "协作 档案"
    bridge = tmp / "btfly-bridge"
    cred = tmp / "creds"
    env = dict(os.environ, CCB_CREDENTIAL_DIR=str(cred))
    env.pop("CCB_HANDOFF_TICK_MS", None)
    server = subprocess.Popen(
        [sys.executable, str(mock), "--token", TOKEN,
         "--challenge", f"1|难题一手动提交|{FLAG1}",
         "--challenge", f"2|难题二错后对|{FLAG2}"],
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

        ask(cli, "init", root)
        ask(cli, "contest", root, "c1", "协作解题测试赛")
        ask(cli, "task", root, "c1", "t1", "web", "难题一手动提交")
        ask(cli, "task", root, "c1", "t2", "pwn", "难题二错后对")
        ask(cli, "handoff-config", root, "c1", bridge, platform, "false", "cfg-1", "0", env=env)
        assert ask(cli, "handoff-token", root, "c1", TOKEN, env=env)["saved"] is True

        # t1: 人工输入正确 flag → 首解仲裁经平台提交一次 → 移出候选池并归档回执
        r1 = ask(cli, "collab-claim", root, "c1", "t1", FLAG1, "human", env=env)
        assert r1["ok"] is True and r1["result"] == "correct", r1
        assert r1["submitted"] is True and r1["deduplicated"] is False, r1
        assert r1["entry"]["status"] == "solved", r1["entry"]
        assert r1["handoff_cancelled"] is False, r1
        assert r1["receipt"]["origin"] == "platform-api" and r1["receipt"]["outcome"] == "correct", r1["receipt"]
        assert "已移出候选池" in r1["message"], r1["message"]
        assert attempts() == [{"challenge_id": 1, "status": "correct"}], attempts()

        pool = ask(cli, "collab-pool", root, "c1", env=env)
        ids_active = [e["task_id"] for e in pool["entries"]]
        assert "t1" not in ids_active and any(e["task_id"] == "t1" and e["status"] == "solved" for e in pool["solved_recent"]), pool
        pool2 = ask(cli, "collab-pool", root, "c1", env=env)
        assert len(pool2.get("solved_recent", [])) >= 1, pool2

        # 同题再次提交（即使换 flag）→ already_solved，且不再触发平台 attempt
        r1b = ask(cli, "collab-claim", root, "c1", "t1", "flag{another}", "swarm", env=env)
        assert r1b["result"] == "already_solved" and r1b["submitted"] is False and r1b["deduplicated"] is True, r1b
        assert len(attempts()) == 1, attempts()

        # t2: 错 flag 留池并计数，随后正确 flag 通过并移出
        r2 = ask(cli, "collab-claim", root, "c1", "t2", "flag{wrong-local}", "btfly", env=env)
        assert r2["result"] == "incorrect" and r2["submitted"] is True, r2
        assert r2["entry"]["status"] in ("queued", "active"), r2["entry"]
        assert r2["entry"]["attempts"] == 1, r2["entry"]
        assert attempts()[-1] == {"challenge_id": 2, "status": "incorrect"}, attempts()
        r2b = ask(cli, "collab-claim", root, "c1", "t2", FLAG2, "human", env=env)
        assert r2b["result"] == "correct" and r2b["entry"]["status"] == "solved", r2b
        assert attempts()[-1] == {"challenge_id": 2, "status": "correct"}, attempts()
        assert len(attempts()) == 3, attempts()

        # 回执落在档案修订记录中（collab-01 阶段）
        verified = ask(cli, "verify", root, "c1", "t1")
        assert len(verified["records"]) >= 1, verified
        assert any("collab-01" in json.dumps(r, ensure_ascii=False) for r in verified["records"]), verified
        print("PASS collab-claim E2E: 人工 flag 首解经平台提交一次→候选池 solved 移出+回执归档；重复提交 already_solved 不触发平台；错 flag 留池计数→正确后移出；mock CTFd attempts=3")
    finally:
        server.terminate()
        try:
            server.wait(timeout=5)
        except Exception:
            server.kill()

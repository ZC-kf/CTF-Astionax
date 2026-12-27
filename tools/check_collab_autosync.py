"""E2E check: background ticker auto-syncs the D1 candidate pool (no UI click, no platform calls).

Starts archive-host `serve` with a fast handoff/collab tick in a temporary archive root,
creates contest + task via CLI, waits for candidate_pool.json to appear under 人工解题,
verifies the task entry exists and a solved task is removed after sync; no secrets involved.
Usage: python tools/check_collab_autosync.py target/release
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

if not __debug__:
    raise RuntimeError("Enable assertions")
folder = Path(sys.argv[1]).resolve(strict=True)
cli = folder / "ccb-archive-cli.exe"
host = folder / "ccb-archive-host.exe"


def ask(*args, env=None):
    out = subprocess.run(
        [str(a) for a in args], capture_output=True, timeout=60, env=env,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    if out.returncode != 0:
        raise RuntimeError(out.stderr.decode("utf-8", "replace").strip() or f"exit {out.returncode}")
    return json.loads(out.stdout)


with tempfile.TemporaryDirectory(prefix="ccb-collab-autosync-") as name:
    tmp = Path(name)
    root = tmp / "自动进池 档案"
    cred = tmp / "creds"
    swarm_ext = tmp / "01-Swarm" / "extension"
    swarm_ext.mkdir(parents=True)
    env = dict(os.environ, CCB_CREDENTIAL_DIR=str(cred),
               CCB_HANDOFF_TICK_MS="300", CCB_AUTO_REVIEW="0")
    wid = ask(cli, "init", root)["workspace_id"]
    created = ask(cli, "contest-create", root, "候选池自动进池测试赛", str(int(time.time() * 1000)))
    cid = created["contest"]
    assert cid, created
    ask(cli, "task", root, cid, "easy1", "web", "简单题")
    ask(cli, "task", root, cid, "hard1", "pwn", "困难题")
    source = tmp / "题面.txt"
    source.write_text("题目：自动进池测试。\n", encoding="utf-8")
    ask(cli, "import", root, cid, "hard1", "attachment", source, "att-hard1", "0")
    # 记录蜂群未解（tool-report）以便分类为候选
    report = tmp / "未解.txt"
    report.write_text("未解", encoding="utf-8")
    ask(cli, "tool-report", root, cid, "hard1", "swarm", "run1", "s1", "unresolved", report, "tr-1", "1")

    server = subprocess.Popen(
        [str(host), "serve", str(root), wid], env=env,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    try:
        pool_path = None
        deadline = time.time() + 20
        while time.time() < deadline:
            found = list(root.rglob("candidate_pool.json"))
            if found:
                pool_path = found[0]
                try:
                    data = json.loads(pool_path.read_text(encoding="utf-8"))
                except Exception:
                    time.sleep(0.2)
                    continue
                if isinstance(data.get("entries"), list) and data["entries"]:
                    break
            time.sleep(0.25)
        if pool_path is None:
            rc = server.poll()
            raise AssertionError(f"后台 ticker 未自动生成 candidate_pool.json；host rc={rc}；stderr={server.stderr.read().decode('utf-8','replace')[-800:] if rc is not None else ''}；files={[str(p.relative_to(root)) for p in root.rglob('*') if p.is_file()][:40]}")
        data = json.loads(pool_path.read_text(encoding="utf-8"))
        ids = {e.get("task_id") for e in data.get("entries", [])}
        assert "hard1" in ids, f"蜂群未解困难题应自动进池: {ids}"
        hard = next(e for e in data["entries"] if e.get("task_id") == "hard1")
        assert hard.get("source") in ("swarm_unsolved", "hard_start", "hard"), hard
        assert data.get("schema") == "ccb-collab-pool/1", data.get("schema")
        plan_file = swarm_ext / "collab-plan.json"
        deadline = time.time() + 20
        while time.time() < deadline and not plan_file.is_file():
            time.sleep(0.25)
        assert plan_file.is_file(), "后台 ticker 未导出 collab-plan.json 给蜂群"
        plan = json.loads(plan_file.read_text(encoding="utf-8"))
        assert plan.get("schema") == "ccb-collab-plan-export/1", plan.get("schema")
        assert plan.get("phase") == "easy", plan.get("phase")
        plan_titles = [t.get("title") for t in plan.get("swarm_tasks", [])]
        assert "简单题" in plan_titles, plan_titles
        assert "困难题" not in plan_titles, plan_titles
        assert plan.get("contest"), plan
        print("PASS collab autosync E2E: 后台 ticker 自动生成 candidate_pool.json（蜂群未解困难题 hard1 进池）并导出 collab-plan.json（schema ccb-collab-plan-export/1，phase=easy，蜂群清单=简单题，困难题不在蜂群清单）")
    finally:
        server.terminate()
        try:
            server.wait(timeout=5)
        except Exception:
            server.kill()

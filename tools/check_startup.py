"""Isolated startup and recovery check for a trusted local build."""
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
cli = folder/"ccb-archive-cli.exe"
host = folder/"ccb-archive-host.exe"


def ask(*args):
    out = subprocess.run(args, capture_output=True, check=True, timeout=45,
                         creationflags=subprocess.CREATE_NO_WINDOW)
    return json.loads(out.stdout)


def boot(ok):
    started = time.monotonic()
    child = subprocess.Popen([host, "serve", root, wid], stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW,
                             env=dict(os.environ, CCB_STARTUP_PROGRESS="1"))
    try:
        if ok:
            while True:
                try:
                    ask(host, "request", wid, "ping")
                    break
                except subprocess.CalledProcessError:
                    if child.poll() is not None or time.monotonic()-started > 20:
                        raise
                    time.sleep(.05)
            state = ask(host, "request", wid, "snapshot")
            assert len(state["tasks"]) == 12 and state["workspace_id"] == wid
            assert state["tasks"][0]["head"] == head
            elapsed = round((time.monotonic()-started)*1000)
            ask(host, "request", wid, "shutdown")
        else:
            elapsed = None
        lines = child.communicate(timeout=15)[0].decode("ascii").splitlines()
        assert (child.returncode == 0) == ok
        assert lines[:2] == ["scan 0 0", "verify 0 12"]
        allowed = ["scan", "verify", "links", "index", "confirm", "ready"]
        phases = []
        for line in lines:
            phase, done, total = line.split()
            assert 0 <= int(done) <= int(total) == (0 if phase == "scan" else 12)
            if not phases or phases[-1] != phase:
                phases.append(phase)
        if ok:
            assert phases == allowed
            assert lines[-2:] == ["confirm 12 12", "ready 12 12"]
        else:
            assert phases == allowed[:2]
        return dict(snapshot_ms=elapsed, phases=phases, exit=child.returncode)
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=5)


with tempfile.TemporaryDirectory(prefix="ccb-startup-") as tmp:
    root = Path(tmp)/"空白 档案"
    source = Path(tmp)/"材料.txt"
    source.write_bytes(b"temporary text")
    wid = ask(cli, "init", root)["workspace_id"]
    ask(cli, "contest", root, "c", "archive")
    for i in range(12):
        ask(cli, "task", root, "c", f"t{i:02}", "notes", "private title")
    ask(cli, "review", root, "c", "t00", "in-review", source, "first", "0")
    row = ask(cli, "snapshot", root)["tasks"][0]
    assert row["task"] == "t00"
    head = row["head"]
    item = ask(cli, "timeline", root, "c", "t00", "0")["items"][0]
    payload = (root/row["path"]/item["path"]).resolve(strict=True)
    assert root.resolve() in payload.parents and payload.read_bytes() == source.read_bytes()
    good = boot(True)
    damaged = b"X"+source.read_bytes()[1:]
    payload.write_bytes(damaged)
    rejected = boot(False)
    assert payload.read_bytes() == damaged
    payload.write_bytes(source.read_bytes())
    recovered = boot(True)
    print(json.dumps(dict(tasks=12, initial=good, damaged=rejected, recovered=recovered)))

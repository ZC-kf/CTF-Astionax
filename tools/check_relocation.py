"""Rehearse an offline ZIP relocation on temporary Windows paths. Only run trusted builds."""
from contextlib import closing
import hashlib
import json
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import zipfile

if not __debug__:
    raise RuntimeError("Enable assertions")
source = Path(sys.argv[1]).resolve(strict=True)
digest = sys.argv[2].upper()
verifier = Path(__file__).resolve().with_name("verify-package.ps1")
assert hashlib.sha256(source.read_bytes()).hexdigest().upper() == digest
report = dict(package=source.stem, sha256=digest, starts=[])


def run(*args):
    return subprocess.run(args, check=True, timeout=45, capture_output=True,
                          cwd=base, creationflags=subprocess.CREATE_NO_WINDOW).stdout


def verify(folder=None):
    args = ["pwsh.exe", "-NoProfile", "-NonInteractive", "-File", verifier,
            "-Archive", source, "-ExpectedSHA256", digest, "-ExpectedVersion", source.stem]
    if folder:
        args += ["-InstalledDirectory", folder]
    assert b"Executed" in run(*args)


def start(folder, data, previous=None):
    verify(folder)
    cli = folder / "ccb-archive-cli.exe"
    host = folder / "ccb-archive-host.exe"
    wid = json.loads(run(cli, "identity" if previous else "init", data))["workspace_id"]
    assert wid and (not previous or wid == previous)
    proc = subprocess.Popen([host, "serve", data, wid], cwd=base,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        deadline = time.monotonic() + 15
        while True:
            try:
                run(host, "request", wid, "ping")
                break
            except subprocess.CalledProcessError:
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise
                time.sleep(.08)
        state = json.loads(run(host, "request", wid, "snapshot"))
        assert state["workspace_id"] == wid and state["tasks"] == state["contests"] == []
        run(host, "request", wid, "shutdown")
        assert proc.wait(timeout=12) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=10)
    assert not list((data / "contests").iterdir())
    uri = (data / "database" / "index.sqlite").as_uri() + "?mode=ro"
    with closing(sqlite3.connect(uri, uri=True)) as db:
        assert db.execute("PRAGMA quick_check").fetchone() == ("ok",)
        counts = {table: db.execute(f"SELECT count(*) FROM {table}").fetchone()[0]
                  for table in ("tasks", "materials")}
        assert counts == {"tasks": 0, "materials": 0}
    report["starts"].append(dict(reopened=bool(previous), contests=0, **counts))
    verify(folder)
    return wid


with tempfile.TemporaryDirectory(prefix="ccb-offline-") as tmp:
    base = Path(tmp)
    first = base / "首发 目录"
    second = base / "队员 另一目录"
    verify()
    first.mkdir()
    with zipfile.ZipFile(source) as z:
        for e in z.infolist():
            assert e.filename == Path(e.filename).name and not e.is_dir()
            with (first / e.filename).open("xb") as out:
                out.write(z.read(e))
    original = base / "独立 空库"
    wid = start(first, original)
    shutil.copytree(first, second)
    first.rename(base / "原程序已离线")
    original.rename(base / "新位置 档案")
    start(second, base / "新位置 档案", wid)
    assert start(second, base / "另一份 空库") != wid
    for shell in ("powershell.exe", "pwsh.exe"):
        result = run(shell, "-NoProfile", "-NonInteractive", "-File", second / "check.ps1")
        assert source.stem.encode() in result and b"VerifiedFiles" in result
    verify(second)
    verify(base / "原程序已离线")
    report.update(copies_verified=2, independent_ids=True, local_checks=["5.1", "7"])
print(json.dumps(report, indent=2))

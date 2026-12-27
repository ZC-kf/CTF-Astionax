"""Check pagination, multi-task filing, undo, and relocation in a disposable archive."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

if not __debug__:
    raise RuntimeError("Enable assertions for this acceptance check")
exe = Path(sys.argv[1]).resolve(strict=True) / "ccb-archive-cli.exe"


def run(*args, refuse=False):
    proc = subprocess.run([exe, *map(str,args)], timeout=30, capture_output=True,
                          creationflags=subprocess.CREATE_NO_WINDOW)
    if refuse:
        assert proc.returncode != 0 and json.loads(proc.stderr)["error"]
        return
    assert proc.returncode == 0, proc.stderr.decode("utf-8", errors="replace")
    return json.loads(proc.stdout)


with tempfile.TemporaryDirectory(prefix="ccb-inbox-check-") as folder:
    home = Path(folder)
    root = home / "空白档案"
    run("init",root)
    run("contest",root,"c","收件检查")
    path = home / "同名材料.txt"
    keys = set()
    for i in range(31):
        path.write_text(f"原始内容 {i}",encoding="utf-8")
        item = run("receive",root,"c","note",path)
        assert not item["duplicate"]
        keys.add(item["id"])
    assert len(keys) == 31
    shared = run("receive",root,"c","note",path)
    assert shared["duplicate"]
    path.unlink()
    first = run("inbox",root,"c",0)
    second = run("inbox",root,"c",1)
    assert first["pending"] == 31 and first["pages"] == 2
    assert len(first["items"]) == 30 and len(second["items"]) == 1
    assert {i["id"] for i in first["items"]+second["items"]} == keys
    run("inbox",root,"c",2,refuse=True)
    for i in range(11):
        run("task",root,"c",i,"资料","同名题")
        run("file-material",root,"c",i,shared["id"],"share",0)
    last = run("inbox",root,"c",1)["items"][0]
    assert last["id"] == shared["id"] and last["count"] == 11 and len(last["assigned"]) == 10
    run("file-material",root,"c",0,shared["id"],"repeat",1,refuse=True)
    for i in range(10):
        run("unfile",root,"c",i,1,"undo",1)
    assert run("preflight",root)["inbox_pending"] == 30
    root = root.rename(home / "迁移后 独立库")
    assert run("inbox",root,"c",1)["items"][0]["count"] == 1
    run("unfile",root,"c",10,1,"undo",1)
    assert run("inbox",root,"c",0)["pending"] == 31
    assert run("preflight",root)["inbox_pending"] == 31
    run("rebuild",root)
    print("31 originals, 2 pages, 11 tasks, duplicate refusal, partial and full withdrawal, relocation and rebuild passed.")

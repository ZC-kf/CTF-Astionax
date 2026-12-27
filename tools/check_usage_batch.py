"""Verify the documented local price input and maximum same-task file in isolation."""
from pathlib import Path
import hashlib, json, subprocess, sys, tempfile, time, statistics

timings={}

if not __debug__:
    raise RuntimeError("Enable assertions for this acceptance check")
bin_dir=Path(sys.argv[1]).resolve(strict=True)
exe=bin_dir/"ccb-archive-cli.exe"


def run(*args, fail=False):
    start=time.perf_counter()
    p=subprocess.run([exe,*map(str,args)],capture_output=True,timeout=30,
                     creationflags=subprocess.CREATE_NO_WINDOW)
    timings.setdefault(args[0],[]).append(round((time.perf_counter()-start)*1000,1))
    if fail:
        assert p.returncode and json.loads(p.stderr)["error"]
        return json.loads(p.stderr)["error"]
    assert not p.returncode,p.stderr.decode("utf-8",errors="replace")
    return json.loads(p.stdout)


def sample():
    manual=(bin_dir/"DESKTOP.md" if (bin_dir/"DESKTOP.md").is_file() else Path("DESKTOP.md"))
    body=manual.read_text(encoding="utf-8").split("## 按本地单价估算费用",1)[1]
    return json.loads(body.split("```json",1)[1].split("```",1)[0])


with tempfile.TemporaryDirectory(prefix="ccb-usage-import-") as tmp:
    d=Path(tmp)
    root=d/"本地 独立档案"
    run("init",root)
    run("contest",root,"local","核验")
    run("task",root,"local","t","记录","分项计价")
    usage=d/"本题.jsonl"
    row=sample()
    rows=[dict(row,request_id="req"+str(n)) for n in range(500)]
    usage.write_bytes(("\ufeff"+"\r\n".join(map(json.dumps,rows))+"\r\n").encode())
    saved=run("usage",root,"local","t",usage,"a",0)
    assert saved["observations"]==500 and saved["revision"]==1
    assert hashlib.sha256(usage.read_bytes()).hexdigest()==saved["sha256"]
    assert run("usage",root,"local","t",usage,"a",0)==saved
    bill=run("usage-summary",root,"local")
    assert bill["requests"]==500 and bill["tokens"]==50000
    assert bill["estimated_exact"]["CNY"]=="0.071250",bill
    assert bill["price_versions"]=={"2026-12-a":500}
    for _ in range(3):
        run("snapshot",root,"local","t")
        assert run("usage-summary",root,"local")==bill
    usage.write_text(json.dumps(rows+[row]),encoding="utf-8")
    run("usage",root,"local","t",usage,"b",1,fail=True)
    usage.write_text(json.dumps(row)+'\n{"secret":"private-marker"}',encoding="utf-8")
    error=run("usage",root,"local","t",usage,"b",1,fail=True)
    assert "private-marker" not in error and "2" in error
    assert run("usage-summary",root,"local")==bill
    snap=run("preview-contest",root,"local")
    out=d/"全场"
    digest=run("export-contest",root,"local",out,snap["preview"])["manifest_sha256"]
    backup=d/"副本"
    proof=run("backup",root,backup)["manifest_sha256"]
    root.rename(d/"原库离线")
    assert run("verify-contest",out,digest)["verified_tasks"]==1
    restored=d/"恢复"
    run("restore-backup",backup,proof,restored)
    assert run("usage-summary",restored,"local")==bill
    print("CLI median ms (including process startup)",{k:statistics.median(v) for k,v in timings.items()})
    print("500 priced observations, BOM/CRLF, 501 refusal, malformed line, export and restore passed.")

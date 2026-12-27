"""Local-only host checks, using an isolated archive and generated JSONL."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

if not __debug__:
    raise RuntimeError("Assertions must be enabled")
bin_dir=Path(sys.argv[1]).resolve(strict=True)
cli=bin_dir/"ccb-archive-cli.exe"
host=bin_dir/"ccb-archive-host.exe"
FLAGS=subprocess.CREATE_NO_WINDOW


def call(*args,body=None,fail=False):
    p=subprocess.run(list(map(str,args)),input=body,capture_output=True,timeout=30,creationflags=FLAGS)
    if fail:
        assert p.returncode
        return json.loads(p.stderr)["error"]
    assert not p.returncode,p.stderr.decode("utf-8",errors="replace")
    return json.loads(p.stdout)


def inventory(root):
    return {p.relative_to(root):hashlib.sha256(p.read_bytes()).hexdigest()
            for p in root.rglob('*') if p.is_file() and p.name!='.lock'}


with tempfile.TemporaryDirectory(prefix="ccb-review-") as tmp:
    home=Path(tmp)
    root=home/"日志 复核"
    wid=call(cli,"init",root)["workspace_id"]
    call(cli,"contest",root,"e","测试")
    call(cli,"task",root,"e","t","文档","位置")
    log=home/"logs.jsonl"
    with log.open("wb") as f:
        for n in range(250000):
            f.write(('{"seq":%d}\r\n'%n).encode())
    call(cli,"import",root,"e","t","note",log,"first",0)
    with log.open("ab") as f:
        f.write(b'{"seq":250000}\r\n')
    call(cli,"import",root,"e","t","note",log,"second",1)
    log.unlink()

    def request(op,*args,fail=False):
        return call(host,"request-stdin",wid,op,body=json.dumps(args).encode(),fail=fail)

    p=subprocess.Popen([host,'serve',root,wid],creationflags=FLAGS,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    try:
        for _ in range(80):
            if p.poll() is not None:
                raise RuntimeError("host stopped")
            try:
                snap=request("snapshot")
                break
            except AssertionError:
                time.sleep(.1)
        else:
            raise RuntimeError("host did not open")
        before=inventory(root)
        row=snap['tasks'][0]
        start=time.perf_counter()
        report=request("log-sequence","e","t","1","seq")
        elapsed=round((time.perf_counter()-start)*1000)
        assert report["unique"]==250000 and report["missing"]=="0"
        assert report["min"]=="0" and report["max"]=="249999"
        assert "25 万" in request("log-sequence","e","t","2","seq",fail=True)
        def search(needle):
            query=json.dumps(dict(text=needle,head=row["head"],revision=row["revision"]))
            return request('search-logs','e','t',query)
        hit=search('"seq":249999}')
        assert [r["line"] for r in hit["items"]]==[250000,250000]
        assert [r["page"] for r in hit["items"]]==[499,499]
        assert search("absent-query-marker")["filtered"]==2
        assert request("snapshot")["tasks"]==snap["tasks"]
        assert inventory(root)==before
        request("shutdown")
        assert p.wait(timeout=10)==0
        print(f"Host stdin, 250000 lines in {elapsed} ms, 250001 refusal, 2 hits on page 500, cached misses, no archive writes passed.")
    finally:
        if p.poll() is None:
            p.kill()
            p.wait(timeout=10)

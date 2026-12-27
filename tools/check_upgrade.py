"""Check upgrading an isolated archive using two trusted development builds."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile

if not __debug__:
    raise RuntimeError("Enable assertions for this acceptance check")


def runner(folder):
    exe = Path(folder).resolve(strict=True) / "ccb-archive-cli.exe"
    def invoke(*args):
        p = subprocess.run([exe,*map(str,args)],capture_output=True,timeout=30,
                           creationflags=subprocess.CREATE_NO_WINDOW)
        if p.returncode:
            raise RuntimeError(args[0],p.stderr.decode("utf-8",errors="replace"))
        return json.loads(p.stdout)
    return invoke


old, new = map(runner,sys.argv[1:])
with tempfile.TemporaryDirectory(prefix="ccb-upgrade-") as tmp:
    base=Path(tmp)
    root=base/"旧库"
    dest=base/"移至 新工作区"
    backup=base/"冻结副本"
    single=base/"原单题"
    contest=base/"原全场"
    wid=old("init",root)["workspace_id"]
    old("contest",root,"event","本地复读")
    old("task",root,"event","one","资料","本题")
    old("wallet",root,"event","shared","api","CNY","4.99","2","100","30","w0",0)
    old("budget",root,"event","CNY","1.20","b0",1)
    file=base/"原件.json"
    record=dict(provider="service",account="pool",model="model",request_id="first",
                tokens=100,cost=dict(basis="actual",currency="CNY",micros=1200000))
    file.write_text(json.dumps(record),encoding="utf-8")
    old("usage",root,"event","one",file,"a0",0)
    old("receipt",root,"event","one","old","already-solved",file,"old-proof",1)
    bill=old("usage-summary",root,"event")
    head=old("status",root,"event","one")["head"]
    one=old("export",root,"event","one",single)["manifest_sha256"]
    preview=old("preview-contest",root,"event")
    all_hash=old("export-contest",root,"event",contest,preview["preview"])["manifest_sha256"]
    digest=old("backup",root,backup)["manifest_sha256"]
    root.rename(base/"原库离线")
    assert new("verify-export",single,one)["verified_files"]>0
    assert new("verify-contest",contest,all_hash)["verified_tasks"]==1
    assert new("restore-backup",backup,digest,dest)["workspace_id"]==wid
    assert new("status",dest,"event","one")["head"]==head
    assert new("usage-summary",dest,"event")==bill
    record["token_detail"]=dict(input=70,output=30,cache_read=25,cache_write=5,
                                reasoning=10,cache_in_input=True,reasoning_in_output=True)
    file.write_text(json.dumps(record),encoding="utf-8")
    old_item=new("evidence",dest,"event","one",0)["items"][0]
    assert old_item["outcome"]=="already-solved" and "official_ms" not in old_item and "origin" not in old_item
    new("usage",dest,"event","one",file,"a1",2)
    for i in range(20):
        new("tool-report",dest,"event","one","swarm",f"run{i}","old","confirmed",file,f"tool{i}",3+i)
    row=new("snapshot",dest)["tasks"][0]
    assert row["tool_report_count"]==20 and row["runs"]==0, row
    recent=new("evidence",dest,"event","one",0)
    assert len(recent["items"])==20 and recent["next"]==4
    assert [r["revision"] for r in recent["items"]]==list(range(23,3,-1))
    older=new("evidence",dest,"event","one",recent["next"])
    assert older["next"] is None and older["items"]==[old_item]
    assert new("status",dest,"event","one")["receipt_observations"]=={"old":["already-solved"]}
    new("rebuild",dest)
    current=new("usage-summary",dest,"event")
    assert current["requests"]==1 and current["tokens"]==100
    assert current["actual_micros"]==bill["actual_micros"] and current["budgets"]==bill["budgets"]
    assert current["token_parts"]["input"]==40
    assert new("snapshot",dest)["contests"][0]["wallets"][0]["amount"]=="4.990000"
    assert old("verify-backup",backup,digest)["workspace_id"]==wid
    print("Old task and contest exports, backup restore, hash chain, wallet, budget, "
          "legacy receipt, 21 paginated observations, supplemental usage and original backup recheck passed")

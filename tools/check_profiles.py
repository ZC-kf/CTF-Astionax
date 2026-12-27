"""Offline provider, wallet and billing checks with synthetic aliases only."""
import csv
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from zipfile import ZipFile

if not __debug__:
    raise RuntimeError("Enable assertions")
exe = Path(sys.argv[1]).resolve(strict=True) / "ccb-archive-cli.exe"


def run(*args, refuse=False):
    proc = subprocess.run([exe, *map(str, args)], capture_output=True,
                          creationflags=subprocess.CREATE_NO_WINDOW, timeout=30)
    if refuse:
        assert proc.returncode and json.loads(proc.stderr)["error"]
        return
    assert proc.returncode == 0, proc.stderr.decode(errors="replace")
    return json.loads(proc.stdout)


with tempfile.TemporaryDirectory(prefix="ccb-profiles-") as folder:
    home = Path(folder)
    root = home/"赛事 库"
    run("init",root)
    run("contest",root,"event","账单验证")
    run("task",root,"event","t","test","工具")
    source = home/"observations.json"
    item = dict(provider="api",account="team",model="m-1",request_id="req1",
                tokens=80,cost=dict(currency="CNY",basis="actual",micros=1600000))
    source.write_text(json.dumps([item,item,dict(item,request_id="req2",model="M-1")]),encoding="utf-8")
    run("usage",root,"event","t",source,"usage",0)
    def bill():
        return run("usage-summary",root,"event")
    def link():
        data = bill()
        assert data["requests"]==2 and data["tokens"]==160 and data["actual_micros"]=={"CNY":3200000}
        assert len(data["breakdown"])==2
        rows = {row["model"]: row for row in data["breakdown"]}
        assert rows["M-1"]["link"]["state"]=="unmatched"
        return rows["m-1"]["link"]
    def profile(data, revision, refuse=False):
        return run("profile",root,"event",json.dumps(data),"p"+str(revision),revision,refuse=refuse)
    first = dict(alias="alpha",vendor="deepseek",protocol="openai-chat",provider="api",account="team",
                 model="m-1",product="cash",enabled=True)
    assert "link" not in bill()["breakdown"][0]
    for bad in [dict(first,api_key="PRIVATE_SECRET"),dict(first,account="sk-test"),dict(first,model="sk-test"),
                dict(first,protocol="script"),dict(first,vendor="invalid"),dict(first,alias="../oops")]:
        profile(bad,0,True)
    assert profile(first,0)==profile(first,0)
    assert link()["state"]=="unbound"
    second=dict(first,alias="beta",vendor="custom",protocol="custom")
    profile(second,0,True)
    profile(second,1)
    run("wallet",root,"event","pool","alpha,beta","CNY","4.99","99","1000","30","wallet",2)
    row=link()
    assert row==dict(state="linked",aliases=["alpha","beta"],wallet="pool")
    contest=run("snapshot",root)["contests"][0]
    assert len(contest["profiles"])==2 and len(contest["wallets"])==1
    assert contest["wallets"][0]["low_cash"] and contest["wallets"][0]["low_quota"]
    run("model-csv",root,"event",home/"models.csv")
    with (home/"models.csv").open(encoding="utf-8-sig",newline="") as stream:
        rows=list(csv.DictReader(stream))
        assert len(rows)==2
        row=next(r for r in rows if r["模型"]=="m-1")
        assert row["当前接口别名"]=="alpha / beta" and row["当前钱包"]=="pool"
    run("bill-file",root,"event",home/"fees.xlsx")
    with ZipFile(home/"fees.xlsx") as book:
        assert b"alpha / beta" in book.read("xl/sharedStrings.xml")
    run("wallet",root,"event","other","beta","USD","4","10","100","1","other",3)
    assert link()["state"]=="ambiguous" and link()["wallet"] is None
    profile(dict(second,enabled=False),4)
    assert link()==dict(state="linked",aliases=["alpha"],wallet="pool")
    run("wallet",root,"event","pool","beta","CNY","5","10","100","30","wallet2",5)
    assert link()["state"]=="unbound"
    before=run("snapshot",root)["contests"][0]
    assert before["event_revision"]==6 and not any(w["low_cash"] or w["low_quota"] for w in before["wallets"])
    assert b"PRIVATE_SECRET" not in b"".join(p.read_bytes() for p in root.rglob("event.json"))
    data=bill()
    preview=run("preview-contest",root,"event")
    export=run("export-contest",root,"event",home/"export",preview["preview"])
    backup=run("backup",root,home/"backup")
    root.rename(home/"offline")
    root=home/"恢复"
    run("verify-contest",home/"export",export["manifest_sha256"])
    run("restore-backup",home/"backup",backup["manifest_sha256"],root)
    assert bill()==data
    assert run("snapshot",root)["contests"][0]["profiles"]==before["profiles"]
    print("Profiles passed: aliases, exact model, shared wallet, ambiguity, disable, CNY/quota thresholds, CSV/XLSX, export and restore")

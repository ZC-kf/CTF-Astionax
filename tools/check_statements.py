"""Check period reconciliation against local, de-duplicated requests. Run with a packaged CLI directory."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import csv
from zipfile import ZipFile

if not __debug__:
    raise RuntimeError("Enable assertions")
exe = Path(sys.argv[1]).resolve(strict=True) / "ccb-archive-cli.exe"


def run(*args, refuse=False):
    p = subprocess.run([exe, *map(str,args)], capture_output=True,
                       creationflags=subprocess.CREATE_NO_WINDOW, timeout=30)
    if refuse:
        assert p.returncode and json.loads(p.stderr)["error"]
        return
    assert p.returncode == 0, p.stderr.decode(errors="replace")
    return json.loads(p.stdout)


with tempfile.TemporaryDirectory(prefix="ccb-statements-") as folder:
    home=Path(folder)
    root=home/"账单 档案"
    run("init",root)
    run("contest",root,"c","测试")
    run("task",root,"c","t","资料","费用")
    run("budget",root,"c","CNY","6","budget",0)
    start,end=1700000000000,1700000300000
    base=dict(id="s1",source="organization",provider="service",account="team",
              start_ms=start,end_ms=end,currency="CNY",amount="7.5",enabled=True)
    def write(item,revision,refuse=False):
        return run("statement",root,"c",json.dumps(item),"s"+str(revision),revision,refuse=refuse)
    def summary():
        return run("usage-summary",root,"c")
    def row(key="s1"):
        return next(r for r in summary()["statements"] if r["statement"]["id"]==key)
    def entry(i,ms=start,amount=1000000,currency="CNY",basis="actual",account="team"):
        data=dict(provider="service",account=account,model="m",tokens=20,request_id="id"+str(i))
        if ms is not None:
            data["billed_ms"]=ms
        if amount is not None:
            data["cost"]=dict(basis=basis,micros=amount,currency=currency)
        return data
    def append(items,revision,refuse=False):
        source=home/"requests.json"
        source.write_text(json.dumps(items),encoding="utf-8")
        run("usage",root,"c","t",source,"u"+str(revision),revision,refuse=refuse)
    assert "statements" not in summary()
    for bad in [dict(base,amount="-1"),dict(base,source="invalid"),dict(base,amount="1e5"),
                dict(base,id="sk-bad"),dict(base,end_ms=start),dict(base,api_key="private")]:
        write(bad,1,True)
    assert write(base,1)==write(base,1)
    assert row()["difference"]=="7.500000" and row()["matched_requests"]==0
    append([entry(1,0)],0,True)
    append([entry(1),entry(1),entry(2,end-1,2000000),entry(3,end),entry(4,start-1),
            entry(5,currency="USD"),entry(6,account="other")],0)
    bill=summary()
    assert bill["tokens"]==120 and bill["requests"]==6
    assert bill["actual_micros"]==dict(CNY=6000000,USD=1000000)
    assert row()["matched_amount"]=="3.000000" and row()["difference"]=="4.500000"
    assert row()["status"]=="unallocated" and row()["matched_requests"]==2
    write(dict(base,currency="USD"),2,True)
    write(dict(base,amount="2.99"),2)
    assert row()["version"]==2 and row()["status"]=="excess" and row()["difference"]=="-0.010000"
    run("statement-csv",root,"c",home/"excess.csv")
    with (home/"excess.csv").open(encoding="utf-8-sig",newline="") as f:
        assert next(csv.DictReader(f))["差额（不计入用量）"]=="'-0.010000"
    write(dict(base,amount="3"),3)
    assert row()["status"]=="matched"
    assert [v["amount"] for v in row()["history"]]==["7.5","2.99"]
    second=dict(base,id="s2",source="vendor",start_ms=end-1000)
    write(second,4)
    assert row()["overlap"] and row("s2")["overlap"] and row()["status"]=="pending"
    write(dict(second,enabled=False),5)
    assert not row()["overlap"] and row("s2")["status"]=="withdrawn"
    write(dict(base,id="s3",start_ms=end,end_ms=end+1000),6)
    assert not row()["overlap"] and row("s3")["matched_amount"]=="1.000000"
    assert [summary()[k] for k in ("tokens","requests","actual_micros","budgets")]==[bill[k] for k in ("tokens","requests","actual_micros","budgets")]
    append([entry(7,None),entry(8,basis="estimated"),entry(9,amount=None),
            entry(10),entry(10,start+1),entry(11),entry(11,amount=2)],1)
    r=row()
    assert r["matched_requests"]==2 and r["undated"]==1 and r["time_conflicts"]==1
    assert r["estimates"]==1 and r["unknown"]==1 and r["disputed"]==1 and r["status"]=="pending"
    append([entry(7),entry(8,amount=100)],2)
    assert row()["undated"]==0 and row()["estimates"]==0 and row()["matched_requests"]==4
    assert row()["matched_amount"]=="4.000100"
    append([entry(12,start-100),entry(12,start-1)],3)
    assert row()["time_conflicts"]==1
    assert row("s3")["time_conflicts"]==0
    before=summary()
    run("statement-csv",root,"c",home/"check.csv")
    with (home/"check.csv").open(encoding="utf-8-sig",newline="") as f:
        rows=list(csv.DictReader(f))
        assert len(rows)==3 and rows[0]["本地已匹配实付"]=="4.000100" and rows[1]["状态"]=="已撤回"
    run("bill-file",root,"c",home/"check.xlsx")
    with ZipFile(home/"check.xlsx") as book:
        assert "账期核对".encode() in book.read("xl/workbook.xml")
        assert b"4.000100" in book.read("xl/sharedStrings.xml")
    run("bill-file",root,"c",home/"check.json")
    assert json.loads((home/"check.json").read_text(encoding="utf-8"))["statements"]==before["statements"]
    preview=run("preview-contest",root,"c")
    result=run("export-contest",root,"c",home/"out",preview["preview"])
    backup=run("backup",root,home/"backup")
    root.rename(home/"offline")
    root=home/"恢复"
    run("verify-contest",home/"out",result["manifest_sha256"])
    run("restore-backup",home/"backup",backup["manifest_sha256"],root)
    assert summary()==before
    large=dict(base,id="max",account="external",source="harness",amount="18446744073709.551615")
    write(dict(large,amount="18446744073709.551616"),7,True)
    write(large,7)
    assert row("max")["difference"]==large["amount"]
    assert summary()["budgets"]==before["budgets"]
    write(dict(large,amount="0"),8)
    assert row("max")["difference"]=="0.000000"
    print("Statements passed: period edges, revisions, overlaps, untimed requests, late actuals, scope, no double counting, export and restore")

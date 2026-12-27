"""Local-only quota windows. Run with a packaged CLI directory."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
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


with tempfile.TemporaryDirectory(prefix="ccb-windows-") as folder:
    home=Path(folder)
    root=home/"本场 档案"
    run("init",root)
    run("contest",root,"game","窗口检查")
    run("task",root,"game","a","test","人工核对")
    now=int(time.time()*1000)
    def view():
        return run("snapshot",root)["contests"][0]
    def windows():
        return {w["window"]:w for w in view()["wallets"][0]["windows"]}
    def push(window,reading,rev,refuse=False,wallet="pool"):
        payload=dict(wallet=wallet,window=window,reading=reading)
        return run("quota",root,"game",json.dumps(payload),"q"+str(rev),rev,refuse=refuse)
    base=dict(observed_ms=now-5000,reset_ms=now+3600000,unit="requests",
              remaining="999",limit="10000",valid_minutes=30)
    push("hour",base,0,True)
    run("wallet",root,"game","pool","api-a,api-b","CNY","windows","-","-","30","w0",0)
    assert view()["wallets"][0]["windows_only"]
    for bad in [dict(base,observed_ms=now+86400000),dict(base,reset_ms=now-5000),
                dict(base,unit="other"),dict(base,limit="0"),dict(base,remaining="1e2"),
                dict(base,remaining="10001"),dict(base,valid_minutes=0),dict(base,token="bad")]:
        push("hour",bad,1,True)
    push("sk-bad",base,1,True)
    push("hour",None,1,True)
    assert push("hour",base,1)==push("hour",base,1)
    push("hour",dict(base,remaining="1200"),2,True)
    push("day",dict(base,remaining="1000",unit="tokens"),2)
    push("week",dict(base,limit=None,reset_ms=None),3)
    push("prior",dict(base,reset_ms=now-1000),4)
    push("expired",dict(base,observed_ms=now-3600000),5)
    w=windows()
    assert w["hour"]["low"] and w["day"]["low"] is False
    assert w["week"]["low"] is None and w["week"]["state"]=="unknown"
    assert w["prior"]["state"]=="reset" and w["prior"]["low"] is None
    assert w["expired"]["state"]=="expired" and w["expired"]["low"] is None
    push("hour",dict(base,observed_ms=now-2000,remaining="5000"),6)
    push("hour",dict(base,observed_ms=now-3000,remaining="1"),7)
    assert windows()["hour"]["remaining"]=="5000" and windows()["hour"]["late_count"]==1
    push("day",None,8)
    push("day",dict(base,observed_ms=now-800,remaining="1",unit="tokens"),9)
    assert "day" not in windows()
    run("wallet",root,"game","pool","api-a,api-b","CNY","4.99","-","-","30","w1",10)
    assert view()["wallets"][0]["low_cash"] and len(windows())==4
    big="18446744073709551615"
    push("long",dict(base,remaining=big,limit=big,unit="credits"),11)
    before=windows()
    # A late final charge supersedes a prior estimate. Neither consumes a manual quota.
    source=home/"final.json"
    for rev,(basis,amount) in enumerate([("estimated",4000000),("actual",2500000),("estimated",4000000)]):
        item=dict(provider="vendor",account="team",model="service",request_id="one",tokens=20,
                  cost=dict(basis=basis,currency="CNY",micros=amount))
        source.write_text(json.dumps(item),encoding="utf-8")
        run("usage",root,"game","a",source,"obs"+str(rev),rev)
        totals=run("usage-summary",root,"game")
        assert totals["requests"]==1 and totals["tokens"]==20
        if rev==0:
            assert totals["estimated_micros"]=={"CNY":4000000}
        else:
            assert totals["actual_micros"]=={"CNY":2500000} and not totals["estimated_micros"]
        assert windows()==before
    run("bill-file",root,"game",home/"bill.json")
    data=json.loads((home/"bill.json").read_text(encoding="utf-8"))
    assert len(data["quota_windows"])==5 and data["quota_windows"]==list(before.values())
    run("bill-file",root,"game",home/"bill.xlsx")
    with ZipFile(home/"bill.xlsx") as book:
        assert "配额窗口".encode() in book.read("xl/workbook.xml")
        assert big.encode() in book.read("xl/sharedStrings.xml")
    preview=run("preview-contest",root,"game")
    result=run("export-contest",root,"game",home/"out",preview["preview"])
    backup=run("backup",root,home/"backup")
    root.rename(home/"offline")
    root=home/"恢复"
    run("verify-contest",home/"out",result["manifest_sha256"])
    run("restore-backup",home/"backup",backup["manifest_sha256"],root)
    assert windows()==before and view()["event_revision"]==12
    assert run("usage-summary",root,"game")==totals
    print("Quota windows: boundaries, reset, expiration, late quota and late actual cost, stop, checked u64, XLSX/JSON, export and restore passed")

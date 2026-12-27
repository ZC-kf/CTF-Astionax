"""Independent OOXML, CSV, JSON and text derivative checks. Uses temporary files only."""
import csv, json, hashlib, subprocess, sys, tempfile
from pathlib import Path
from openpyxl import load_workbook

exe = (Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1]/"target"/"portable"/"release")/"ccb-archive-cli.exe"
def run(*args):
    result = subprocess.run([str(exe.resolve()),*map(str,args)],capture_output=True,check=True)
    return json.loads(result.stdout)

with tempfile.TemporaryDirectory(prefix="ccb-extract-") as td:
    d = Path(td)
    root = d/"工作 区"
    run("init",root)
    run("contest",root,"evt","核验")
    for t in ["-42","t2","t3"]:
        run("task",root,"evt",t,"分类","不应出现在报表")
    for t,rev,rid,tokens,amount,kind,currency in [
        ("-42",0,"r1",88,1081920,"estimated","CNY"),
        ("-42",1,"r1",88,1234567,"actual","CNY"),
        ("-42",2,"r2",22,45000,"estimated","USD"),
        ("t2",0,"r3",55,None,None,None),
    ]:
        data = dict(provider="service",account="user" if t=="-42" else "other",request_id=rid,model="-model" if t=="-42" else "unpriced",tokens=tokens)
        if amount is not None:
            data["cost"] = dict(currency=currency,micros=amount,basis=kind)
        path=d/"用量.json"
        path.write_text(json.dumps(data),encoding="utf-8")
        run("usage",root,"evt",t,path,"bill"+str(rev),rev)
    for ext in ("xlsx","csv","json"):
        path=d/("账单."+ext)
        check=run("bill-file",root,"evt",path)
        assert hashlib.sha256(path.read_bytes()).hexdigest()==check["sha256"]
    detail=d/"明细.csv"
    proof=run("model-csv",root,"evt",detail)
    assert hashlib.sha256(detail.read_bytes()).hexdigest()==proof["sha256"]
    book=load_workbook(d/"账单.xlsx",data_only=False)
    sheet=book.active
    rows=list(sheet.values)
    assert sheet.freeze_panes=="C3" and len(rows)==5
    assert not any(c.data_type=="f" for row in sheet for c in row)
    assert rows[1][2:8]==(3,165,"CNY 1.234567","USD 0.045000",1,0),rows
    assert rows[2][1]=="-42" and rows[2][3]==110 and rows[4][3]=="未知"
    assert "不应出现在报表" not in str(rows)
    assert book.sheetnames==["本地用量","按接口与模型"]
    extra=book["按接口与模型"]
    assert not any(c.data_type=="f" for row in extra for c in row)
    details=list(extra.values)
    assert len(details)==3
    assert details[1][1:] == ("other","unpriced","t2",1,55,"未知","未知",1)
    assert details[2]==("service","user","-model","-42",2,110,"CNY 1.234567","USD 0.045000",0),details
    with open(detail,encoding="utf-8-sig",newline="") as f:
        model_csv=list(csv.reader(f))
    assert model_csv[2][2:4]==["'-model","'-42"]
    assert model_csv[2][4:]==[str(v) for v in details[2][4:]]
    book.close()
    with open(d/"账单.csv",encoding="utf-8-sig",newline="") as f:
        csv_rows=list(csv.reader(f))
    assert csv_rows[2][1]=="'-42"
    assert csv_rows[1]==[str(v) for v in rows[1]]
    totals=json.loads((d/"账单.json").read_text(encoding="utf-8"))
    assert totals["tokens"]==165 and totals["actual_micros"]=={"CNY":1234567}
    assert len(totals["breakdown"])==2
    assert sum(row["totals"]["tokens"] for row in totals["breakdown"])==totals["tokens"]
    run("budget",root,"evt","CNY","1.234567","set",0)
    run("budget",root,"evt","USD","0.045","usd",1)
    run("bill-file",root,"evt",d/"含预算.xlsx")
    book=load_workbook(d/"含预算.xlsx",data_only=False)
    assert list(book.active.values)==rows
    limits=list(book["本场预算"].values)
    assert limits[1]==("CNY","1.234567","1.234567","未登记","0.000000","实付已达预算","有未知费用或未对账项")
    assert limits[2][3:6]==("0.045000","0.000000","含估算预计达预算")
    book.close()
    # Same billed request, supplemental detail only, no new charge.
    raw=dict(provider="service",account="user",request_id="r1",model="-model",tokens=88,
             token_detail=dict(input=58,output=30,cache_read=25,cache_write=5,reasoning=10,
                               cache_in_input=True,reasoning_in_output=True))
    path=d/"分项.json"
    path.write_text(json.dumps(raw),encoding="utf-8")
    run("usage",root,"evt","-42",path,"extra",3)
    run("bill-file",root,"evt",d/"分项.xlsx")
    run("model-csv",root,"evt",d/"分项.csv")
    book=load_workbook(d/"分项.xlsx",data_only=False)
    assert list(book.active.values)==rows
    parts=list(book["按接口与模型"].values)
    assert parts[1][9:]==(0,"未知","未知","未知","未知","未知")
    assert parts[2][9:]==(1,28,20,25,5,10)
    assert book["按接口与模型"].auto_filter.ref=="A1:O3"
    with open(d/"分项.csv",encoding="utf-8-sig",newline="") as f:
        assert list(csv.reader(f))[2][9:]==[str(x) for x in parts[2][9:]]
    book.close()
    raw.update(request_id="r4",price=dict(version="price-v1",currency="USD",unit_tokens=1000000,
               input_micros=1,output_micros=2,cache_read_micros=3,cache_write_micros=4,reasoning_micros=5))
    path.write_text(json.dumps(raw),encoding="utf-8")
    run("usage",root,"evt","-42",path,"rated",4)
    for ext in ("xlsx","csv","json"):
        run("bill-file",root,"evt",d/("精度."+ext))
    run("report",root,"evt",d/"精度.html")
    expected="USD 0.045000000213"
    assert expected in (d/"精度.html").read_text(encoding="utf-8")
    book=load_workbook(d/"精度.xlsx",data_only=False)
    assert list(book.active.values)[1][5]==expected
    priced=list(book["按接口与模型"].values)[2]
    assert priced[7]==expected and priced[-1]=="price-v1 × 1"
    assert list(book["本场预算"].values)[2][3]==expected[4:]
    book.close()
    assert expected in (d/"精度.csv").read_text(encoding="utf-8-sig")
    assert json.loads((d/"精度.json").read_text())["estimated_exact"]["USD"]==expected[4:]
    log=d/"本地原件.txt"
    log.write_text("one\napi_key=marker-secret\nlast\n",encoding="utf-8")
    run("import",root,"evt","t3","note",log,"one",0)
    pre=run("preview-logs",root,"evt","t3","1")
    out=d/"选取"
    result=run("export-logs",root,"evt","t3","1",pre["preview"],out)
    assert pre["lines_hidden"]==1
    assert all(b"marker-secret" not in item.read_bytes() for item in out.iterdir())
    assert b"marker-secret" in log.read_bytes()
    root.rename(d/"离线")
    assert run("verify-logs",out,result["manifest_sha256"])["verified_files"]==1
    print("XLSX CSV JSON + private text derivative roundtrip passed")

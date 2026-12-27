"""Exercise read-only recording recovery on synthetic temporary files only."""
from pathlib import Path
import hashlib
import json
import subprocess
import sys
import tempfile

if not __debug__:
    raise RuntimeError("Enable assertions")
cli = Path(sys.argv[1]).resolve(strict=True)/"ccb-archive-cli.exe"


def snapshot():
    return {f.name:(f.stat().st_mtime_ns,hashlib.sha256(f.read_bytes()).digest())
            for f in session.iterdir()}


def check(expect=True):
    before=snapshot()
    p=subprocess.run([cli,"audit-recording",session],timeout=12,
                     creationflags=subprocess.CREATE_NO_WINDOW,capture_output=True)
    assert snapshot()==before
    assert expect==(p.returncode==0), p.stderr[:150]
    return json.loads(p.stdout) if expect else None


def sample(second,drop=0,dup=0):
    return json.dumps(dict(elapsed_ms=second*1000,utc_ms=1700000000000+second*1000,
                           frames=second*30,media_us=second*1000000,reported_drop=drop,
                           reported_dup=dup,writing=True,total_bytes=second*16,available=1000000)).encode()+b"\n"


def save(name, value):
    (session/name).write_text(json.dumps(value),encoding="utf-8")


with tempfile.TemporaryDirectory(prefix="ccb-coverage-") as tmp:
    session=Path(tmp)/"CCB-recording-1700000000000-c01"
    session.mkdir()
    start=dict(format=1,start_ms=1700000000000,limit_seconds=60,fps=30,progress_format=1)
    save("start.json",start)
    end=dict(end_ms=1700000006000,elapsed_ms=6000,frames=180,media_us=6000000,
             sealed=3,encoder_ok=True,warnings=[],progress_samples=6)
    save("end.json",end)
    listing=session/"segments.csv"
    progress=session/"progress.jsonl"
    data=b"".join(sample(i) for i in range(1,7))
    progress.write_bytes(data)
    def write_parts(second=2.0):
        lines=[]
        for i,s in enumerate((0,second,4)):
            name=f"segment-{i:06}.mkv"
            content=f"fake video container {i}".encode()
            (session/name).write_bytes(content)
            lines.append(f"{name},{s},{2*i+2}\n")
            save(f"seal-{i:06}.json",dict(file=name,index=i,sha256=hashlib.sha256(content).hexdigest(),
                size=len(content),start_us=round(s*1000000),end_us=(i+1)*2000000))
        listing.write_text("".join(lines),encoding="utf-8")
    write_parts()
    healthy=check()
    assert not healthy["needs_review"] and healthy["progress"]["samples"]==6
    assert healthy["unverified_ranges"]==[] and healthy["tail"] is None
    write_parts(2.04)
    assert check()["gaps"]==[dict(previous_end_us=2000000,next_start_us=2040000)]
    write_parts(1.96)
    assert check()["gaps"]==[dict(previous_end_us=2000000,next_start_us=1960000)]
    write_parts(2.033333)
    assert not check()["gaps"]
    write_parts()
    for filename,reason in [("seal-000001.json","missing_seal"),("segment-000001.mkv","missing_media")]:
        (session/filename).unlink()
        r=check()
        assert r["needs_review"] and not r["finalized"] and r["segments"]==2
        assert r["gaps"]==[] and r["continuous_us"]==2000000 and r["end_us"]==6000000
        assert r["unverified_ranges"]==[dict(file="segment-000001.mkv",start_us=2000000,end_us=4000000,reason=reason)]
        write_parts()
    (session/"seal-000002.json").write_bytes(b"{")
    r=check()
    assert r["unverified_ranges"][0]["reason"]=="invalid_seal" and r["tail"] is None
    write_parts()
    (session/"segment-000000.mkv").write_bytes(b"incorrect")
    check(False)
    write_parts()
    progress.write_bytes(sample(1)+sample(2,3,1)+sample(3,3,2)+sample(6))
    r=check()
    assert r["needs_review"] and r["progress"]["max_drop"]==3 and r["progress"]["max_dup"]==2
    progress.write_bytes(sample(3)+sample(2)+sample(6))
    assert check()["progress"]["regressions"]==1 and check()["needs_review"]
    for bad in (b"{", b"invalid\n", b"x"*4097+b"\n", b"{}\n"):
        progress.write_bytes(data+bad)
        r=check()
        assert r["needs_review"] and r["progress"]["damaged"] and r["segments"]==3
    progress.write_bytes(b"".join(sample(i) for i in range(1,6)))
    assert check()["needs_review"] and check()["progress"]["end_mismatch"]
    progress.write_bytes(data.replace(sample(4),b""))
    assert check()["progress"]["end_mismatch"]
    progress.unlink()
    assert check()["needs_review"]
    del start["progress_format"]
    save("start.json",start)
    assert not check()["needs_review"]
    (session/"end.json").unlink()
    progress.write_bytes(data+sample(8)+b"{")
    r=check()
    assert r["tail"]==dict(start_us=6000000,observed_us=8000000) and r["continuous_us"]==6000000
    assert r["progress"]["samples"]==7 and not r["finalized"] and r["needs_review"]
    print(json.dumps(dict(complete=healthy["segments"],interrupted_samples=r["progress"]["samples"],
                          tail=r["tail"],unchanged=True,threshold_fps=30)))

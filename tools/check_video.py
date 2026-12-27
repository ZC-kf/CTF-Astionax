"""Portable video-index verification. Optionally use a trusted FFmpeg to generate and decode synthetic hourly media."""
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import sys

if not __debug__:
    raise RuntimeError("Enable assertions for this acceptance check")
ffmpeg = Path(sys.argv[2]).resolve(strict=True) if len(sys.argv)>2 else None
exe = Path(sys.argv[1]).resolve(strict=True)/"ccb-archive-cli.exe"


def run(*args, fail=False):
    p = subprocess.run([exe,*map(str,args)],capture_output=True,timeout=30,
                       creationflags=subprocess.CREATE_NO_WINDOW)
    if fail:
        assert p.returncode != 0 and json.loads(p.stderr)["error"]
        return
    assert p.returncode == 0,p.stderr.decode("utf-8",errors="replace")
    return json.loads(p.stdout)


def save(file,v):
    file.write_text(json.dumps(v),encoding="utf-8")


with tempfile.TemporaryDirectory(prefix="ccb-vref-") as tmp:
    d = Path(tmp)
    root = d/"赛事 档案"
    name = "CCB-recording-1700000000000-ba3"
    session = d/name
    session.mkdir()
    save(session/"start.json",dict(format=1,start_ms=1700000000000))
    rows = []
    for i in range(2):
        p = session/f"segment-{i:06d}.mkv"
        data = f"local segment {i}".encode()
        if ffmpeg:
            subprocess.run([ffmpeg,"-hide_banner","-loglevel","error","-n","-f","lavfi","-i",
                            f"color=c={'purple' if i else 'white'}:size=64x64:rate=15","-t","3600",
                            "-c:v","mpeg4","-threads","2","-bf","0",p],check=True,timeout=90,
                           creationflags=subprocess.CREATE_NO_WINDOW)
            data=p.read_bytes()
        else:
            p.write_bytes(data)
        rows.append(f"{p.name},{i*3600},{(i+1)*3600}\n")
        save(session/f"seal-{i:06d}.json",
             dict(index=i,file=p.name,start_us=i*3600000000,end_us=(i+1)*3600000000,
                  size=len(data),sha256=hashlib.sha256(data).hexdigest()))
    (session/"segments.csv").write_text("".join(rows),encoding="utf-8")
    # A torn first seal must not make the second segment look continuous.
    first = session/"seal-000000.json"
    intact = first.read_bytes()
    first.write_bytes(intact[:10])
    report = run("audit-recording",session)
    assert report["needs_review"] and not report["finalized"]
    assert report["segments"] == 1 and report["continuous_us"] == 0
    assert report["end_us"] == 7200000000 and report["invalid_seals"] == [first.name]
    assert first.read_bytes() == intact[:10]
    run("video-reference",session,0,1000,fail=True)
    first.write_bytes(intact)
    report = run("audit-recording",session)
    assert report["continuous_us"] == 7200000000 and report["segments"] == 2
    assert report["needs_review"]  # No end.json.
    run("init",root)
    run("contest",root,"e","本机检查")
    run("task",root,"e","t","材料","片段关联")
    link=("link-video",root,"e","t",session,3599250000,3601000000,"key",0)
    record=run(*link)
    assert run(*link)==record
    run(*link[:-4],1000000,3000000,"key",0,fail=True)
    run(*link[:-4],0,7200000001,"later",1,fail=True)
    index=run("video-index",root,"e","t",1)
    assert len(index["parts"])==2 and index["session"]==name
    assert not list(root.rglob("*.mkv"))
    plan=run("preview-media",root,"e","t")
    assert len(plan["files"])==2 and plan["references"]==1
    run("link-video",root,"e","t",session,1,1000,"second",1)
    run("stage-media",root,"e","t",d,plan["preview"],fail=True)
    plan=run("preview-media",root,"e","t")
    assert len(plan["files"])==2 and plan["references"]==2
    originals=d/"原片"
    originals.mkdir()
    session.rename(originals/name)
    session=originals/name
    bad=run("stage-media",root,"e","t",d,plan["preview"])
    second=session/"segment-000001.mkv"
    before=second.read_bytes()
    second.write_bytes(bytes([before[0]^1])+before[1:])
    run("audit-recording",session,fail=True)
    run("finish-media",bad["stage"],bad["task_sha256"],originals,plan["preview"],fail=True)
    assert Path(bad["stage"]).is_dir() and not list(d.glob("CCB-video-*"))
    assert not (Path(bad["stage"])/"media-package.json").exists()
    second.write_bytes(before)
    stage=run("stage-media",root,"e","t",d,plan["preview"])
    copied=run("finish-media",stage["stage"],stage["task_sha256"],originals,plan["preview"])
    package=Path(copied["path"])
    assert len(list(package.rglob("*.mkv")))==2
    assert not Path(stage["stage"]).exists()
    session.rename(d/"原片暂离线")
    copy=d/"单题"
    manifest=run("export",root,"e","t",copy)["manifest_sha256"]
    archived=list((copy/"08-录像索引").rglob("*.bin"))
    assert len(archived)==2 and index in [json.loads(p.read_bytes()) for p in archived]
    assert "segment-000001.mkv" in (copy/"10-WP"/"WP材料底稿.md").read_text(encoding="utf-8")
    assert not list(copy.rglob("*.mkv"))
    assert str(d) not in json.dumps(index)
    backup=d/"整库"
    h=run("backup",root,backup)["manifest_sha256"]
    root.rename(d/"旧库暂离线")
    assert run("verify-export",copy,manifest)["verified_files"]>0
    verify=("verify-media",package,copied["manifest_sha256"])
    assert run(*verify)["verified_segments"]==2
    if ffmpeg:
        for original in package.rglob("*.mkv"):
            out=subprocess.run([ffmpeg,"-hide_banner","-loglevel","error","-nostats","-progress","pipe:1",
                                "-xerror","-i",original,"-fps_mode","passthrough","-f","null","-"],
                               capture_output=True,check=True,timeout=90,creationflags=subprocess.CREATE_NO_WINDOW)
            frames=[int(line.split(b"=")[1]) for line in out.stdout.splitlines() if line.startswith(b"frame=")]
            assert frames[-1]==54000
        print("2 exported synthetic hourly MKVs independently decoded, 108000 frames")
    extra=package/"额外记录.txt"
    extra.write_text("unexpected")
    run(*verify,fail=True)
    extra.unlink()
    next(package.rglob("*.mkv")).write_bytes(b"altered")
    run(*verify,fail=True)
    restored=d/"新库"
    run("restore-backup",backup,h,restored)
    assert run("video-index",restored,"e","t",1)==index
    moved=d/"迁移后"/name
    moved.parent.mkdir()
    (d/"原片暂离线").rename(moved)
    assert run("video-reference",moved,3599250000,3601000000)==index
    (moved/"segment-000001.mkv").write_bytes(b"damaged")
    run("video-reference",moved,3599250000,3601000000,fail=True)
    assert run("video-index",restored,"e","t",1)==index
    print("Video reference, idempotency, offline export, restore, relocation and mismatch checks passed")

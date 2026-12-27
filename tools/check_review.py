"""Read a local build, test a disposable review set, never send any material."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

if not __debug__:
    raise RuntimeError("Enable assertions")
cli = Path(sys.argv[1]).resolve(strict=True) / "ccb-archive-cli.exe"


def run(*args, refuse=False):
    result = subprocess.run([cli, *map(str,args)], capture_output=True, timeout=30,
                            creationflags=subprocess.CREATE_NO_WINDOW)
    if refuse:
        assert result.returncode and json.loads(result.stderr)["error"]
        return
    assert result.returncode == 0, result.stderr.decode(errors="replace")
    return json.loads(result.stdout)


with tempfile.TemporaryDirectory(prefix="ccb-review-check-") as tmp:
    base = Path(tmp)
    root, out = base / "档案", base / "脱离 原库"
    source = base / "PRIVATE_FILENAME.txt"
    run("init", root)
    run("contest", root, "qa", "PRIVATE_CONTEST")
    args = (root, "qa", "task")
    run("task", *args, "test", "PRIVATE_TITLE")
    source.write_bytes(b"PRIVATE_WITHDRAWN")
    received = run("receive", root, "qa", "note", source)
    run("file-material", *args, received["id"], "file", 0)
    run("unfile", *args, 1, "undo", 1)
    data = "PRIVATE_BEFORE\r\nvalid text\r\nPRIVATE_PERSON\r\nCookie: PRIVATE_HEADER\r\n说明\r\nPRIVATE_AFTER"
    source.write_bytes(data.encode("utf-8-sig"))
    original = run("import", *args, "attachment", source, "text", 2)
    source.write_bytes(b"PRIVATE_BINARY\0")
    run("import", *args, "artifact", source, "binary", 3)
    run("import", *args, "screenshot", source, "pic", 4)
    source.write_bytes(b"X" * 98305)
    run("import", *args, "report", source, "large", 5)
    row = run("snapshot", root)["tasks"][0]
    def options(items):
        return json.dumps(dict(head=row["head"],items=items))
    selection = options([{"revision":1},{"revision":3,"first":2,"last":5,"hide":[3]},{"revision":4}])
    preview = run("preview-review", *args, selection)
    assert "PRIVATE_" not in json.dumps(preview)
    assert preview["texts"] == {"3":"valid text\n[已隐藏]\n[已隐藏]\n说明\n"}
    reasons = {item["reason"] for item in preview["manifest"]["excluded"]}
    assert reasons == {"not-text","withdrawn","restricted","unselected"}
    run("preview-review", *args, options([{"revision":6}]), refuse=True)
    run("preview-review", *args, options([{"revision":3,"hide":[2,2]}]), refuse=True)
    saved = root / row["path"] / original["relative_path"]
    intact = saved.read_bytes()
    saved.write_bytes(bytes([intact[0]^1])+intact[1:])
    run("export-review", *args, selection, preview["preview"], out, refuse=True)
    assert not out.exists()
    saved.write_bytes(intact)
    digest = run("export-review", *args, selection, preview["preview"], out)["manifest_sha256"]
    assert saved.read_bytes() == intact
    root.rename(base / "离线")
    source.unlink()
    manifest = out / "review-package.json"
    raw = manifest.read_bytes()
    assert hashlib.sha256(raw).hexdigest() == digest
    assert json.loads(raw) == preview["manifest"]
    assert {x.name for x in out.iterdir()} == {"review-package.json", "r00000003.txt"}
    content = (out / "r00000003.txt").read_bytes()
    assert content == preview["texts"]["3"].encode() and b"PRIVATE_" not in raw + content
    assert run("verify-review", out, digest)["verified_files"] == 1
    run("verify-review", out, "0"*64, refuse=True)
    for key, value in [("revision",7),("volume",0),("scope","unexpected")]:
        modified = json.loads(raw)
        modified[key] = value
        blob = json.dumps(modified).encode()
        manifest.write_bytes(blob)
        run("verify-review", out, hashlib.sha256(blob).hexdigest(), refuse=True)
    manifest.write_bytes(raw)
    assert run("verify-review", out, digest)["verified_files"] == 1
    print("Review set: 6 revisions, withdrawals, exclusion reasons, BOM/CRLF, exact preview, offline verification and tamper rejection passed")

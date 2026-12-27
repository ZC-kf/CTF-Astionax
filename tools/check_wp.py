"""A10. Exercise an isolated CLI build with a non-private QA screenshot."""
import base64
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile

if not __debug__:
    raise RuntimeError("Enable assertions")
cli = Path(sys.argv[1]).resolve(strict=True) / "ccb-archive-cli.exe"
source = Path(sys.argv[2]).resolve(strict=True)
png = source.read_bytes()
assert png.startswith(b"\x89PNG\r\n\x1a\n") and len(png) <= 16 * 1024 * 1024


def run(*args, fail=False):
    result = subprocess.run([cli, *map(str, args)], capture_output=True,
                            creationflags=subprocess.CREATE_NO_WINDOW, timeout=30)
    if fail:
        assert result.returncode and json.loads(result.stderr)["error"]
        return
    assert result.returncode == 0, result.stderr.decode("utf-8", errors="replace")
    return json.loads(result.stdout)


def hashes(folder):
    return {p.relative_to(folder): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in folder.rglob("*") if p.is_file()}


with tempfile.TemporaryDirectory(prefix="ccb-wp-") as tmp:
    base = Path(tmp)
    root, out = base / "档案 库", base / "单题"
    run("init", root)
    run("contest", root, "e", "核验")
    run("task", root, "e", "one", "资料", "同名题")
    run("task", root, "e", "two", "资料", "同名题")
    paths = {row["task"]: Path(row["path"]) for row in run("snapshot", root)["tasks"]}
    assert len(paths) == 2 and paths["one"] != paths["two"]
    card = root / paths["one"]
    untouched = root / paths["two"]
    other = hashes(untouched)
    wp = card / "10-WP"
    draft, history = wp / "WP材料底稿.md", wp / "底稿历史"
    formal = wp / "WP正式版.md"
    private = b'\xef\xbb\xbf# Handwritten\r\nDO_NOT_RENDER_PRIVATE_NOTE\r\n'
    formal.write_bytes(private)
    first = draft.read_bytes()
    assert "尚无已入档材料" in first.decode()
    note = base / "留档.txt"
    note.write_text("DO_NOT_RENDER_BODY", encoding="utf-8")
    task = (root, "e", "one")
    run("tool-report", *task, "btfly", "r1", "p1", "confirmed", note, "obs", 0)
    run("receipt-proof", *task, "p1", "already-solved", "platform-export", "-", note, "proof", 1)
    earlier = draft.read_bytes()
    old_head = run("status", *task)["head"]
    assert "此前已解" in earlier.decode() and "本次正确" not in earlier.decode()
    capture = base / "本机 截图.png"
    capture.write_bytes(png)
    add = ("import", *task, "screenshot", capture, "image", 2)
    saved = run(*add)
    current = draft.read_bytes()
    assert current != earlier and saved["relative_path"] in current.decode()
    assert (card / saved["relative_path"]).read_bytes() == png
    assert (history / (hashlib.sha256(earlier).hexdigest()+".md")).read_bytes() == earlier
    assert (history / (hashlib.sha256(first).hexdigest()+".md")).read_bytes() == first
    expected = hashes(wp)
    assert run(*add) == saved and hashes(wp) == expected
    run("rebuild", root)
    run("rebuild", root)
    assert hashes(wp) == expected and formal.read_bytes() == private
    assert hashes(untouched) == other
    html = base / "材料.html"
    run("wp-file", *task, old_head, html, fail=True)
    assert not html.exists()
    head = run("status", *task)["head"]
    page = run("wp-file", *task, head, html)
    assert page["screenshots"] == 1 and page["omitted"] == 0
    body = html.read_bytes()
    assert hashlib.sha256(body).hexdigest() == page["sha256"]
    assert body.count(base64.b64encode(png)) == 1 and b"DO_NOT_RENDER" not in body
    assert saved["relative_path"].encode() in body and "此前已解".encode() in body
    run("wp-file", *task, head, html, fail=True)
    assert html.read_bytes() == body
    digest = run("export", *task, out)["manifest_sha256"]
    backup, restored = base / "整库", base / "恢复 库"
    backup_hash = run("backup", root, backup)["manifest_sha256"]
    root.rename(base / "原库 离线")
    capture.unlink()
    note.unlink()
    run("verify-export", out, digest)
    assert (out / "10-WP" / formal.name).read_bytes() == private
    assert (out / saved["relative_path"]).read_bytes() == png
    run("restore-backup", backup, backup_hash, restored)
    assert hashes(restored / paths["one"] / "10-WP") == expected
    assert run("status", restored, "e", "one")["head"] == head
    print("A10 passed: PNG, idempotent draft, handwritten bytes, history, same-title isolation, stale-head rejection, offline copy and restore")

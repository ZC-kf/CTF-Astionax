"""Verify a temporary installation against an independently pinned local ZIP. No package code runs."""
from pathlib import Path
import ctypes
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import zipfile

if not __debug__:
    raise RuntimeError("Enable Python assertions")
source=Path(sys.argv[1]).resolve(strict=True)
digest=sys.argv[2]
version=source.stem
checker=Path(__file__).resolve().with_name("verify-package.ps1")
shells=["pwsh.exe","powershell.exe"]
assert all(shutil.which(s) for s in shells)
assert hashlib.sha256(source.read_bytes()).hexdigest().upper()==digest.upper()

def verify(install=None,expected=version,reason=None):
    for shell in shells:
        args=[shell,"-NoProfile","-NonInteractive","-File",str(checker),"-Archive",str(source),
              "-ExpectedSHA256",digest,"-ExpectedVersion",expected]
        if install:
            args+=["-InstalledDirectory",str(install)]
        result=subprocess.run(args,capture_output=True,timeout=45,creationflags=subprocess.CREATE_NO_WINDOW)
        if reason:
            assert result.returncode and reason.encode() in result.stderr,(shell,reason,result.stderr[:450])
        else:
            assert not result.returncode and b"Executed" in result.stdout,(shell,result.stderr[:450])
            if install:
                assert b"InstalledFiles" in result.stdout and b"7" in result.stdout

verify()
verify(expected="CCB-win64-dev-20200101-000000",reason="Version mismatch")
with tempfile.TemporaryDirectory(prefix="ccb-install-") as tmp:
    root=Path(tmp)/"迁移位置 带空格"
    root.mkdir()
    with zipfile.ZipFile(source) as z:
        for f in z.infolist():
            assert f.filename==Path(f.filename).name and not f.is_dir()
            with (root/f.filename).open("xb") as out:
                out.write(z.read(f))
    pinned=hashlib.sha256((root/"manifest.json").read_bytes()).hexdigest().upper()
    def stage(reason=None,expected=version):
        args=["pwsh.exe","-NoProfile","-NonInteractive","-File",str(checker.with_name("check.ps1")),
              "-Directory",str(root),"-ExpectedVersion",expected,"-ExpectedManifestSHA256",pinned]
        result=subprocess.run(args,capture_output=True,timeout=45,creationflags=subprocess.CREATE_NO_WINDOW)
        if reason:
            assert result.returncode and reason.encode() in result.stderr,(reason,result.stderr[:450])
        else:
            assert not result.returncode,result.stderr[:450]
    stage()
    stage("Unexpected package version",expected="CCB-win64-dev-20200101-000000")
    verify(root)
    extra=root/".env"
    extra.write_bytes(b"temporary")
    def attributes(file,flags):
        assert ctypes.windll.kernel32.SetFileAttributesW(str(file),flags)
    attributes(extra,2)
    stage("Unexpected contents")
    verify(root,reason="Unexpected installation contents")
    attributes(extra,128)
    extra.unlink()
    manual=root/"DESKTOP.md"
    attributes(manual,2)
    stage("Unexpected file")
    verify(root,reason="Unsafe installation entry")
    attributes(manual,128)
    with open(str(manual)+":private-marker","wb") as f:
        f.write(b"test")
    stage("Unexpected data stream")
    verify(root,reason="Unexpected data stream")
    original=manual.read_bytes()
    manual.unlink()
    manual.write_bytes(bytes([original[0]^1])+original[1:])
    stage("Mismatch in DESKTOP.md")
    verify(root,reason="Installation hash mismatch")
    # Changing both the local file and its local manifest still must not pass.
    manifest=root/"manifest.json"
    before=manifest.read_bytes()
    meta=json.loads(before)
    entry=next(v for v in meta["files"] if v["name"]=="DESKTOP.md")
    new_hash=hashlib.sha256(manual.read_bytes()).hexdigest().upper()
    assert before.count(entry["sha256"].encode())==1
    changed=before.replace(entry["sha256"].encode(),new_hash.encode())
    assert len(changed)==len(before) and changed!=before
    manifest.write_bytes(changed)
    verify(root,reason="Installation hash mismatch")
    manual.write_bytes(original)
    verify(root,reason="Installation hash mismatch")
    stage("Manifest digest mismatch")
    manifest.write_bytes(before)
    stage()
    verify(root)
    # An OS origin marker must survive verification. Never alter any existing marker.
    origin=str(manual)+":Zone.Identifier"
    marker=b"[ZoneTransfer]\r\nZoneId=3\r\n"
    with open(origin,"xb") as stream:
        stream.write(marker)
    stage("Unexpected data stream")
    verify(root)
    with open(origin,"rb") as stream:
        assert stream.read()==marker
    assert len(list(root.iterdir()))==7
assert hashlib.sha256(source.read_bytes()).hexdigest().upper()==digest.upper()
print("Staging and installation passed: dual-shell version, relocated copy, hidden extra, hidden file, named stream, changed bytes, modified manifest, restored copy")

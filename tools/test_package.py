"""Negative tests for the external verifier. Never extract or execute package data."""
import hashlib
import json
import shutil
import subprocess
import sys
import tempfile
import warnings
import zipfile
from pathlib import Path

if not __debug__:
    raise RuntimeError("Enable Python assertions")
source=Path(sys.argv[1]).resolve(strict=True)
checker=Path(__file__).resolve().with_name("verify-package.ps1")
digest=sys.argv[2]
shells=[cmd for cmd in ("pwsh.exe","powershell.exe") if shutil.which(cmd)]
assert len(shells)==2
assert hashlib.sha256(source.read_bytes()).hexdigest().lower()==digest.lower()
def run(shell,archive,expected,why=None):
    result=subprocess.run([shell,"-NoProfile","-NonInteractive","-File",str(checker),"-Archive",str(archive),"-ExpectedSHA256",expected,"-ExpectedVersion",source.stem],
                          capture_output=True,timeout=30)
    if why:
        assert result.returncode!=0 and why.encode() in result.stderr,(why,result.stderr[:600])
    else:
        assert result.returncode==0 and b"Executed" in result.stdout,(shell,result.stderr[:600])
with zipfile.ZipFile(source) as z:
    files=[(e.filename,z.read(e)) for e in z.infolist()]
assert len(files)==7
with tempfile.TemporaryDirectory(prefix="ccb-zip-test-") as folder:
    base=Path(folder)
    for shell in shells:
        run(shell,source,digest)
        run(shell,source,"0"*64,"SHA-256 mismatch")
    for idx,(kind,reason) in enumerate([
        ("extra","number of archive entries"),
        ("duplicate","duplicate archive entry"),
        ("nested","nested or duplicate"),
        ("link","directory or link"),
        ("hidden","Hidden, system"),
        ("field","Invalid manifest schema"),
        ("repeat","Invalid manifest schema"),
        ("size","Invalid manifest schema"),
        ("version","Version mismatch"),
        ("tamper","Manifest mismatch"),
        ("missing","number of archive entries"),
    ]):
        archive=base/f"{idx} 压缩包.zip"
        with zipfile.ZipFile(archive,"x",compression=zipfile.ZIP_STORED) as z:
            for name,data in files:
                if name=="manifest.json" and kind in {"field","repeat","size","version"}:
                    meta=json.loads(data)
                    if kind=="field":meta["extra"]="test"
                    if kind=="size":meta["files"][0]["size"]=str(meta["files"][0]["size"])
                    if kind=="version":meta["version"]="CCB-win64-dev-20200101-000000"
                    data=json.dumps(meta).encode()
                    if kind=="repeat":data=data.replace(b'"scope":',b'"scope":"local-development","scope":')
                if name=="DESKTOP.md":
                    if kind=="hidden":
                        name=zipfile.ZipInfo(name)
                        name.external_attr=2
                    if kind=="duplicate":name="check.ps1"
                    if kind=="nested":name="../DESKTOP.md"
                    if kind=="link":
                        name=zipfile.ZipInfo(name)
                        name.create_system=3
                        name.external_attr=0o120777<<16
                    if kind=="tamper":data=bytes([data[0]^1])+data[1:]
                    if kind=="missing":continue
                with warnings.catch_warnings():
                    warnings.simplefilter("ignore",UserWarning)
                    z.writestr(name,data)
            if kind=="extra":z.writestr(".env",b"not-a-credential")
        changed=hashlib.sha256(archive.read_bytes()).hexdigest()
        for shell in shells:run(shell,archive,changed,reason)
        archive.unlink()
    assert not list(base.iterdir())
assert hashlib.sha256(source.read_bytes()).hexdigest().lower()==digest.lower()
print("Verified original and rejected twelve invalid variants on",", ".join(shells))

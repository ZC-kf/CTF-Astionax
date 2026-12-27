"""Cross-check only the local QA artifacts for one build. Does not launch any package code."""
from pathlib import Path
import hashlib
import json
import math
import re
import struct
import sys

if not __debug__:
    raise RuntimeError("Enable assertions")
root = Path(__file__).resolve().parent.parent
version, sha, matrix = sys.argv[1:]
assert re.fullmatch(r"CCB-win64-dev-[0-9]{8}-[0-9]{6}",version)
assert re.fullmatch("[A-F0-9]{64}",sha)
package = root/"dist"/(version+".zip")
proof = root/"target"/"ui-qa"/version
record = Path(matrix).read_text(encoding="utf-8")
assert hashlib.sha256(package.read_bytes()).hexdigest().upper() == sha
assert sha in record and package.name in record and f"{package.stat().st_size:,} 字节" in record
assert re.findall(r"^\| A(\d{2}) ",record,re.M) == [f"{i:02}" for i in range(1,15)]
assert (package.with_suffix(".verify.ps1")).exists()
assert package.with_suffix(".zip.sha256").read_text().strip() == sha
files = set(re.findall(r"([a-zA-Z0-9_-]+\.(?:png|json|py|ps1))\b",record))
for name in sorted(files):
    item = (root/"tools" if name.endswith((".py",".ps1")) else proof)/name
    assert item.is_file() and not item.is_symlink(),name


def data(name):
    return json.loads((proof/(name+".json")).read_text(encoding="utf-8-sig"))


def timing(name, key, count):
    obj = data(name)
    values = sorted(obj[key])
    assert len(values)==count and values[math.ceil(.95*count)-1]==obj["p95_ms"]
    assert f'{obj["p95_ms"]} ms' in record
    return obj


images = 0
for item in proof.iterdir():
    assert item.is_file() and not item.is_symlink()
    assert item.stat().st_mtime_ns >= package.stat().st_mtime_ns, f"older than package: {item.name}"
    if item.suffix==".png":
        header = item.read_bytes()[:24]
        assert header[:8] == b"\x89PNG\r\n\x1a\n" and min(struct.unpack(">II",header[16:])) > 0
        images += 1
    else:
        assert item.suffix==".json"
        data(item.stem)
moves=data("relocation")
assert moves["package"]==version and moves["sha256"]==sha and moves["copies_verified"]==2
assert [row["reopened"] for row in moves["starts"]]==[False,True,False] and moves["independent_ids"]
assert all(all(row[k]==0 for k in ("tasks","contests","materials")) for row in moves["starts"])
boots=data("startup")
for key in ("initial","recovered"):
    assert boots[key]["exit"]==0 and boots[key]["phases"][-1]=="ready"
    assert f'{boots[key]["snapshot_ms"]} ms' in record
assert boots["damaged"]["exit"]!=0 and boots["damaged"]["phases"]==["scan","verify"]
assert timing("latency","latencies_ms",20)["lines"]==10000
multi=timing("multi-watch","ms",40)
assert multi["total_lines"]==10000 and multi["all_bytes_verified"] and multi["partial_restart_verified"]
assert f'{multi["reopen_ms"]} ms' in record
pair=data("resource-pair")["tests"]
burst=data("burst")
assert [r["watch"] for r in pair]==[False,True]
assert len({r["source_sha256"] for r in [*pair,burst]})==1
assert burst["samples"][-1]["outstanding"]==0 and burst["samples"][-1]["confirmed"]==10000
assert burst["confirmed_gap_peak"]==max(s["outstanding"] for s in burst["samples"])
assert burst["prior_ack_gap_peak"]==max(s["prior_ack_gap"] for s in burst["samples"])
assert sorted(burst["delays_ms"])[37]==burst["snapshot_p95_ms"]
assert f'{burst["snapshot_p95_ms"]} ms' in record
for key in ["first_snapshot_ms","cpu_ms","peak_rss_bytes","read_bytes","write_bytes","archive_growth_bytes","revisions"]:
    assert "| "+" | ".join(f"{row[key]:,}" for row in pair)+" |" in record,key
print(f"{version} | 14 rows | {images} PNG headers | {len(list(proof.glob('*.json')))} JSON reports | {len(files)} referenced files | {sha}")

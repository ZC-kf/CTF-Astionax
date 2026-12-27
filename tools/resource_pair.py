"""Compare the same synthetic source writes with the helper idle or watching.
Windows only. Samples the child process, never the rest of the machine.
"""
import ctypes as ct
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

if not __debug__:
    raise RuntimeError("Enable Python assertions")

bin_dir = Path(sys.argv[1]).resolve(strict=True)
host = bin_dir / "ccb-archive-host.exe"
cli = bin_dir / "ccb-archive-cli.exe"
kernel = ct.WinDLL("kernel32", use_last_error=True)
psapi = ct.WinDLL("psapi", use_last_error=True)
u64 = ct.c_uint64


class Memory(ct.Structure):
    _fields_ = [("cb", ct.c_uint32), ("faults", ct.c_uint32)] + [
        (name, ct.c_size_t) for name in (
            "peak", "rss", "paged_peak", "paged", "nonpaged_peak",
            "nonpaged", "pagefile", "pagefile_peak"
        )
    ]


def sample(proc):
    handle = ct.c_void_p(int(proc._handle))
    times = (u64 * 4)()
    io = (u64 * 6)()
    mem = Memory()
    mem.cb = ct.sizeof(mem)
    if not kernel.GetProcessTimes(handle, *(ct.byref(times, 8*i) for i in range(4))):
        raise ct.WinError(ct.get_last_error())
    if not kernel.GetProcessIoCounters(handle, ct.byref(io)):
        raise ct.WinError(ct.get_last_error())
    if not psapi.GetProcessMemoryInfo(handle, ct.byref(mem), mem.cb):
        raise ct.WinError(ct.get_last_error())
    return dict(cpu_ms=(times[2]+times[3])/10000, rss=mem.rss, peak=mem.peak,
                read_bytes=io[3], write_bytes=io[4])


def invoke(*args):
    p = subprocess.run(args, capture_output=True, check=True, timeout=20,
                       creationflags=subprocess.CREATE_NO_WINDOW)
    return json.loads(p.stdout)


def wait_until(deadline):
    time.sleep(max(0, deadline-time.monotonic()))


def burst_load(log, request):
    # Track the difference between complete lines written and the last confirmed
    # archival cursor. This is an upper bound, not an internal queue measurement.
    from bisect import bisect_right
    offsets = [0]
    sent = []
    delays = []
    samples = []
    started = time.monotonic()
    cursor = 0
    for step in range(120):
        stamp = time.monotonic()
        if step < 40:
            block = bytearray()
            for j in range(step*250, step*250+250):
                line = f"本地记录 {j} 数据核验\n".encode()
                block.extend(line)
                offsets.append(offsets[-1]+len(line))
            with log.open("ab") as f:
                f.write(block)
            sent.append(time.monotonic())
        state = request("snapshot")
        read_at = time.monotonic()
        watcher, = state["watchers"]
        result = watcher["status"]
        assert not result.get("error") and cursor <= result["to"] <= offsets[-1]
        before = bisect_right(offsets, cursor)-1
        cursor = result["to"]
        after = bisect_right(offsets, cursor)-1
        assert offsets[after] == cursor
        assert state["tasks"][0]["revision"] == result["revision"]
        while len(delays) < len(sent) and (len(delays)+1)*250 <= after:
            delays.append(round((read_at-sent[len(delays)])*1000))
        samples.append(dict(at_ms=round((read_at-started)*1000), written=len(offsets)-1,
                            confirmed=after, outstanding=len(offsets)-1-after,
                            prior_ack_gap=len(offsets)-1-before, bytes_unconfirmed=offsets[-1]-cursor))
        if len(delays) == 40:
            break
        wait_until(stamp+.10)
    assert len(delays) == 40 and samples[-1]["outstanding"] == 0
    return dict(batches=40, lines_per_batch=250, snapshot_p95_ms=sorted(delays)[37],
                confirmed_gap_peak=max(s["outstanding"] for s in samples),
                prior_ack_gap_peak=max(s["prior_ack_gap"] for s in samples),
                delays_ms=delays, samples=samples)


def run(watching, burst=False):
    with tempfile.TemporaryDirectory(prefix="ccb-load-") as tmp:
        root = Path(tmp) / "本机 归档"
        log = Path(tmp) / "归档源.log"
        log.touch()
        wid = invoke(cli, "init", root)["workspace_id"]
        invoke(cli, "contest", root, "local", "归档读写检查")
        invoke(cli, "task", root, "local", "t", "记录", "本地归档")

        def request(*args):
            return invoke(host, "request", wid, *args)

        def storage():
            return sum(f.stat().st_size for f in root.rglob("*") if f.is_file())

        proc = subprocess.Popen([host, "serve", root, wid],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            start = time.monotonic()
            while True:
                try:
                    request("ping")
                    break
                except subprocess.CalledProcessError:
                    if proc.poll() is not None or time.monotonic()-start > 15:
                        raise
                    time.sleep(.08)
            assert request("snapshot")["tasks"][0]["revision"] == 0
            first_ms = round((time.monotonic()-start)*1000)
            if watching:
                request("watch", "local", "t", "note", "load", log)
            size = storage()
            initial = sample(proc)
            begin = time.monotonic()
            metrics = {}
            if burst:
                metrics = burst_load(log, request)
            else:
                for i in range(10):
                    wait_until(begin + i)
                    with log.open("ab") as out:
                        out.write("".join(f"本地记录 {j} 数据核验\n" for j in range(i*1000, i*1000+1000)).encode())
                    wait_until(begin + i + .80)
                    request("snapshot")
                wait_until(begin + 11)
            end = sample(proc)
            elapsed = time.monotonic()-begin
            growth = storage()-size
            snapshot = request("snapshot")["tasks"][0]
            if watching:
                src = root / snapshot["path"]
                items = request("timeline", "local", "t", "0")["items"]
                assert b"".join((src / r["path"]).read_bytes() for r in reversed(items)) == log.read_bytes()
            else:
                assert snapshot["revision"] == 0
            request("shutdown")
            assert proc.wait(timeout=10) == 0
            return dict(**metrics, watch=watching, first_snapshot_ms=first_ms, wall_ms=round(elapsed*1000),
                        revisions=snapshot["revision"], source_bytes=log.stat().st_size,
                        source_sha256=hashlib.sha256(log.read_bytes()).hexdigest(),
                        archive_growth_bytes=growth, peak_rss_bytes=end["peak"], rss_start_bytes=initial["rss"],
                        rss_end_bytes=end["rss"], **{k:end[k]-initial[k] for k in ("cpu_ms","read_bytes","write_bytes")})
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()


if len(sys.argv) > 2:
    assert sys.argv[2:] == ["--burst"]
    row = run(True, True)
    report = Path("target/ui-qa") / bin_dir.name / "burst.json"
    report.parent.mkdir(parents=True, exist_ok=True)
    with report.open("x", encoding="utf-8") as out:
        json.dump(row, out, indent=2)
    print({k:v for k,v in row.items() if k not in ("samples","delays_ms")})
    sys.exit(0)

rows = [run(False),run(True)]
assert rows[0]["source_sha256"] == rows[1]["source_sha256"]
data = dict(process="archive-host", sources=1, lines=10000, snapshots=10,
            io="process I/O transfer counts, not physical disk writes", tests=rows)
report = Path("target/ui-qa") / bin_dir.name / "resource-pair.json"
report.parent.mkdir(parents=True, exist_ok=True)
report.write_text(json.dumps(data,indent=2)+"\n",encoding="utf-8")
print(data)

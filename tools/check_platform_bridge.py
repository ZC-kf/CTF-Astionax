"""离线 E2E：平台桥 + 模拟 XCTF/AD 上游 + CTFd 兼容读题/附件/提交 + 推送 + MCP。
用法: python tools/check_platform_bridge.py [python.exe]
"""
import base64, ctypes, importlib.util, json, os, sqlite3, subprocess, sys, tempfile, threading, time, urllib.parse, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PY = sys.argv[1] if len(sys.argv) > 1 else sys.executable
HERE = Path(__file__).resolve().parent
BRIDGE = Path(os.environ.get("CCB_BRIDGE_DIR", str(HERE / "bridge")))
if not (BRIDGE / "platform_bridge.py").is_file():
    print("SKIP: 未找到平台桥脚本；设置 CCB_BRIDGE_DIR 指向含 platform_bridge.py 的目录后重跑")
    raise SystemExit(0)
TOKEN = "test-session-token-123456"
LOCAL = "ccb-local-bridge-test"
PORT = 17891
UP = 17892
state = {"attempts": []}

class Upstream(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def _json(self, obj, code=200):
        raw=json.dumps(obj).encode(); self.send_response(code); self.send_header("Content-Type","application/json"); self.send_header("Content-Length",str(len(raw))); self.end_headers(); self.wfile.write(raw)
    def _ok(self):
        return (self.headers.get("Authorization") == f"JWT {TOKEN}" and TOKEN in self.headers.get("Cookie",""))
    def do_GET(self):
        if not self._ok():
            return self._json({"detail":"unauthorized"},403)
        if self.path.rstrip('/').endswith("/base"):
            return self._json({"data":{"race_name":"模拟 XCTF 比赛"}})
        if self.path.startswith("/api/ct/web/jeopardy_race/race/demo/checkpoints/?direction"):
            return self._json({"data":{"list":[{"resource_id":"a1","name":"简单题A","direction":"Web","is_solved":False},{"resource_id":"b2","name":"困难题B","direction":"Pwn","is_solved":True}]}})
        if self.path.rstrip('/').endswith("/checkpoints/a1"):
            return self._json({"data":{"name":"简单题A","desc":"请查看附件","attachment":{"name":"hello.txt","url":"/files/a1/hello.txt"}}})
        if self.path.rstrip('/').endswith("/checkpoints/b2"):
            return self._json({"data":{"name":"困难题B","desc":"已解题目","attachment":{"name":"b2.txt","url":"/files/b2/b2.txt"}}})
        if self.path == "/files/a1/hello.txt":
            raw=b"flag{hello_bridge}\n"; self.send_response(200); self.send_header("Content-Length",str(len(raw))); self.end_headers(); self.wfile.write(raw); return
        if self.path == "/files/b2/b2.txt":
            raw=b"b2\n"; self.send_response(200); self.send_header("Content-Length",str(len(raw))); self.end_headers(); self.wfile.write(raw); return
        self._json({"detail":"not found"},404)
    def do_POST(self):
        if not self._ok(): return self._json({"detail":"unauthorized"},403)
        n=int(self.headers.get("Content-Length","0")); body=json.loads(self.rfile.read(n).decode())
        state["attempts"].append(body)
        flag=body.get("flag") or body.get("answer") or body.get("submission")
        st="correct" if flag=="flag{hello_bridge}" else "incorrect"
        return self._json({"data":{"status":st,"message":"mock"}})

up=ThreadingHTTPServer(("127.0.0.1",UP),Upstream); threading.Thread(target=up.serve_forever,daemon=True).start()

def req(url, method="GET", payload=None, token=LOCAL):
    data=json.dumps(payload).encode() if payload is not None else None
    r=urllib.request.Request(url,data=data,headers={"Authorization":f"Token {token}","Content-Type":"application/json"},method=method)
    with urllib.request.urlopen(r,timeout=20) as resp: return json.loads(resp.read().decode())

with tempfile.TemporaryDirectory(prefix="ccb-bridge-test-") as td:
    tmp=Path(td); data=tmp/"data"
    cmd=[PY,str(BRIDGE/"platform_bridge.py"),"serve","--port",str(PORT),"--data-dir",str(data),"--token",LOCAL,
         "--race-url",f"http://127.0.0.1:{UP}/page/mg/ct/contest/flag/demo/ContestPage","--session-token",TOKEN,"--submit-path","/api/ct/web/jeopardy_race/race/demo/checkpoints/{rid}/answer/","--interval","2"]
    proc=subprocess.Popen(cmd,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True)
    try:
        base=f"http://127.0.0.1:{PORT}"
        for _ in range(80):
            try:
                if req(base+"/health")["ok"]: break
            except Exception: time.sleep(0.25)
        else: raise AssertionError("bridge not up")
        # wait first upstream fetch
        for _ in range(80):
            lst=req(base+"/api/v1/challenges?per_page=500")
            if len(lst.get("data",[]))>=2: break
            time.sleep(0.25)
        rows=lst["data"]; assert len(rows)==2, rows
        assert {r["name"] for r in rows}=={"简单题A","困难题B"}
        stx=req(base+"/api/bridge/status"); covx=stx["source"]["coverage"]
        assert stx["source"]["kind"]=="xctf", stx["source"]
        assert covx["total"]==2 and covx["listed"]==2 and covx["details_ok"]==2 and covx["attachments_ok"]==2 and covx["attachments_failed"]==0 and covx["solved_count"]==1, covx
        a=next(r for r in rows if r["name"]=="简单题A")
        det=req(base+f"/api/v1/challenges/{a['id']}")["data"]
        assert det["description"]=="请查看附件" and det["files"], det
        # attachment download
        fr=urllib.request.urlopen(urllib.request.Request(det["files"][0],headers={"Authorization":f"Token {LOCAL}"}),timeout=10)
        assert fr.read()==b"flag{hello_bridge}\n"
        # solves
        me=req(base+"/api/v1/users/me"); assert me["data"]["id"]==1
        solved=req(base+"/api/v1/users/me/solves")["data"]; assert any(s["challenge"]["name"]=="困难题B" for s in solved), solved
        # attempt correct / wrong / already
        r1=req(base+"/api/v1/challenges/attempt","POST",{"challenge_id":a["id"],"submission":"flag{hello_bridge}"})
        assert r1["data"]["status"]=="correct", r1
        r2=req(base+"/api/v1/challenges/attempt","POST",{"challenge_id":a["id"],"submission":"flag{hello_bridge}"})
        assert r2["data"]["status"]=="already_solved", r2
        assert state["attempts"] and state["attempts"][0]["flag"]=="flag{hello_bridge}"
        wrong=next(r for r in rows if r["name"]=="简单题A")
        # push import via HTTP
        imp=req(base+"/api/bridge/import","POST",{"challenges":[{"name":"外部Agent题C","category":"misc","description":"来自外部 Agent","value":300,"files":[{"name":"c.txt","base64":base64.b64encode(b"external-c").decode()}]}]})
        assert imp["ok"] and "外部Agent题C" in imp["imported"], imp
        lst2=req(base+"/api/v1/challenges?per_page=500")["data"]; assert len(lst2)==3, lst2
        c=next(r for r in lst2 if r["name"]=="外部Agent题C"); d=req(base+f"/api/v1/challenges/{c['id']}")["data"]; assert d["files"]
        # MCP pair over stdio
        mcp=subprocess.Popen([PY,str(BRIDGE/"mcp_ingest.py"),"--bridge",base,"--token",LOCAL],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,encoding="utf-8")
        init={"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","clientInfo":{"name":"test","version":"1"}}}
        mcp.stdin.write(json.dumps(init)+"\n"); mcp.stdin.flush(); line=mcp.stdout.readline(); assert json.loads(line)["result"]["serverInfo"]["name"]=="ccb-platform-bridge"
        call={"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"bridge_status","arguments":{}}}
        mcp.stdin.write(json.dumps(call)+"\n"); mcp.stdin.flush(); res=json.loads(mcp.stdout.readline())["result"]; assert not res["isError"] and "challenge_count" in res["content"][0]["text"]
        impcall={"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"import_challenges","arguments":{"challenges":[{"name":"MCP题D"}]}}}
        mcp.stdin.write(json.dumps(impcall)+"\n"); mcp.stdin.flush(); res=json.loads(mcp.stdout.readline())["result"]; assert '"MCP题D"' in res["content"][0]["text"], res
        mcp.stdin.close()
        # status has no token leak
        st=req(base+"/api/bridge/status"); blob=json.dumps(st,ensure_ascii=False)
        assert TOKEN not in blob and TOKEN not in json.dumps(req(base+"/api/bridge/config"),ensure_ascii=False)
        print("PASS platform bridge E2E: XCTF mock -> CTFd API list/detail/files/solves/attempt; push import; MCP import; token redacted")
    finally:
        proc.terminate()
        try: proc.wait(timeout=5)
        except Exception: proc.kill()
        up.shutdown()


# ======================= 第二段：source=ctfd 上游适配 =======================
CTFD_TOKEN = "ctfd-api-token-abcdef987654"
CTFD_PORT = 17894
CTFD_UP = 17893
ctfd_state = {"attempts": [], "list_pages": []}


class CtfdUpstream(BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def _json(self, obj, code=200):
        raw = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def _authed(self):
        return self.headers.get("Authorization") == f"Token {CTFD_TOKEN}"

    def do_GET(self):
        p = urllib.parse.urlparse(self.path)
        if p.path.startswith("/files/"):
            if not self._authed():
                return self._json({"message": "unauthorized"}, 403)
            if p.path == "/files/ctfd/a.txt":
                raw = b"ctfd-attachment-A\n"
                self.send_response(200); self.send_header("Content-Length", str(len(raw))); self.end_headers(); self.wfile.write(raw); return
            if p.path == "/files/ctfd/b.txt":
                raw = b"ctfd-attachment-B\n"
                self.send_response(200); self.send_header("Content-Length", str(len(raw))); self.end_headers(); self.wfile.write(raw); return
            return self._json({"message": "not found"}, 404)
        if not self._authed():
            return self._json({"message": "unauthorized"}, 403)
        if p.path == "/api/v1/challenges":
            qs = urllib.parse.parse_qs(p.query)
            page = int((qs.get("page") or ["1"])[0] or 1)
            ctfd_state["list_pages"].append(page)
            if page == 1:
                return self._json({"success": True, "data": [
                    {"id": 101, "name": "CTFd简单题", "category": "Web", "value": 100, "solved_by_me": False},
                    {"id": 102, "name": "CTFd已解题", "category": "Pwn", "value": 200, "solved_by_me": True},
                ], "meta": {"pagination": {"page": 1, "next": 2, "pages": 2, "per_page": 2, "total": 3}}})
            if page == 2:
                return self._json({"success": True, "data": [
                    {"id": 103, "name": "CTFd附件缺失题", "category": "Misc", "value": 50, "solved_by_me": False},
                ], "meta": {"pagination": {"page": 2, "next": None, "pages": 2, "per_page": 2, "total": 3}}})
            return self._json({"success": True, "data": [], "meta": {"pagination": {"page": page, "next": None, "pages": 2}}})
        if p.path == "/api/v1/challenges/101":
            return self._json({"success": True, "data": {
                "id": 101, "name": "CTFd简单题", "category": "Web", "value": 100,
                "description": "CTFd 题面一", "connection_info": "http://chal:8000",
                "files": [{"id": 1, "name": "a.txt", "url": "/files/ctfd/a.txt"}],
                "hints": [{"id": 1, "content": "看看源码"}], "tags": ["web"], "solved_by_me": False}})
        if p.path == "/api/v1/challenges/102":
            return self._json({"success": True, "data": {
                "id": 102, "name": "CTFd已解题", "category": "Pwn", "value": 200,
                "description": "CTFd 题面二", "files": [{"id": 2, "name": "b.txt", "url": "/files/ctfd/b.txt"}],
                "solved_by_me": True}})
        if p.path == "/api/v1/challenges/103":
            return self._json({"success": True, "data": {
                "id": 103, "name": "CTFd附件缺失题", "category": "Misc", "value": 50,
                "description": "CTFd 题面三", "files": [{"id": 3, "name": "missing.bin", "url": "/files/ctfd/missing.bin"}]}})
        if p.path == "/api/v1/users/me":
            return self._json({"success": True, "data": {"id": 7, "name": "tester"}})
        if p.path == "/api/v1/users/me/solves":
            return self._json({"success": False}, 404)  # 触发 /users/7/solves 兜底
        if p.path == "/api/v1/users/7/solves":
            return self._json({"success": True, "data": [{"challenge_id": 102, "challenge": {"id": 102, "name": "CTFd已解题"}}]})
        if p.path == "/api/v1/teams/me":
            return self._json({"success": False}, 403)  # 非团队赛：兜底失败但不应影响结果
        return self._json({"success": False, "message": "not found"}, 404)

    def do_POST(self):
        p = urllib.parse.urlparse(self.path)
        if not self._authed():
            return self._json({"message": "unauthorized"}, 403)
        if p.path == "/api/v1/challenges/attempt":
            n = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(n).decode())
            ctfd_state["attempts"].append(body)
            if body.get("submission") == "flag{ctfd_ok}":
                return self._json({"success": True, "data": {"status": "correct", "message": "Correct"}})
            return self._json({"success": True, "data": {"status": "incorrect", "message": "Incorrect"}})
        return self._json({"success": False}, 404)


ctfd_up = ThreadingHTTPServer(("127.0.0.1", CTFD_UP), CtfdUpstream)
threading.Thread(target=ctfd_up.serve_forever, daemon=True).start()

with tempfile.TemporaryDirectory(prefix="ccb-ctfd-test-") as td:
    tmp = Path(td); data = tmp / "data"
    cmd = [PY, str(BRIDGE / "platform_bridge.py"), "serve", "--port", str(CTFD_PORT), "--data-dir", str(data),
           "--token", LOCAL, "--source", "ctfd", "--race-url", f"http://127.0.0.1:{CTFD_UP}/api/v1",
           "--session-token", CTFD_TOKEN, "--interval", "2"]
    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    try:
        base = f"http://127.0.0.1:{CTFD_PORT}"
        for _ in range(80):
            try:
                if req(base + "/health")["ok"]:
                    break
            except Exception:
                time.sleep(0.25)
        else:
            raise AssertionError("ctfd bridge not up")
        for _ in range(80):
            lst = req(base + "/api/v1/challenges?per_page=500")
            if len(lst.get("data", [])) >= 3:
                break
            time.sleep(0.25)
        rows = lst["data"]
        assert len(rows) == 3, rows
        assert {r["name"] for r in rows} == {"CTFd简单题", "CTFd已解题", "CTFd附件缺失题"}, rows
        assert ctfd_state["list_pages"][:2] == [1, 2], ctfd_state["list_pages"]  # 分页跟随 meta.pagination.next

        # 配置：source 归一化为 ctfd，race_url 去掉 /api/v1；不泄露 token
        cfg = req(base + "/api/bridge/config")
        assert cfg["config"]["source"] == "ctfd", cfg["config"]
        assert cfg["config"]["race_url"] == f"http://127.0.0.1:{CTFD_UP}", cfg["config"]
        assert cfg["config"]["has_token"] is True
        blob0 = json.dumps(cfg, ensure_ascii=False)
        assert CTFD_TOKEN not in blob0, blob0

        # 覆盖率：列表/详情/附件（2 成功 1 失败）/已解（上游 102）
        st0 = req(base + "/api/bridge/status")
        assert st0["source"]["kind"] == "ctfd", st0["source"]
        cov = st0["source"]["coverage"]
        assert cov["total"] == 3 and cov["listed"] == 3 and cov["details_ok"] == 3, cov
        assert cov["attachments_ok"] == 2 and cov["attachments_failed"] == 1, cov
        assert cov["solved_count"] == 1, cov
        assert st0["source"]["last_ok_ms"] > 0 and st0["source"]["last_error"] is None, st0["source"]
        assert CTFD_TOKEN not in json.dumps(st0, ensure_ascii=False)

        # 详情：description / connection_info / hints / tags
        a = next(r for r in rows if r["name"] == "CTFd简单题")
        det = req(base + f"/api/v1/challenges/{a['id']}")["data"]
        assert det["description"] == "CTFd 题面一", det
        assert det["connection_info"] == "http://chal:8000", det
        assert det["hints"] and det["tags"] == ["web"], det
        assert det["files"], det
        fr = urllib.request.urlopen(urllib.request.Request(det["files"][0], headers={"Authorization": f"Token {LOCAL}"}), timeout=10)
        assert fr.read() == b"ctfd-attachment-A\n"
        b = next(r for r in rows if r["name"] == "CTFd已解题")
        detb = req(base + f"/api/v1/challenges/{b['id']}")["data"]
        assert detb["files"], detb
        frb = urllib.request.urlopen(urllib.request.Request(detb["files"][0], headers={"Authorization": f"Token {LOCAL}"}), timeout=10)
        assert frb.read() == b"ctfd-attachment-B\n"
        c3 = next(r for r in rows if r["name"] == "CTFd附件缺失题")
        assert req(base + f"/api/v1/challenges/{c3['id']}")["data"]["files"] == []

        # 已解：/users/me/solves 404 → 兜底 /users/7/solves；上游 solved_by_me 也标记
        solved = req(base + "/api/v1/users/me/solves")["data"]
        assert any(s["challenge"]["name"] == "CTFd已解题" for s in solved), solved
        assert not any(s["challenge"]["name"] == "CTFd简单题" for s in solved), solved

        # 提交：CTFd 原生 /api/v1/challenges/attempt；correct / incorrect / already_solved
        r1 = req(base + "/api/v1/challenges/attempt", "POST", {"challenge_id": a["id"], "submission": "flag{ctfd_ok}"})
        assert r1["data"]["status"] == "correct", r1
        assert ctfd_state["attempts"] and ctfd_state["attempts"][0] == {"challenge_id": 101, "submission": "flag{ctfd_ok}"}, ctfd_state["attempts"]
        rw = req(base + "/api/v1/challenges/attempt", "POST", {"challenge_id": c3["id"], "submission": "not-the-flag"})
        assert rw["data"]["status"] == "incorrect", rw
        r2 = req(base + "/api/v1/challenges/attempt", "POST", {"challenge_id": a["id"], "submission": "flag{ctfd_ok}"})
        assert r2["data"]["status"] == "already_solved", r2
        solved2 = req(base + "/api/v1/users/me/solves")["data"]
        assert any(s["challenge"]["name"] == "CTFd简单题" for s in solved2), solved2

        # 错误脱敏：换错误 token 触发上游 403，last_error 不得包含 token
        bad = "ctfd-bad-secret-token-xyz987"
        res = req(base + "/api/bridge/config", "POST", {"source": "ctfd", "race_url": f"http://127.0.0.1:{CTFD_UP}/api/v1/challenges", "token": bad})
        assert res["ok"] is False, res
        assert bad not in json.dumps(res, ensure_ascii=False), res
        st2 = req(base + "/api/bridge/status")
        blob2 = json.dumps(st2, ensure_ascii=False)
        assert bad not in blob2 and CTFD_TOKEN not in blob2, blob2
        assert st2["source"]["last_error"], st2["source"]
        assert "***" in st2["source"]["last_error"] or "403" in st2["source"]["last_error"], st2["source"]
        print("PASS platform bridge CTFd upstream: paginated list/detail/files(ok+fail)/solves fallback/attempt; coverage; source=ctfd config; token redacted")
    finally:
        proc.terminate()
        try: proc.wait(timeout=5)
        except Exception: proc.kill()
        ctfd_up.shutdown()


# ======================= 第三段：browser_session.py（合成 profile，不用真实账号） =======================
BS = BRIDGE / "browser_session.py"
XCTF_URL = "https://ccb.xctf.org.cn/page/mg/ct/contest/flag/demo/ContestPage"


def load_bs_module():
    spec = importlib.util.spec_from_file_location("ccb_browser_session", str(BS))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


bs = load_bs_module()

# NIST AES-256-GCM 已知向量（Test Case 14: K=0^256, IV=0^96, PT=0^128）
_v_ct, _v_tag = bs.aes_gcm_encrypt(bytes(32), bytes(12), bytes(16))
assert _v_ct.hex() == "cea7403d4d606b6e074ec5d3baf39d18", _v_ct.hex()
assert _v_tag.hex() == "d0d1c8a799996bf0265b98b5d48ab919", _v_tag.hex()
assert bs.aes_gcm_decrypt(bytes(32), bytes(12), _v_ct, _v_tag) == bytes(16)
print("PASS browser_session AES-256-GCM NIST vector via Windows CNG")


def make_profile(root: Path, host_key: str, name: str, value: str, mode: str = "ok", with_hash: bool = True) -> None:
    prof = root / "Default" / "Network"
    prof.mkdir(parents=True, exist_ok=True)
    key = bytes(range(32))
    if mode == "appbound_key":
        ls = {"os_crypt": {"encrypted_key": base64.b64encode(b"APPB" + b"k" * 32).decode()}}
        (root / "Local State").write_text(json.dumps(ls), encoding="utf-8")
        enc = b"v10" + b"\x00" * 12 + b"x" * 32
    else:
        store_key = bytes(range(32, 64)) if mode == "wrong_key" else key
        ls = {"os_crypt": {"encrypted_key": base64.b64encode(b"DPAPI" + bs.dpapi_protect(store_key)).decode()}}
        (root / "Local State").write_text(json.dumps(ls), encoding="utf-8")
        nonce = bytes(range(12))
        plaintext = (bs.hashlib.sha256(host_key.encode()).digest() if with_hash else b"") + value.encode()
        ct, tag = bs.aes_gcm_encrypt(key, nonce, plaintext)
        enc = (b"v20" + b"\x00" * 40) if mode == "appbound_cookie" else (b"v10" + nonce + ct + tag)
    conn = sqlite3.connect(str(prof / "Cookies"))
    conn.execute("CREATE TABLE cookies (host_key TEXT, name TEXT, value TEXT, encrypted_value BLOB, path TEXT, expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER)")
    conn.execute("INSERT INTO cookies VALUES (?,?,?,?,?,?,?,?)", (host_key, name, "", enc, "/", 0, 1, 1))
    conn.commit(); conn.close()


def run_bs(args):
    return subprocess.run([PY, str(BS)] + args, capture_output=True, text=True, encoding="utf-8", timeout=60)


BS_BRIDGE_PORT = 17895
bs_bridge_state = {"config": None}


class BsMockBridge(BaseHTTPRequestHandler):
    def log_message(self, *a): pass

    def do_POST(self):
        if self.path != "/api/bridge/config":
            raw = json.dumps({"ok": False}).encode()
            self.send_response(404); self.send_header("Content-Length", str(len(raw))); self.end_headers(); self.wfile.write(raw); return
        if self.headers.get("Authorization") != f"Token {LOCAL}":
            raw = json.dumps({"ok": False, "error": "unauthorized"}).encode()
            self.send_response(401); self.send_header("Content-Length", str(len(raw))); self.end_headers(); self.wfile.write(raw); return
        n = int(self.headers.get("Content-Length", "0"))
        body = json.loads(self.rfile.read(n).decode())
        bs_bridge_state["config"] = body
        raw = json.dumps({"ok": True, "result": {"ok": True, "count": 1}, "config": {
            "source": body.get("source"), "race_url": body.get("race_url"), "has_token": bool(body.get("token"))}}).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.send_header("Content-Length", str(len(raw))); self.end_headers(); self.wfile.write(raw)


bs_bridge = ThreadingHTTPServer(("127.0.0.1", BS_BRIDGE_PORT), BsMockBridge)
threading.Thread(target=bs_bridge.serve_forever, daemon=True).start()


with tempfile.TemporaryDirectory(prefix="ccb-bs-test-") as td:
    tmp = Path(td)
    secret = "JWT-SECRET-should-never-print-123"

    # 参数解析：--help 正常；缺少 --url 退出 2
    p = run_bs(["--help"])
    assert p.returncode == 0 and "--url" in p.stdout, (p.returncode, p.stdout[:200])
    p = run_bs(["--profile", "edge", "--dry-run"])
    assert p.returncode == 2, (p.returncode, p.stderr[-200:])

    # 空目录 → E_NO_PROFILE，退出 5
    empty = tmp / "empty"; empty.mkdir()
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(empty), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 5 and o["ok"] is False and o["error_code"] == "E_NO_PROFILE", (p.returncode, o)
    assert "traceback" not in p.stdout.lower(), p.stdout

    # App-Bound 密钥（APPB）→ E_APPBOUND_KEY，退出 3，不重试
    appb = tmp / "appb"; make_profile(appb, ".ccb.xctf.org.cn", "cr_jwttoken", secret, mode="appbound_key")
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(appb), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 3 and o["error_code"] == "E_APPBOUND_KEY", (p.returncode, o)

    # App-Bound Cookie（v20）→ E_APPBOUND_COOKIE，退出 3
    v20 = tmp / "v20"; make_profile(v20, ".ccb.xctf.org.cn", "cr_jwttoken", secret, mode="appbound_cookie")
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(v20), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 3 and o["error_code"] == "E_APPBOUND_COOKIE", (p.returncode, o)

    # 只有无关域名的 Cookie → E_NO_COOKIE（域名域范围查询），退出 2，不泄露值
    other = tmp / "other"; make_profile(other, ".evil.example.com", "cr_jwttoken", secret)
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(other), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 2 and o["error_code"] == "E_NO_COOKIE", (p.returncode, o)
    assert secret not in p.stdout

    # 密钥不匹配 → E_DECRYPT_FAILED，退出 3
    wk = tmp / "wrongkey"; make_profile(wk, ".ccb.xctf.org.cn", "cr_jwttoken", secret, mode="wrong_key")
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(wk), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 3 and o["error_code"] == "E_DECRYPT_FAILED", (p.returncode, o)

    # Cookies DB 被独占锁定（模拟运行中的浏览器）→ E_COOKIES_LOCKED，退出 5
    lk = tmp / "locked"; make_profile(lk, ".ccb.xctf.org.cn", "cr_jwttoken", secret)
    k32 = ctypes.windll.kernel32
    k32.CreateFileW.restype = ctypes.c_void_p
    k32.CreateFileW.argtypes = [ctypes.c_wchar_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p, ctypes.c_uint32, ctypes.c_uint32, ctypes.c_void_p]
    k32.CloseHandle.argtypes = [ctypes.c_void_p]
    h = k32.CreateFileW(str(lk / "Default" / "Network" / "Cookies"), 0x80000000, 0, None, 3, 0, None)
    assert h and h != ctypes.c_void_p(-1).value, "failed to hold cookies lock"
    try:
        p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(lk), "--dry-run"])
        o = json.loads(p.stdout.strip().splitlines()[-1])
        assert p.returncode == 5 and o["error_code"] == "E_COOKIES_LOCKED", (p.returncode, o)
    finally:
        k32.CloseHandle(h)

    # OK（XCTF）：v10 + DPAPI + host 哈希前缀，dry-run 只输出长度与状态，绝不打印 token
    okp = tmp / "okx"; make_profile(okp, ".ccb.xctf.org.cn", "cr_jwttoken", secret, with_hash=True)
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(okp), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 0 and o["ok"] is True, (p.returncode, p.stdout, p.stderr)
    assert o["source"] == "xctf" and o["cookie_name"] == "cr_jwttoken" and o["token_len"] == len(secret), o
    assert o["dry_run"] is True and "bridge" not in o, o
    assert secret not in p.stdout and secret[:12] not in p.stdout, p.stdout

    # OK（CTFd，无哈希前缀的旧格式）：cookie token
    okc = tmp / "okc"; make_profile(okc, "ctf.example.org", "token", secret, with_hash=False)
    p = run_bs(["--url", "http://ctf.example.org/challenges", "--profile", "chrome", "--user-data-dir", str(okc), "--dry-run"])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 0 and o["ok"] is True and o["source"] == "ctfd" and o["cookie_name"] == "token", (p.returncode, p.stdout, p.stderr)
    assert o["token_len"] == len(secret) and secret not in p.stdout, o

    # 非 dry-run：POST /api/bridge/config 写入桥（mock 记录 payload），输出不回显 token
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(okp),
                "--bridge", f"http://127.0.0.1:{BS_BRIDGE_PORT}", "--bridge-token", LOCAL])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 0 and o["ok"] is True and o["dry_run"] is False, (p.returncode, p.stdout, p.stderr)
    sent = bs_bridge_state["config"]
    assert sent and sent["source"] == "xctf" and sent["race_url"] == XCTF_URL and sent["token"] == secret, sent
    assert secret not in p.stdout and LOCAL not in p.stdout, p.stdout
    assert o["bridge"]["config"]["has_token"] is True and o["bridge"]["ok"] is True, o

    # 桥不可达 → E_BRIDGE_UNREACHABLE，退出 4
    p = run_bs(["--url", XCTF_URL, "--profile", "edge", "--user-data-dir", str(okp),
                "--bridge", "http://127.0.0.1:1", "--bridge-token", LOCAL])
    o = json.loads(p.stdout.strip().splitlines()[-1])
    assert p.returncode == 4 and o["error_code"] == "E_BRIDGE_UNREACHABLE", (p.returncode, o)
    assert secret not in p.stdout

print("PASS browser_session CLI parse / no-profile / App-Bound / domain-scope / decrypt-failure / locked-db / xctf+ctfd dry-run / bridge config POST (synthetic profiles)")

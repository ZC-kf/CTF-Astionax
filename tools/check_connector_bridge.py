import json, os, subprocess, sys, tempfile, threading, time, urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
PY=sys.executable
HERE=Path(__file__).resolve().parent
BR=Path(os.environ.get("CCB_BRIDGE_DIR", str(HERE/"bridge"))) / "platform_bridge.py"
if not BR.is_file():
    print("SKIP: 未找到平台桥脚本；设置 CCB_BRIDGE_DIR 指向含 platform_bridge.py 的目录后重跑")
    raise SystemExit(0)
sys.path.insert(0,str(BR.parent)); import platform_bridge as pb
PORT=17896; UP=17897; TOKEN="tok-session-xyz"; LOCAL="ccb-local-t"
assert pb.is_xctf_url('https://ccb.xctf.org.cn/saas/contest/web/contest/flag/abc123/ContestPage')
assert pb.normalize_race_url('https://ccb.xctf.org.cn/saas/contest/web/contest/flag/abc123/ContestPage') == 'https://ccb.xctf.org.cn/api/ct/web/jeopardy_race/race/abc123'
state={"posts":[]}
class Up(BaseHTTPRequestHandler):
 def log_message(self,*a): pass
 def j(self,o,c=200):
  b=json.dumps(o).encode(); self.send_response(c); self.send_header("Content-Type","application/json"); self.send_header("Content-Length",str(len(b))); self.end_headers(); self.wfile.write(b)
 def ok(self): return self.headers.get("Authorization")==f"JWT {TOKEN}"
 def do_GET(self):
  if not self.ok(): return self.j({"detail":"unauth"},403)
  p=self.path.rstrip('/')
  if p.endswith('/base'): return self.j({"data":{"race_name":"Connector Mock"}})
  if "/checkpoints/?direction" in self.path: return self.j({"data":{"list":[{"resource_id":"c1","name":"题1","direction":"web"}]}})
  if p.endswith('/checkpoints/c1'): return self.j({"data":{"name":"题1","desc":"d"}})
  self.j({"detail":"nf"},404)
 def do_POST(self):
  if not self.ok(): return self.j({"detail":"unauth"},403)
  n=int(self.headers.get("Content-Length","0")); d=json.loads(self.rfile.read(n).decode()); state["posts"].append(d)
  if self.path.rstrip('/').endswith('/flag'):
   ok = d.get("flag")=="flag{real}" and d.get("checkpoint_id")=="c1"
   return self.j({"data":{"data":{"is_pass":ok,"is_duplicate":False,"score":100}}})
  self.j({"detail":"nf"},404)
up=ThreadingHTTPServer(("127.0.0.1",UP),Up); threading.Thread(target=up.serve_forever,daemon=True).start()
td=tempfile.mkdtemp(prefix="bridge-sess-")
# connector DPAPI file emulating desktop Rust raw CryptProtectData JSON
sess={"saved_at_ms":1,"origin":"http://127.0.0.1:17897","token":TOKEN,"cookies":"","authorization":"JWT "+TOKEN,"tenant":""}
Path(td,"connector-session.dpapi").write_bytes(pb._dpapi(json.dumps(sess).encode(), True))
env=dict(os.environ, CCB_CONNECTOR_DIR=td)
proc=subprocess.Popen([PY,str(BR),"serve","--port",str(PORT),"--data-dir",td+"\\data","--token",LOCAL,"--race-url",f"http://127.0.0.1:17897/page/mg/ct/contest/flag/c1/ContestPage"],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
def req(method,path,payload=None,auth=LOCAL):
 d=json.dumps(payload).encode() if payload is not None else None
 r=urllib.request.Request(f"http://127.0.0.1:{PORT}{path}",data=d,headers={"Authorization":f"Token {auth}","Content-Type":"application/json"},method=method)
 try:
  return json.loads(urllib.request.urlopen(r,timeout=10).read())
 except urllib.error.HTTPError as e:
  print("HTTPERR",e.code,e.read()[:400]); raise
try:
 for _ in range(80):
  try:
   if req('GET','/health')['ok']: break
  except Exception: time.sleep(0.2)
 # browser-session reads DPAPI, applies token, refreshes upstream (origin host is 127.0.0.1 vs target host differs -> mismatch!)
 r=req('POST','/api/bridge/browser-session',{"url":f"http://127.0.0.1:17897/page/mg/ct/contest/flag/c1/ContestPage"})
 print('browser-session', r)
 # origin mismatch expected; fix origin to same host? target origin port 7777 vs upstream 17897; use 127.0.0.1 same host regardless port -> host matches; should work
 assert r.get('ok') and r.get('via')=='connector-session', r
 # submit default
 cid=req('GET','/api/v1/challenges')['data'][0]['id']
 a=req('POST','/api/v1/challenges/attempt',{"challenge_id":cid,"submission":"flag{real}"})
 print('attempt',a)
 assert a['data']['status']=='correct', a
 assert state['posts'][-1]=={'checkpoint_id':'c1','flag':'flag{real}'}, state['posts']
 # configs no ctf_name
 cfg=req('GET','/api/v1/configs'); print('configs',cfg); assert 'ctf_name' not in cfg['data']
 print('PASS bridge session DPAPI + default xctf submit + configs')
finally:
 proc.terminate(); proc.wait(timeout=5); up.shutdown()

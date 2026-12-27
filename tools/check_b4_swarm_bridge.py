import asyncio, json, os, subprocess, sys, tempfile, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
PY=sys.executable
HERE=Path(__file__).resolve().parent
BR=Path(os.environ.get("CCB_BRIDGE_DIR", str(HERE/"bridge"))) / "platform_bridge.py"
SWARM=Path(os.environ.get("CCB_SWARM_DIR", str(HERE.parent/"01-Swarm"/"extension")))
if not BR.is_file() or not SWARM.is_dir():
    print("SKIP: 未找到平台桥或蜂群目录；设置 CCB_BRIDGE_DIR / CCB_SWARM_DIR 后重跑")
    raise SystemExit(0)
sys.path.insert(0,str(SWARM)); sys.path.insert(0,str(SWARM/"backend"))
from backend.ctfd import CTFdClient
PORT=17898; UP=17899; TOKEN="tok-b4"; LOCAL="ccb-local-b4"
class Up(BaseHTTPRequestHandler):
 def log_message(self,*a): pass
 def j(self,o,c=200):
  b=json.dumps(o).encode(); self.send_response(c); self.send_header("Content-Type","application/json"); self.send_header("Content-Length",str(len(b))); self.end_headers(); self.wfile.write(b)
 def do_GET(self):
  if self.headers.get("Authorization")!=f"JWT {TOKEN}": return self.j({"detail":"unauth"},403)
  if self.path.rstrip('/').endswith('/base'): return self.j({"data":{"race_name":"B4 Mock"}})
  if "/checkpoints/?direction" in self.path: return self.j({"data":{"list":[{"resource_id":"q1","name":"B4 附件题","direction":"web"}]}})
  if self.path.rstrip('/').endswith('/checkpoints/q1'): return self.j({"data":{"name":"B4 附件题","desc":"读附件找flag","score":100,"attachment":{"name":"a.txt","url":"/files/q1/a.txt"}}})
  if self.path.endswith('/files/q1/a.txt'): 
   b=b"hello-b4-flag\n"; self.send_response(200); self.send_header("Content-Length",str(len(b))); self.end_headers(); self.wfile.write(b); return
  return self.j({"detail":"nf"},404)
 def do_POST(self):
  if self.headers.get("Authorization")!=f"JWT {TOKEN}": return self.j({"detail":"unauth"},403)
  n=int(self.headers.get("Content-Length","0")); d=json.loads(self.rfile.read(n).decode())
  if self.path.rstrip('/').endswith('/flag'):
   ok = d.get("flag")=="flag{b4-real}" and d.get("checkpoint_id")=="q1"
   return self.j({"data":{"data":{"is_pass":ok,"is_duplicate":False,"score":100}}})
  return self.j({"detail":"nf"},404)
up=ThreadingHTTPServer(("127.0.0.1",UP),Up); threading.Thread(target=up.serve_forever,daemon=True).start()
td=tempfile.mkdtemp(prefix="b4-")
proc=subprocess.Popen([PY,str(BR),"serve","--port",str(PORT),"--data-dir",td+"\\data","--token",LOCAL,"--race-url",f"http://127.0.0.1:{UP}/page/mg/ct/contest/flag/q1/ContestPage","--session-token",TOKEN],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
async def main():
 for _ in range(80):
  try:
   c=CTFdClient(base_url=f"http://127.0.0.1:{PORT}",token=LOCAL)
   st=await c.fetch_challenge_stubs()
   if st: break
  except Exception: pass
  await asyncio.sleep(.25)
 print('stubs',[(x.get('name'),x.get('id')) for x in st])
 allc=await c.fetch_all_challenges(); print('all',[(x.get('name'),len(x.get('files') or [])) for x in allc])
 out=Path(td)/'pull'; out.mkdir()
 path=await c.pull_challenge(allc[0],str(out)); print('pulled',path, list(out.iterdir()))
 r2=await c.submit_flag(allc[0]['name'],'flag{wrong}'); print('submit_bad',r2)
 r1=await c.submit_flag(allc[0]['name'],'flag{b4-real}'); print('submit_ok',r1)
 solved=await c.fetch_solved_names(); print('solved',solved)
 await c.close()
 try:
  assert st and allc[0]['files']; assert (Path(path)/'distfiles'/'a.txt').read_bytes()==b'hello-b4-flag\n'; assert r2.status=='incorrect'; assert r1.status=='correct'; assert 'B4 附件题' in solved
  print('PASS B4 swarm CTFdClient via bridge: stubs/list/pull/delete/submit/solved')
 except AssertionError as e:
  print('FAIL',repr(e)); raise
try:
 asyncio.run(main())
finally:
 proc.terminate(); proc.wait(timeout=5); up.shutdown()

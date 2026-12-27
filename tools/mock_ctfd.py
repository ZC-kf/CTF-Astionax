"""Localhost-only CTFd-compatible API stub for the handoff pipeline check.

Not part of a build; never reachable from another machine (binds 127.0.0.1).
Implements only the two endpoints the control console uses:
  GET  /api/v1/challenges?page=&per_page=
  POST /api/v1/challenges/attempt
Prints one line `PORT <n>` once listening; GET /__state returns attempts without auth.
"""
import argparse
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--token", required=True)
    parser.add_argument("--challenge", action="append", default=[], help="id|name|flag")
    parser.add_argument("--port", type=int, default=0)
    args = parser.parse_args()
    challenges = []
    for spec in args.challenge:
        cid, name, flag = spec.split("|", 2)
        challenges.append({"id": int(cid), "name": name, "flag": flag, "solved": False})
    state = {"attempts": [], "challenges": challenges}
    lock = threading.Lock()

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *rest):
            pass

        def send_json(self, code, obj):
            body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
            self.send_response(code)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def authorized(self):
            return self.headers.get("Authorization") == "Token " + args.token

        def do_GET(self):
            if self.path.startswith("/__state"):
                with lock:
                    return self.send_json(
                        200,
                        {
                            "attempts": state["attempts"],
                            "challenges": [
                                {"id": c["id"], "name": c["name"], "solved": c["solved"]}
                                for c in state["challenges"]
                            ],
                        },
                    )
            if not self.authorized():
                return self.send_json(403, {"success": False, "errors": ["forbidden"]})
            if self.path.split("?")[0] == "/api/v1/challenges":
                with lock:
                    data = [
                        {"id": c["id"], "name": c["name"], "category": "misc", "value": 100}
                        for c in state["challenges"]
                    ]
                return self.send_json(200, {"success": True, "data": data})
            return self.send_json(404, {"success": False})

        def do_POST(self):
            if not self.authorized():
                return self.send_json(403, {"success": False, "errors": ["forbidden"]})
            if self.path.split("?")[0] != "/api/v1/challenges/attempt":
                return self.send_json(404, {"success": False})
            length = int(self.headers.get("Content-Length", "0") or "0")
            try:
                data = json.loads(self.rfile.read(length) or b"{}")
            except ValueError:
                return self.send_json(400, {"success": False})
            with lock:
                challenge = next(
                    (c for c in state["challenges"] if c["id"] == data.get("challenge_id")), None
                )
                if challenge is None:
                    return self.send_json(404, {"success": False})
                if challenge["solved"]:
                    status = "already_solved"
                elif data.get("submission") == challenge["flag"]:
                    status = "correct"
                    challenge["solved"] = True
                else:
                    status = "incorrect"
                state["attempts"].append({"challenge_id": challenge["id"], "status": status})
            return self.send_json(200, {"success": True, "data": {"status": status, "message": status}})

    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    print("PORT", server.server_address[1], flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()

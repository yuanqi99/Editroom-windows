"""A stand-in for a chat-completions endpoint, so Magic's model path can be exercised offline.

It answers every request with the same plan, naming whichever clip the prompt mentions first.
Run it with `python mock-llm.py` and point EDITROOM_LLM_URL at
`http://127.0.0.1:8791/v1/chat/completions`.
"""

import json
import re

from http.server import BaseHTTPRequestHandler
from socketserver import TCPServer

TEMPLATE = {
    "edits": [
        {"kind": "fade_in", "clip": "__CLIP__", "seconds": 1.5},
        {"kind": "set_speed", "clip": "__CLIP__", "speed": 2.0},
        {"kind": "title", "text": "From the model", "at": 0.5, "duration": 2.0},
    ],
    "understood": ["a fade in", "twice the speed", "a title"],
    "ignored": ["something it could not do"],
}


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        length = int(self.headers.get("content-length", 0))
        body = json.loads(self.rfile.read(length) or b"{}")
        prompt = body.get("messages", [{}])[-1].get("content", "")
        found = re.search(
            r"([0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12})",
            prompt,
        )
        clip = found.group(1) if found else ""
        plan = json.loads(json.dumps(TEMPLATE).replace("__CLIP__", clip))
        reply = {"choices": [{"message": {"content": json.dumps(plan)}}]}
        payload = json.dumps(reply).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *args):
        pass


if __name__ == "__main__":
    TCPServer.allow_reuse_address = True
    with TCPServer(("127.0.0.1", 8791), Handler) as server:
        server.serve_forever()

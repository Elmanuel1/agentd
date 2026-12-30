"""A webhook receiver for the webhook delivery tests, over HTTPS on 127.0.0.1:9443 as webhook-receiver.test.

    python3 receiver.py TLS_DIR WORK_DIR

TLS_DIR holds server.pem and server.key from docker/tls/certs.sh. In WORK_DIR, secrets/<tag>.txt lists the
whsec_ secrets the receiver trusts for <tag>, one per line, and receiver.log gets one line per request:

POST /hook/<tag>      verifies the Standard Webhooks signature, logs PASS or FAIL, answers 200 or 401.
POST /redirect/<tag>  logs REDIRECT and answers 302 to /hook/<tag>, which agentd must not follow.
POST /slow/<tag>      logs SLOW and answers 200 after 15 s, past agentd's 10 s attempt timeout.
"""
import base64
import hashlib
import hmac
import http.server
import json
import os
import ssl
import sys
import time

TLS_DIR, WORK_DIR = sys.argv[1], sys.argv[2]
LOG = open(os.path.join(WORK_DIR, "receiver.log"), "a", buffering=1)


def log(line):
    LOG.write(line + "\n")


def secrets(tag):
    try:
        with open(os.path.join(WORK_DIR, "secrets", f"{tag}.txt")) as f:
            return [base64.b64decode(s.strip().removeprefix("whsec_")) for s in f if s.strip()]
    except FileNotFoundError:
        return []


class Hook(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["content-length"] or 0)).decode()
        _, kind, tag = (self.path.split("/") + ["", ""])[:3]
        if kind == "slow":
            log(f"SLOW {tag}")
            time.sleep(15)
            self.send_response(200)
            self.end_headers()
            return
        if kind == "redirect":
            log(f"REDIRECT {tag}")
            self.send_response(302)
            self.send_header("location", f"/hook/{tag}")
            self.end_headers()
            return
        wid, ts = self.headers["webhook-id"], self.headers["webhook-timestamp"] or "0"
        given = [s.split(",", 1)[-1] for s in (self.headers["webhook-signature"] or "").split(" ") if s]
        signed = f"{wid}.{ts}.{body}".encode()
        expected = [base64.b64encode(hmac.new(k, signed, hashlib.sha256).digest()).decode() for k in secrets(tag)]
        fresh = abs(time.time() - int(ts)) < 300
        ok = fresh and any(hmac.compare_digest(g, e) for g in given for e in expected)
        try:
            data = json.loads(body).get("data", {})
        except ValueError:
            data = {}
        log(f"{'PASS' if ok else 'FAIL'} {tag} id={wid} ts={ts} org={data.get('organization_id')} "
            f"signatures={len(given)} ua={self.headers['user-agent']}")
        self.send_response(200 if ok else 401)
        self.end_headers()

    def log_message(self, *_):
        pass


os.makedirs(os.path.join(WORK_DIR, "secrets"), exist_ok=True)
server = http.server.ThreadingHTTPServer(("127.0.0.1", 9443), Hook)
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(os.path.join(TLS_DIR, "server.pem"), os.path.join(TLS_DIR, "server.key"))
server.socket = tls.wrap_socket(server.socket, server_side=True)
print("receiver on https://webhook-receiver.test:9443", flush=True)
server.serve_forever()

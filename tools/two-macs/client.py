#!/usr/bin/env python3
"""One action as the person this device is, on the server of `office.py`. Prints the answer.

    tools/two-macs/client.py <server address> <action> '<input as JSON>'
"""
import base64, hashlib, http.client, json, secrets, socket, ssl, struct, sys, urllib.parse


def ask(method, url, body=None, headers={}):
    to = urllib.parse.urlsplit(url)
    line = http.client.HTTPSConnection(to.netloc, timeout=15)
    try:
        line.request(method, (to.path or "/") + ("?" + to.query if to.query else ""), body, headers)
        reply = line.getresponse()
        return reply.status, reply.headers, reply.read()
    finally:
        line.close()


def sign_in(server):
    """A key for the person this device is."""
    provider = json.loads(ask("GET", server + "/api/join")[2])
    verifier, state = secrets.token_urlsafe(32), secrets.token_urlsafe(16)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    back = "http://127.0.0.1:52817/callback"
    status, headers, _ = ask("GET", provider["authorizationEndpoint"] + "?" + urllib.parse.urlencode({
        "response_type": "code", "client_id": provider["clientId"], "redirect_uri": back, "state": state,
        "scope": "openid profile", "code_challenge": challenge, "code_challenge_method": "S256"}))
    assert status == 302, f"sign-in says {status}"
    code = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(headers["Location"]).query))["code"]
    token = json.loads(ask("POST", provider["tokenEndpoint"], urllib.parse.urlencode({
        "grant_type": "authorization_code", "code": code, "redirect_uri": back,
        "client_id": provider["clientId"], "code_verifier": verifier}),
        {"Content-Type": "application/x-www-form-urlencoded"})[2])["id_token"]
    status, _, body = ask("POST", server + "/api/join", json.dumps({"company": "Two Macs"}),
                          {"Authorization": "Bearer " + token, "Content-Type": "application/json"})
    assert status == 200, body
    return json.loads(body)["key"]


class Live:
    """The live connection the app holds."""

    def __init__(self, server, key, topics, wait=60):
        to = urllib.parse.urlsplit(server)
        self.line = ssl.create_default_context().wrap_socket(
            socket.create_connection((to.hostname, to.port or 443), 10), server_hostname=to.hostname)
        self.line.sendall((f"GET /api/ws HTTP/1.1\r\nHost: {to.netloc}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                           f"Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {base64.b64encode(secrets.token_bytes(16)).decode()}\r\n"
                           f"X-API-Key: {key}\r\n\r\n").encode())
        self.read = self.line.makefile("rb")
        if b" 101 " not in self.read.readline():
            raise OSError("no live connection")
        while self.read.readline().strip():
            pass
        for topic in topics:
            self.send({"type": "subscribe", "topic": topic})
        self.line.settimeout(wait)

    def frame(self, op, data):
        mask, size = secrets.token_bytes(4), len(data)
        head = bytes([0x80 | size]) if size < 126 else bytes([0xFE]) + struct.pack(">H", size)
        self.line.sendall(bytes([0x80 | op]) + head + mask + bytes(b ^ mask[i % 4] for i, b in enumerate(data)))

    def send(self, value):
        self.frame(1, json.dumps(value).encode())

    def next(self):
        """The next message; an OSError or ValueError once the line is over."""
        while True:
            op, size = self.read.read(2)
            size &= 127
            if size > 125:
                size = int.from_bytes(self.read.read(2 if size == 126 else 8), "big")
            data = self.read.read(size)
            if op & 15 == 9:
                self.frame(10, data)
            elif op & 15 == 8:
                raise OSError("closed")
            elif op & 15 == 1:
                return json.loads(data)

    def close(self):
        self.line.close()


if __name__ == "__main__":
    server, action, input = sys.argv[1].rstrip("/"), sys.argv[2], json.loads(sys.argv[3])
    status, _, body = ask("POST", f"{server}/api/actions/{action}", json.dumps(input),
                          {"X-API-Key": sign_in(server), "Content-Type": "application/json"})
    print(json.dumps(json.loads(body), indent=1, ensure_ascii=False))
    sys.exit(status != 200)

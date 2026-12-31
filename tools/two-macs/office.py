#!/usr/bin/env python3
"""A throwaway company server for a test with several Macs on one tailnet.

    tools/two-macs/office.py <new or kept folder> [HTTPS port, 8443; the sign-in service gets the next]

Its own PostgreSQL, two copies of the release build of hyperidle-server behind one address, and a
sign-in service that lets in every device of the tailnet as a person named after it. `tailscale
serve` gives both HTTPS addresses that only the tailnet reaches, for as long as this runs. Every
copy listens on this computer only. Commands, one per line, on stdin or as
`curl -d <command> 127.0.0.1:<control port>`:

    replace   a new copy for each old one, one after the other, as a rolling update does
    kill      ends one copy without warning and starts another
    cut       nobody gets through, open connections break; `mend` ends that
    together  from now on every device signs in as the same person; `apart` ends that
    status    what runs
    quit

`quit`, Ctrl-C and a plain `kill` end everything it started; the folder stays. After `kill -9` or a
crash of the Mac look for what is left with `pgrep -fl hyperidle-server` and `pgrep -fl postgres`.
"""
import base64, hashlib, http.server, json, os, secrets, signal, socket, subprocess, sys
import tempfile, threading, time, urllib.parse, urllib.request

root = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
home = os.path.abspath(sys.argv[1])
https = int(sys.argv[2]) if len(sys.argv) > 2 else 8443
taken = subprocess.check_output(["tailscale", "serve", "status", "--json"]).decode()
if any(port == 443 or not 0 < port < 65536 or f':{port}"' in taken for port in (https, https + 1)):
    sys.exit(f"Tailscale serves something on port {https} or {https + 1}, or they are not for this: name another")
pg = os.path.join(root, "target/PostgreSQL runtime/bin")
server = os.path.join(root, "target/release/hyperidle-server")
os.makedirs(home, mode=0o700, exist_ok=True)
names = json.loads(subprocess.check_output(["tailscale", "status", "--json"]))
host = names["Self"]["DNSName"].rstrip(".")
devices = {ip: p["DNSName"].split(".")[0] for p in [names["Self"], *names["Peer"].values()] for ip in p["TailscaleIPs"]}
children = []


def say(*words):
    print(time.strftime("%H:%M:%S"), *words, flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


class Quiet(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def reply(self, status, value, headers=()):
        body = value.encode() if isinstance(value, str) else json.dumps(value).encode()
        self.send_response(status)
        for name, text in [("Content-Type", "application/json"), ("Content-Length", str(len(body))), *headers]:
            self.send_header(name, text)
        self.end_headers()
        self.wfile.write(body)

    def body(self):
        return self.rfile.read(int(self.headers.get("Content-Length", 0))).decode()


# The sign-in service.
issuer = f"https://{host}:{https + 1}"
key = os.path.join(home, "sign-in.pem")
if not os.path.exists(key):
    subprocess.run(["openssl", "genrsa", "-out", key, "2048"], check=True, capture_output=True)
    os.chmod(key, 0o600)
modulus = subprocess.check_output(["openssl", "rsa", "-in", key, "-modulus", "-noout"]).decode().split("=")[1]
codes, everybody = {}, None


class SignIn(Quiet):
    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/.well-known/openid-configuration":
            return self.reply(200, {"issuer": issuer, "authorization_endpoint": issuer + "/authorize",
                                    "token_endpoint": issuer + "/token", "jwks_uri": issuer + "/keys"})
        if path == "/keys":
            return self.reply(200, {"keys": [{"kid": "one", "use": "sig", "alg": "RS256", "kty": "RSA",
                                              "n": b64(bytes.fromhex(modulus.strip())), "e": "AQAB"}]})
        if path != "/authorize":
            return self.reply(404, {})
        asked = dict(urllib.parse.parse_qsl(query))
        # Written by `tailscale serve`, the only one that can reach this port from elsewhere.
        device = devices.get(self.headers.get("X-Forwarded-For", ""))
        if not device or asked.get("redirect_uri") != "http://127.0.0.1:52817/callback":
            return self.reply(403, {"error": "unknown device"})
        device = everybody or device
        code = secrets.token_urlsafe(24)
        codes[code] = (device, asked["code_challenge"], asked["client_id"])
        say("signs in:", device)
        back = asked["redirect_uri"] + "?" + urllib.parse.urlencode({"code": code, "state": asked["state"]})
        self.reply(302, {}, [("Location", back)])

    def do_POST(self):
        asked = dict(urllib.parse.parse_qsl(self.body()))
        device, challenge, client = codes.pop(asked.get("code"), (None, None, None))
        if not device or b64(hashlib.sha256(asked["code_verifier"].encode()).digest()) != challenge:
            return self.reply(400, {"error": "invalid_grant"})
        now = int(time.time())
        claims = {"iss": issuer, "sub": device, "aud": client, "iat": now, "exp": now + 600, "name": device}
        data = ".".join(b64(json.dumps(part).encode()) for part in [{"alg": "RS256", "kid": "one"}, claims])
        signed = subprocess.run(["openssl", "dgst", "-sha256", "-sign", key], input=data.encode(),
                                capture_output=True, check=True).stdout
        self.reply(200, {"id_token": f"{data}.{b64(signed)}", "token_type": "Bearer", "access_token": "none"})


def serve(handler):
    made = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=made.serve_forever, daemon=True).start()
    return made.server_port


# The database.
data = os.path.join(home, "database")
sockets = tempfile.mkdtemp(prefix="office", dir="/tmp")
settings = os.environ | {
    "HYPERIDLE_PG_BIN": pg,
    "DATABASE_URL": f"host={sockets} user=hyperidle dbname=postgres", "HYPERIDLE_TRUST_PROXY": "true",
    "HYPERIDLE_API_KEY": secrets.token_hex(32), "HYPERIDLE_SIGN_IN_ISSUER": issuer,
    "HYPERIDLE_SIGN_IN_CLIENT_ID": "desktop", "HYPERIDLE_BUNDLED_PLUGINS_DIR": root + "/plugins"}
copies, gate, number, cut = [], threading.Lock(), 0, False
links = set()


def start():
    global number
    number, port = number + 1, free_port()
    log = open(f"{home}/server-{number}.log", "ab")
    child = subprocess.Popen([server, "--loopback"], env=settings | {"PORT": str(port)}, stdout=log, stderr=log)
    children.append(child)
    for _ in range(100):
        try:
            urllib.request.urlopen(f"http://127.0.0.1:{port}/api/health", timeout=1)
            break
        except OSError:
            if child.poll() is not None:
                raise RuntimeError(f"copy {number} ended, see its log")
            time.sleep(0.1)
    else:
        raise RuntimeError(f"copy {number} never answered")
    say(f"copy {number} serves")
    return child, port, number


def pump(source, target):
    try:
        while data := source.recv(65536):
            target.sendall(data)
    except OSError:
        pass
    # One side is done sending; the other may still answer.
    try:
        target.shutdown(socket.SHUT_WR)
    except OSError:
        pass


def carry(near, turn):
    if cut or not copies:
        return near.close()
    try:
        far = socket.create_connection(("127.0.0.1", copies[turn % len(copies)][1]))
    except OSError:
        return near.close()
    links.update([near, far])
    other = threading.Thread(target=pump, args=(far, near), daemon=True)
    other.start()
    pump(near, far)
    other.join()
    for end in (near, far):
        links.discard(end)
        end.close()


def front(listener):
    turn = 0
    while True:
        near, _ = listener.accept()
        turn += 1
        threading.Thread(target=carry, args=(near, turn), daemon=True).start()


def do(command):
    global cut, everybody
    with gate:
        if command == "replace":
            for old in list(copies):
                copies.append(start())
                copies.remove(old)
                time.sleep(5)  # As the chart does: serve on until nothing new is sent here.
                old[0].terminate()
                say(f"copy {old[2]} ended with", old[0].wait(30))
        elif command == "kill":
            old = copies.pop(0)
            old[0].kill()
            say(f"copy {old[2]} killed", old[0].wait())
            copies.append(start())
        elif command in ("cut", "mend"):
            cut = command == "cut"
            for end in list(links) if cut else []:
                try:
                    end.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
            say("line", command)
        elif command in ("together", "apart"):
            everybody = "everybody" if command == "together" else None
        elif command == "quit":
            os.kill(os.getpid(), signal.SIGTERM)
        elif command != "status":
            return "unknown\n"
        return f"copies {[c[2] for c in copies]}, {'cut' if cut else 'open'}, {len(links) // 2} connections\n"


class Control(Quiet):
    def do_POST(self):
        self.reply(200, do(self.body().strip()))


def stop(*_):
    raise SystemExit


signal.signal(signal.SIGTERM, stop)
try:
    if not os.path.exists(data):
        subprocess.run([pg + "/initdb", "-D", data, "-U", "hyperidle", "-A", "trust", "-E", "UTF8", "--locale=C"],
                       check=True, capture_output=True)
    subprocess.run([pg + "/pg_ctl", "-D", data, "-w", "-l", home + "/database.log", "-o",
                    f"-c listen_addresses='' -k {sockets}", "start"], check=True, capture_output=True)
    subprocess.run([server, "--migrate-shared", root + "/framework/db/drizzle"], env=settings, check=True,
                   stdout=subprocess.DEVNULL)
    listener = socket.create_server(("127.0.0.1", 0), backlog=128)
    threading.Thread(target=front, args=(listener,), daemon=True).start()
    for port, to in [(https, listener.getsockname()[1]), (https + 1, serve(SignIn))]:
        children.append(subprocess.Popen(["tailscale", "serve", f"--https={port}", f"http://127.0.0.1:{to}"],
                                         stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL))
        # Two at once and Tailscale refuses the second.
        while f"http://127.0.0.1:{to}\"" not in subprocess.check_output(["tailscale", "serve", "status", "--json"]).decode():
            if children[-1].poll() is not None:
                raise RuntimeError(f"tailscale does not serve {port}")
            time.sleep(0.2)
    copies += [start(), start()]
    say(f"join at https://{host}:{https}   control 127.0.0.1:{serve(Control)}")
    for line in sys.stdin:
        print(do(line.strip()), end="", flush=True)
    while True:
        time.sleep(3600)  # `signal.pause` ends when a child does.
finally:
    for child in children:
        child.terminate()
    for child in children:
        try:
            child.wait(30)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()
    subprocess.run([pg + "/pg_ctl", "-D", data, "-w", "-m", "fast", "stop"], capture_output=True)
    os.rmdir(sockets)
    say("ended")

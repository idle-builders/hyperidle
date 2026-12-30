#!/usr/bin/env python3
"""One Mac's half of a call between two, against `office.py`: the app's call page, no window, no microphone.

    tools/two-macs/caller.py <server address> <name of the other device> [seconds, 60]

Needs `cargo test --locked -p hyperidle-audio --lib --no-run` first. Start it on both Macs. Each sends
a tone of its own and measures the other's. Exit 0 and `GOOD` when the other was heard to the end.
"""
import collections, glob, json, os, subprocess, sys, threading, time
sys.dont_write_bytecode = True
from client import Live, ask, sign_in

server, partner = sys.argv[1].rstrip("/"), sys.argv[2]
seconds = int(sys.argv[3]) if len(sys.argv) > 3 else 60
root = os.path.abspath(os.path.join(os.path.dirname(__file__), "../.."))
built = [f for d in ("deps", "build/hyperidle-audio/*/out") for f in glob.glob(f"{root}/target/debug/{d}/hyperidle_audio-*")
         if os.access(f, os.X_OK) and os.path.isfile(f) and "." not in os.path.basename(f)]
if not built:
    sys.exit("Build the call page first: cargo test --locked -p hyperidle-audio --lib --no-run")
program = max(built, key=os.path.getmtime)


def say(*words):
    print(time.strftime("%H:%M:%S"), *words, flush=True)


def post(path, input):
    """The answer; asks again while the server is away."""
    while True:
        try:
            status, _, body = ask("POST", f"{server}/api/{path}", json.dumps(input),
                                  {"X-API-Key": key, "Content-Type": "application/json"})
            if status == 200:
                return json.loads(body)["data"]
            if status < 500:
                sys.exit(f"{path}: {status} {body[:300]}")
        except OSError:
            pass
        time.sleep(0.3)


def until(what, done):
    end = time.monotonic() + 600
    while time.monotonic() < end:
        if found := done():
            return found
        time.sleep(0.5)
    sys.exit(f"never: {what}")


key = sign_in(server)
me = json.loads(ask("GET", server + "/api/health/auth", None, {"X-API-Key": key})[2])["userId"]
mine = post("actions/search_users", {"ids": [me]})[0]["name"]
other = until("the other Mac", lambda: [u for u in post("actions/search_users", {"kind": "human"}) if u["name"] == partner])[0]["id"]


def inside(message):
    payload = message["payload"]
    return [] if payload.get("endedAt") else [p["id"] for p in payload["people"] if not p.get("leftAt")]


def running():
    for t in post("actions/search_threads", {"member": me}):
        if t.get("title") == "A call":
            for m in post("actions/open_thread", {"id": t["id"]})["messages"]:
                if m["type"] == "huddle" and other in inside(m):
                    return t["id"], m


first = mine < partner
if first:
    room = post("actions/adjust_thread", {"host": {"kind": "user", "id": me}, "title": "A call", "members": [me, other]})["thread"]["id"]
    message = post("actions/send_message", {"threadId": room, "huddle": {}})["message"]
    before = []
else:
    room, message = until("a call to join", running)
    before = inside(message)
    post("actions/adjust_thread", {"id": room, "message": {"id": message["id"], "huddle": "join"}})
huddle = message["id"]
tone, theirs = (440, 880) if first else (880, 440)
say("in the call as", mine)

page = subprocess.Popen([program], env=os.environ | {"HYPERIDLE_TEST_CALL_PIPE": str(tone)}, text=True, bufsize=1,
                        stdin=subprocess.PIPE, stdout=subprocess.PIPE)
heard, kinds, members, line, faults = [], collections.Counter(), [], None, []
gate, over = threading.RLock(), threading.Event()


def order(**what):
    page.stdin.write(json.dumps(what) + "\n")


def roster():
    global members
    now = inside(post("reads/read_message", {"threadId": room, "messageId": huddle})["message"])
    with gate:
        if me not in now and not over.is_set():
            faults.append(f"{time.strftime('%H:%M:%S')} the server took me out of the call")
        for gone in set(members) - set(now):
            order(op="remove", who=gone)
        members = now
        order(op="roster", others=[[p, me < p] for p in now if p != me])


def listen():
    global line
    breaks = 0
    while not over.is_set():
        try:
            line = Live(server, key, ["thread:" + room])
            line.send({"type": "huddle", "huddleId": huddle})
            roster()
            while True:
                said = line.next()
                if said["type"] == "signal" and said["huddleId"] == huddle and said["from"] != me:
                    with gate:
                        order(op="receive", who=said["from"], data=said["data"])
                elif said.get("topic") == "thread:" + room:
                    roster()
        except (OSError, ValueError):
            if not over.is_set():
                breaks += 1
                say("live line broke")
                time.sleep(0.3)


def events():
    for text in page.stdout:
        event = json.loads(text)
        if event["type"] == "tone":
            heard.append((time.monotonic(), abs(event["hz"] - theirs) < 25))
            continue
        kinds[event["type"]] += 1
        if event["type"] == "ready":
            for who in before:
                with gate:
                    order(op="offer", who=who)
        elif event["type"] == "signal":
            try:
                line.send({"type": "signal", "huddleId": huddle, "to": event["to"], "data": event["data"]})
            except (OSError, AttributeError):
                say("a signal got lost")  # As in the app: the page repairs the link.


began = time.monotonic()
for work in (events, listen):
    threading.Thread(target=work, daemon=True).start()
until("the other's tone", lambda: any(ok for _, ok in heard) or page.poll() is not None)
start = next((at for at, ok in heard if ok), None)
if start is None:
    sys.exit("BAD: the call page ended")
say(f"heard the other after {start - began:.1f} s")
time.sleep(max(0, start + seconds - time.monotonic()))
end = time.monotonic()
good = [start] + [at for at, ok in heard if ok and start <= at <= end - 3] + [end - 3]
over.set()
# A page in a window nobody sees may measure only once a second.
silent = [(round(a - start, 1), round(b - a, 1)) for a, b in zip(good, good[1:]) if b - a > 1.5]
time.sleep(0 if first else 4)  # One leaves first; what both measured ends before that.
post("actions/adjust_thread", {"id": room, "message": {"id": huddle, "huddle": "leave"}})
page.stdin.close()
page.wait(10)
say(f"heard the other's tone in {sum(ok for _, ok in heard)} of {len(heard)} looks; page said {dict(kinds)}")
say(f"silent for more than 1.5 s, as (at, how long): {silent}")
for fault in faults:
    say("FAULT", fault)
bad = faults or (good[-1] - good[-2] > 1)
say("BAD" if bad else "GOOD")
sys.exit(bool(bad))

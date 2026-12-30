#!/usr/bin/env python3
"""One Mac's half of a test against `office.py`: signs in as this device and works for a while.

    tools/two-macs/person.py <server address> <name of the other device> [seconds, 120]

Start it on both Macs; the first waits ten minutes for the other. Both write into one conversation and one document at the same
time and listen on a live connection. At the end each compares what the server holds with what both
wrote, and what it heard live. Exit 0 and `GOOD` when nothing is lost, double or out of order.
"""
import collections, http.client, json, statistics, sys, threading, time
sys.dont_write_bytecode = True
from client import Live, ask, sign_in

server, partner = sys.argv[1].rstrip("/"), sys.argv[2]
seconds = int(sys.argv[3]) if len(sys.argv) > 3 else 120
faults, waits, live, outages = [], [], {}, []
failed = collections.Counter()


def say(*words):
    print(time.strftime("%H:%M:%S"), *words, flush=True)


key = sign_in(server)


def act(name, **input):
    """The answer, or None after the server refused for a reason. Asks again while nobody answers."""
    began = time.monotonic()
    while True:
        try:
            status, _, body = ask("POST", f"{server}/api/actions/{name}", json.dumps(input),
                                  {"X-API-Key": key, "Content-Type": "application/json"})
        except (OSError, http.client.HTTPException) as e:
            status, body = type(e).__name__, b""
        if status == 200:
            return json.loads(body)["data"]
        if status in (400, 401, 403, 404, 409, 422):
            return {"refused": json.loads(body)}
        failed[str(status)] += 1
        assert time.monotonic() - began < 90, f"{name}: no answer for 90 s, last {status}"
        time.sleep(0.3)


def until(what, done, limit=600):
    end = time.monotonic() + limit
    while time.monotonic() < end:
        if found := done():
            return found
        time.sleep(0.5)
    sys.exit(f"never: {what}")


who = json.loads(ask("GET", server + "/api/health/auth", None, {"X-API-Key": key})[2])["userId"]
me = act("search_users", ids=[who])[0]
other = until("the other Mac", lambda: [u for u in act("search_users", kind="human") if u["name"] == partner])[0]
say("signed in as", me["name"], "- the other is", other["name"])
title = "Two Macs at once"
first = me["name"] < partner
if first:
    room = act("adjust_thread", host={"kind": "user", "id": me["id"]}, title=title, members=[me["id"], other["id"]])
    paper = act("edit_document", title=title + " " + time.strftime("%H:%M:%S"), body="start")
    room, paper = room["thread"]["id"], paper["document"]["id"]
    act("send_message", threadId=room, text="paper " + paper)
else:
    def invited():
        for t in act("search_threads", member=me["id"]):
            for m in act("open_thread", id=t["id"]).get("messages", []):
                text = (m.get("payload") or {}).get("text", "")
                if text.startswith("paper ") and not any(
                        (x.get("payload") or {}).get("text") == "ready" for x in act("open_thread", id=t["id"])["messages"]):
                    return t["id"], text.split()[1]
    room, paper = until("the invitation", invited)
    act("send_message", threadId=room, text="ready")


def texts():
    return [(m["senderId"], (m.get("payload") or {}).get("text", "")) for m in act("open_thread", id=room)["messages"]]


until("ready", lambda: any(t == "ready" for _, t in texts()))
say("both are here:", room, paper)
over, heard = threading.Event(), threading.Event()


def listen():
    """What the app does: hears that something changed, then reads it; after a break reads all."""
    down = None
    while not heard.is_set():
        line = None
        try:
            line = Live(server, key, ["thread:" + room, "document:" + paper])
            if down:
                outages.append(time.monotonic() - down)
                down = None
            while not heard.is_set():
                if line.next().get("topic") == "thread:" + room:
                    now = time.time()
                    for who, text in texts():
                        if who == other["id"] and text.startswith("n ") and text not in live:
                            live[text] = now - float(text.split()[2])
        except (OSError, ValueError):
            pass
        finally:
            if line:
                line.close()
        down = down or time.monotonic()
        time.sleep(0.2)


def write():
    """Lines at the end of one document, both Macs at once; the version tells who came too late."""
    n = late = 0
    while not over.is_set():
        now = act("open_document", id=paper)["document"]
        mark = f"{me['name']} {n}."
        if mark not in now["body"].split("\n"):  # An unanswered save may have been kept.
            done = act("edit_document", id=paper, version=now["version"], body=now["body"] + "\n" + mark)
            if "refused" in done:
                if [p["code"] for p in done["refused"].get("problems", [])] != ["stale"]:
                    faults.append(f"line {n} refused: {done}")
                    return n, late
                late += 1
                continue
        n += 1
        over.wait(1)
    return n, late


wrote = []
ears, pen = threading.Thread(target=listen, daemon=True), threading.Thread(target=lambda: wrote.append(write()))
ears.start()
pen.start()
sent, end = 0, time.monotonic() + seconds
while time.monotonic() < end:
    began = time.monotonic()
    text = f"n {sent} {time.time():.3f}"
    if "refused" in (r := act("send_message", threadId=room, text=text, clientKey=f"{me['name']}-{room}-{sent}")):
        faults.append(f"message {sent} refused: {r}")
    waits.append(time.monotonic() - began)
    sent += 1
    time.sleep(0.5)
over.set()
pen.join()
lines = wrote[0][0]
act("send_message", threadId=room, text=f"end {sent} {lines}")
theirs = until("the other's end", lambda: next((t.split() for w, t in texts() if w == other["id"] and t.startswith("end ")), None))
time.sleep(1)
heard.set()

held = texts()[::-1]
body = act("open_document", id=paper)["document"]["body"].split("\n")
for who, name, count, marks in [(me["id"], me["name"], sent, lines), (other["id"], partner, int(theirs[1]), int(theirs[2]))]:
    if (got := [int(t.split()[1]) for w, t in held if w == who and t.startswith("n ")]) != list(range(count)):
        faults.append(f"messages of {name}: wrote {count}, server holds {len(got)}: {got}")
    if (got := [l for l in body if l.startswith(name + " ")]) != [f"{name} {i}." for i in range(marks)]:
        faults.append(f"lines of {name}: wrote {marks}, document holds {len(got)}")
if set(live) != {t for w, t in held if w == other["id"] and t.startswith("n ")}:
    faults.append(f"what came live from {partner} is not what the server holds")
if not (sent and lines and int(theirs[1]) and int(theirs[2])):
    faults.append("somebody wrote nothing")
ms = lambda values: f"median {statistics.median(values) * 1000:.0f} ms, longest {max(values) * 1000:.0f} ms" if values else "none"
say(f"sent {sent} messages ({ms(waits)}) and {lines} lines ({wrote[0][1]} saves came second)")
say(f"heard {len(live)} of {theirs[1]} live ({ms(list(live.values()))}, both clocks)")
say(f"live line broke {len(outages)} times {[round(o, 1) for o in outages]}; requests asked again: {dict(failed)}")
for fault in faults:
    say("FAULT", fault)
say("BAD" if faults else "GOOD")
sys.exit(bool(faults))

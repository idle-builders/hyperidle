#!/usr/bin/env python3
"""The slow heartbeat of a test over days: runs beside the app on each Mac, without any AI.

    tools/two-macs/steady.py <server address> <name of the other device> <folder> <hours> [minutes between, 10]

Each round sends one numbered message and adds one line to a document both Macs write, then reads
all of both Macs: a number that is missing, double or out of order is a fault. `<folder>/steady.csv`
gets the memory and number of HyperIdle's processes and the free disk, `<folder>/faults.log` the
faults. Ends by itself. Started again with the same folder, it goes on where it stopped.
"""
import collections, csv, http.client, json, os, shutil, subprocess, sys, time
sys.dont_write_bytecode = True
from client import ask, sign_in

server, partner, folder, hours = sys.argv[1].rstrip("/"), sys.argv[2], sys.argv[3], float(sys.argv[4])
pause = float(sys.argv[5]) * 60 if len(sys.argv) > 5 else 600
os.makedirs(folder, exist_ok=True)
title, end, told = "Steady", time.time() + hours * 3600, set()
kept = os.path.join(folder, "steady.json")
state = json.load(open(kept)) if os.path.exists(kept) else {"next": 0}


def fault(text):
    """Once per text, so that a lost message does not fill the log for days."""
    if text not in told:
        told.add(text)
        with open(os.path.join(folder, "faults.log"), "a") as f:
            print(time.strftime("%Y-%m-%d %H:%M:%S"), text, file=f)


def act(name, **input):
    status, _, body = ask("POST", f"{server}/api/actions/{name}", json.dumps(input),
                          {"X-API-Key": state["key"], "Content-Type": "application/json"})
    if status != 200:
        raise OSError(f"{name}: {status} {body[:200]!r}")
    return json.loads(body)["data"]


def meet():
    """Who is who, the room and the document. The name that sorts first makes both."""
    if "key" not in state:
        state["key"] = sign_in(server)
        who = json.loads(ask("GET", server + "/api/health/auth", None, {"X-API-Key": state["key"]})[2])["userId"]
        state["me"] = act("search_users", ids=[who])[0]
    if "other" not in state:
        found = [u for u in act("search_users", kind="human") if u["name"] == partner]
        if not found:
            return False
        state["other"] = found[0]
    me, other = state["me"], state["other"]
    if "paper" not in state and me["name"] < partner:
        room = act("adjust_thread", host={"kind": "user", "id": me["id"]}, title=title, members=[me["id"], other["id"]])
        state["room"] = room["thread"]["id"]
        state["paper"] = act("edit_document", title=title, body="start")["document"]["id"]
        act("send_message", threadId=state["room"], text="paper " + state["paper"])
    elif "paper" not in state:
        for thread in act("search_threads", member=me["id"]):
            for m in act("open_thread", id=thread["id"]).get("messages", []):
                text = (m.get("payload") or {}).get("text", "")
                if m["senderId"] == other["id"] and text.startswith("paper "):
                    state["room"], state["paper"] = thread["id"], text.split()[1]
    return "paper" in state


def order(what, got, least):
    wrong = [n for n, times in collections.Counter(got).items() if times > 1]
    if wrong:
        fault(f"{what}: double {wrong[:10]}")
    if missing := sorted(set(range(max(got + [least - 1]) + 1)) - set(got)):
        fault(f"{what}: missing {missing[:10]}")
    if not wrong and got != sorted(got):
        fault(f"{what}: out of order")


def round_():
    n, me, other = state["next"], state["me"], state["other"]
    act("send_message", threadId=state["room"], text=f"s {n}", clientKey=f"steady-{me['id']}-{state['room']}-{n}")
    mark = f"{me['name']} {n}."
    for _ in range(20):
        now = act("open_document", id=state["paper"])["document"]
        if mark in now["body"].split("\n"):
            break
        try:
            act("edit_document", id=state["paper"], version=now["version"], body=now["body"] + "\n" + mark)
        except OSError as e:
            if "stale" not in str(e):
                raise
            time.sleep(0.5)
    else:
        fault(f"line {n} could not be saved in 20 tries")
    state["next"] = n + 1
    said = [(m["senderId"], (m.get("payload") or {}).get("text", "")) for m in act("open_thread", id=state["room"])["messages"]][::-1]
    lines = act("open_document", id=state["paper"])["document"]["body"].split("\n")
    for who, least in [(me, n + 1), (other, 0)]:
        order(f"messages of {who['name']}", [int(t[2:]) for w, t in said if w == who["id"] and t.startswith("s ")], least)
        order(f"lines of {who['name']}", [int(l[len(who["name"]) + 1:-1]) for l in lines if l.startswith(who["name"] + " ")], least)


def measure(answer):
    """Megabytes and number per program of the test app and the test server; nothing of the real app."""
    seen = collections.defaultdict(lambda: [0, 0])
    for line in subprocess.check_output(["ps", "-axo", "rss=,command="], text=True).splitlines():
        size, command = line.split(None, 1)
        if "HyperIdle Development" in command or "/release/hyperidle-server" in command:
            name = "postgres" if "postgres" in command else next(
                (p for p in ("native", "host", "server", "runner", "menu", "speech-helper") if f"hyperidle-{p}" in command), "other")
            seen[name][0] += int(size) // 1024
            seen[name][1] += 1
    path = os.path.join(folder, "steady.csv")
    new = not os.path.exists(path)
    with open(path, "a", newline="") as f:
        out = csv.writer(f)
        if new:
            out.writerow(["time", "answer_s", "free_gb", "processes: megabytes/number"])
        out.writerow([time.strftime("%Y-%m-%d %H:%M"), answer, shutil.disk_usage(folder).free // 10**9,
                      " ".join(f"{k}:{v[0]}/{v[1]}" for k, v in sorted(seen.items()))])


down = None
while time.time() < end:
    began = time.monotonic()
    try:
        if meet():
            round_()
        answer = round(time.monotonic() - began, 2)
        if down:
            fault(f"the server answers again after {round((time.time() - down) / 60)} min")
            down = None
    except (OSError, ValueError, KeyError, http.client.HTTPException) as e:
        answer, down = "none", down or time.time()
        fault(f"no round: {type(e).__name__} {str(e)[:200]}")
    with open(os.open(kept, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
        json.dump(state, f)
    measure(answer)
    time.sleep(min(pause, max(0, end - time.time())))

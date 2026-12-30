#!/usr/bin/env python3
"""Asks the running app of a profile whether an agent runs on this Mac; `take` is **Move here**.

    tools/two-macs/holds.py <profile folder> state|take <agent id>
"""
import json, os, socket, sys

profile, kind, agent = sys.argv[1:]
os.chdir(profile)  # A socket's path may be short only.
with open("connection.json") as f:
    boot = json.load(f)["bootId"]
with socket.socket(socket.AF_UNIX) as line:
    line.settimeout(20)
    line.connect("host.sock")
    line.sendall(b"call" + boot.encode() + json.dumps({"type": kind, "reqId": "1", "agentId": agent}).encode() + b"\n")
    print(line.recv(8192).decode())

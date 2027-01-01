#!/usr/bin/env python3
"""Control a QEMU screen: qmp.py SOCKET shot FILE.png | key a-b | click X Y | move X Y | wakeup | reset

X and Y are pixels of a 1280x800 screen.
"""
import json
import socket
import sys
import time

WIDTH, HEIGHT = 1280, 800


def main():
    path, action, *args = sys.argv[1:]
    s = socket.socket(socket.AF_UNIX)
    s.connect(path)
    f = s.makefile("rw")
    f.readline()

    def run(command, **arguments):
        f.write(json.dumps({"execute": command, "arguments": arguments}) + "\n")
        f.flush()
        while True:
            answer = json.loads(f.readline())
            if "error" in answer:
                sys.exit(f"{command}: {answer['error']['desc']}")
            if "return" in answer:
                return

    def send(*events):
        run("input-send-event", events=list(events))

    def move(x, y):
        for axis, value, size in (("x", x, WIDTH), ("y", y, HEIGHT)):
            send({"type": "abs", "data": {"axis": axis, "value": int(value) * 32767 // size}})

    def button(down):
        send({"type": "btn", "data": {"button": "left", "down": down}})

    run("qmp_capabilities")
    if action == "shot":
        run("screendump", filename=args[0], format="png")
    elif action == "key":
        run("send-key", keys=[{"type": "qcode", "data": k} for k in args[0].split("-")])
    elif action == "wakeup":
        run("system_wakeup")
    elif action == "reset":
        run("system_reset")
    elif action in ("click", "move"):
        move(*args)
        time.sleep(0.3)
        if action == "click":
            button(True)
            time.sleep(0.1)
            button(False)


main()

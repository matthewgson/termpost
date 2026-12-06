#!/usr/bin/env python3
"""Time common tasks in termpost and in Mail.app / Calendar.app scripting.

    python3 demo/bench.py [--launch]

Runs on your real mailbox, read-only. Each termpost command is a fresh
process (start-up included); the Mail.app and Calendar.app side uses
AppleScript / JavaScript for Automation, which is what a script or an AI
agent would otherwise have to use. Medians of several runs, in ms.

--launch also measures how long Calendar.app and Mail.app take from launch
to a window on screen. It quits each app first (Mail too, so don't use it
while a message is being sent).
"""

import json
import statistics
import subprocess
import sys
import time

TP = "termpost"
RUNS = 5


def run(cmd, timeout=180):
    t = time.perf_counter()
    try:
        subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=timeout, check=True)
    except subprocess.TimeoutExpired:
        return None
    return (time.perf_counter() - t) * 1000


def median(cmd, runs=RUNS, timeout=180):
    xs = []
    for _ in range(runs):
        x = run(cmd, timeout)
        if x is None:
            return None
        xs.append(x)
    return statistics.median(xs)


def osa(script, lang="AppleScript"):
    return ["osascript", "-l", lang, "-e", script]


def fmt(ms, timeout=180):
    if ms is None:
        return f"> {timeout} s (timed out)"
    return f"{ms / 1000:.1f} s" if ms >= 1000 else f"{ms:.0f} ms"


def main():
    newest = json.loads(subprocess.check_output([TP, "list", "--inbox", "--limit", "1"]))[0]
    rows = []

    def row(task, tp_cmd, apple_cmd, runs=RUNS, timeout=180):
        a = median(tp_cmd)
        b = median(apple_cmd, runs, timeout)
        rows.append((task, fmt(a), fmt(b, timeout), f"{b / a:.0f}×" if b else f"> {timeout * 1000 / a:.0f}×"))
        print(f"{task:38} {fmt(a):>10} {fmt(b, timeout):>22}", flush=True)

    row("List the unread messages in the inbox",
        [TP, "list", "--unread", "--limit", "50"],
        osa('tell application "Mail" to get subject of (messages of inbox whose read status is false)'))
    row("Read the newest message",
        [TP, "read", str(newest["id"])],
        osa(f'Application("Mail").accounts.byName({json.dumps(newest["account"])}).mailboxes.byName({json.dumps(newest["mailbox"])})'
            f'.messages.byId({newest["id"]}).content()', "JavaScript"))
    row("Find messages with “meeting” in the subject",
        [TP, "search", "meeting", "--limit", "200"],
        osa('tell application "Mail" to get subject of (messages of inbox whose subject contains "meeting")'),
        runs=1, timeout=120)
    ms = median([TP, "events", "--days", "7"])
    print(f"{'termpost: events in the next 7 days':38} {fmt(ms):>10}")

    if "--launch" in sys.argv:
        # Quits the app, then times launch → first window (System Events).
        for app in ["Calendar", "Mail"]:
            subprocess.run(osa(f'tell application "{app}" to quit'))
            time.sleep(4)
            js = f'''const se = Application("System Events");
const t0 = Date.now();
Application("{app}").launch();
while (true) {{ try {{ if (se.processes.byName("{app}").windows.length > 0) break; }} catch (e) {{}} delay(0.02); }}
Date.now() - t0;'''
            ms = float(subprocess.check_output(osa(js, "JavaScript")).decode().strip())
            print(f"{app + '.app: launch to first window':38} {fmt(ms):>10}")

    print("\n| Task | termpost | Mail.app / Calendar.app scripting | Faster by |\n|---|---|---|---|")
    for r in rows:
        print("| " + " | ".join(r) + " |")


if __name__ == "__main__":
    main()

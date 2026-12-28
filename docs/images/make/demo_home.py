"""An invented home folder for Hearth's screenshots: three made-up projects, their sessions, quotas and claims.

    python docs/images/make/demo_home.py <empty folder>

Then run Hearth with the environment it prints. Everything in it is fiction: no real project, person or conversation.
"""
import json
import os
import subprocess
import sys
import uuid
from datetime import datetime, timedelta, timezone

NOW = datetime.now(timezone.utc)
HOME = os.path.abspath(sys.argv[1])
CODE = os.path.join(HOME, "code")
CLAUDE = os.path.join(HOME, ".claude", "projects")
AGY = os.path.join(HOME, ".gemini", "antigravity-cli", "brain")
STATE = os.path.join(HOME, ".hearth")


def at(seconds_ago):
    return (NOW - timedelta(seconds=seconds_ago)).strftime("%Y-%m-%dT%H:%M:%S.%fZ")


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)


def uid(name):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, "hearth-demo/" + name))


def touch(path, seconds_ago):
    t = (NOW - timedelta(seconds=seconds_ago)).timestamp()
    os.utime(path, (t, t))


def claude(name, project, branch, title, turns, tokens, end, agents=(), model="claude-opus-5-6"):
    """A Claude Code session. `turns`: (role, text or (tool, input)); the last one was `end` seconds ago."""
    sid, cwd = uid(name), os.path.join(CODE, project)
    folder = os.path.join(CLAUDE, project)
    base = {"sessionId": sid, "cwd": cwd, "gitBranch": branch, "version": "2.1.0"}
    lines = [dict(base, type="custom-title", customTitle=title)]
    step = 38
    for i, (role, body) in enumerate(turns):
        t = at(end + step * (len(turns) - 1 - i))
        row = dict(base, type="user" if role == "user" else "assistant", timestamp=t, uuid=uid(f"{name}-{i}"))
        if role == "user":
            row["message"] = {"role": "user", "content": body}
        else:
            last = i == len(turns) - 1
            tool = isinstance(body, tuple)
            content = {"type": "tool_use", "id": f"t{i}", "name": body[0], "input": body[1]} if tool else {"type": "text", "text": body}
            row["message"] = {
                "role": "assistant", "id": f"m{i}", "model": model, "content": [content],
                "stop_reason": None if last and end < 20 else ("tool_use" if tool else "end_turn"),
                "usage": {
                    "input_tokens": tokens // 60, "output_tokens": tokens // 25,
                    "cache_read_input_tokens": tokens // len(turns), "cache_creation_input_tokens": tokens // 40,
                },
            }
        lines.append(row)
    path = os.path.join(folder, sid + ".jsonl")
    write(path, "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in lines))
    touch(path, end)
    for k, (what, ago) in enumerate(agents):
        aid = f"a{k:02d}{uid(name)[:12].replace('-', '')}"
        rows = [
            dict(base, type="user", isSidechain=True, agentId=aid, timestamp=at(ago + 200), message={"role": "user", "content": what}),
            dict(base, type="assistant", isSidechain=True, agentId=aid, timestamp=at(ago), message={
                "role": "assistant", "id": f"s{k}", "model": "claude-sonnet-5-6", "stop_reason": None if ago < 20 else "end_turn",
                "content": [{"type": "text", "text": "Checking what happens when the queue is full" if ago < 20 else "Done."}],
                "usage": {"input_tokens": 4200, "output_tokens": 2600 + 900 * k, "cache_read_input_tokens": 61000 + 17000 * k},
            }),
        ]
        sub = os.path.join(folder, sid, "subagents", f"agent-{aid}.jsonl")
        write(sub, "".join(json.dumps(r) + "\n" for r in rows))
        touch(sub, ago)
        write(sub.replace(".jsonl", ".meta.json"), json.dumps({"agentType": "general-purpose", "description": what}))
    return sid


HISTORY = []


def agy(name, project, prompt, reply, end, tokens, model="gemini-4-neon-high", steps=3):
    """An Antigravity conversation: a prompt, some tool steps and a reply."""
    cid = uid(name)
    HISTORY.append({"conversationId": cid, "workspace": os.path.join(CODE, project)})
    rows = [{"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE", "created_at": at(end + 30 * steps),
             "content": f"<USER_REQUEST>\n{prompt}\n</USER_REQUEST>"}]
    for i in range(1, steps):
        rows.append({"step_index": i, "source": "MODEL", "type": "GENERIC", "status": "DONE", "created_at": at(end + 30 * (steps - i)), "content": "ok"})
    rows.append({"step_index": steps, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": at(end), "model": model,
                 "input_tokens": tokens // 5, "cache_read_tokens": tokens * 3 // 4, "output_tokens": tokens // 20, "content": reply})
    path = os.path.join(AGY, cid, ".system_generated", "logs", "transcript.jsonl")
    write(path, "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows))
    touch(path, end)
    return cid


for project, branch in (("tidepool", "main"), ("orchard", "main"), ("lantern", "main")):
    root = os.path.join(CODE, project)
    write(os.path.join(root, "README.md"), f"# {project}\n")
    subprocess.run(["git", "init", "-q", "-b", branch, root], check=True)

REPLY = """Checkout no longer waits for the mail server. Slow requests are down from 1.9 s to 210 ms.

| Request | Before | After |
|---|--:|--:|
| Median | 340 ms | **120 ms** |
| Slowest 5% | 1,900 ms | **210 ms** |
| Failed | 0.8% | 0% |

What changed:
- `orders/checkout.rs` puts the receipt on a queue instead of sending it.
- The queue tries again three times, then leaves it for you in `failed_mail`.
- [x] Tests for a mail server that is down
- [ ] An alert when `failed_mail` grows

Shall I add the alert too?"""

# The call the Claude app keeps a session's plan with.
PLAN = "mcp__ccd_turn__update_plan"

claude("checkout", "tidepool", "fix/slow-checkout", "Make checkout fast again", [
    ("user", "Checkout takes two seconds for some people. Find out why and fix it."),
    ("assistant", ("Bash", {"command": "cargo test checkout", "description": "Run the checkout tests"})),
    ("assistant", ("Read", {"file_path": "orders/checkout.rs"})),
    ("assistant", "The slow part is the receipt: checkout sends the email itself, and waits for the mail server before it answers."),
    ("user", "Then don't wait for it, but no receipt may get lost."),
    ("assistant", (PLAN, {"items": [
        {"content": "Put the receipt on a queue", "status": "in_progress"}, {"content": "Try again when the mail server is down", "status": "pending"},
        {"content": "Measure before and after", "status": "pending"}, {"content": "Alert when failed_mail grows", "status": "pending"}]})),
    ("assistant", ("Edit", {"file_path": "orders/checkout.rs"})),
    ("assistant", ("Bash", {"command": "cargo test", "description": "Run every test"})),
    ("assistant", REPLY),
    ("user", "Yes, please."),
    ("assistant", (PLAN, {"done": [1, 2, 3], "start": 4})),
    ("assistant", ("Bash", {"command": "cargo test alerts", "description": "Run the tests for the new alert"})),
], 2_400_000, 6, agents=[("Review the queue for lost receipts", 9), ("Load test before and after", 260), ("Find every place that sends mail", 900)])
claude("login", "tidepool", "feat/passkeys", "Sign in with a passkey", [
    ("user", "Add passkeys beside the password login."),
    ("assistant", ("Edit", {"file_path": "auth/passkey.rs"})),
], 910_000, 95)
claude("offline", "orchard", "feat/offline", "Keep working without a connection", [
    ("user", "The app should open and save notes with no connection."),
    ("assistant", "Notes save on the phone first and sync when there is a connection. Two edits of one note keep both."),
], 1_650_000, 1500)
claude("cli", "lantern", "main", "Shell completions for every command", [
    ("user", "Generate completions for bash, zsh and PowerShell."),
    ("assistant", "All three are generated at build time, and `lantern completions <shell>` prints them."),
], 380_000, 9400, model="claude-sonnet-5-6")
claude("flaky", "orchard", "main", "The sync test that fails on Mondays", [
    ("user", "Why does this test only fail on Mondays?"),
    ("assistant", "It compares week numbers, and the server's week starts on Sunday."),
], 240_000, 26000)
agy("icons", "orchard", "Draw a new set of tab bar icons, light and dark", "Twelve icons in two themes, on a 24 px grid.", 12, 420_000)
agy("review", "tidepool", "Review the passkey change before it is merged", "Two findings: the challenge never expires, and a test is missing for a lost device.", 700, 310_000,
    model="claude-opus-5-5-high")
agy("docs", "lantern", "Write the getting started page", "The page takes a new user from install to a first search in five steps.", 5200, 150_000)
agy("palette", "orchard", "Check every colour for contrast", "Four pairs were below 4.5:1. All of them pass now.", 15000, 96_000)
write(os.path.join(os.path.dirname(AGY), "history.jsonl"), "".join(json.dumps(h) + "\n" for h in HISTORY))


def bucket(group, key, window, left, hours):
    return {"provider": "google", "group": group, "id": f"{key}-{window}", "name": f"{window} limit remaining", "window": window,
            "remaining_fraction": left, "reset_time": (NOW + timedelta(hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ"), "description": None}


write(os.path.join(STATE, "quota-cache.json"), json.dumps([
    bucket("Gemini Models", "gemini", "weekly", 0.71, 84), bucket("Gemini Models", "gemini", "5h", 0.93, 3),
    bucket("Claude and GPT models", "3p", "weekly", 0.38, 120), bucket("Claude and GPT models", "3p", "5h", 0.82, 4),
]))
write(os.path.join(STATE, "claude-plan-reading.json"), json.dumps({
    "captured_at": at(240), "source": "a session",
    "five_hour": {"used_percentage": 36, "resets_at": (NOW + timedelta(hours=2, minutes=20)).strftime("%Y-%m-%dT%H:%M:%SZ")},
    "seven_day": {"used_percentage": 44, "resets_at": (NOW + timedelta(days=3)).strftime("%Y-%m-%dT%H:%M:%SZ")},
}))
write(os.path.join(STATE, "claims.json"), json.dumps([
    {"id": f"clm-{100 + i}", "repo": r, "area": a, "provider": p, "session_id": None, "purpose": why, "created_at": at(ago)}
    for i, (r, a, p, why, ago) in enumerate([
        ("tidepool", "orders/", "anthropic", "Receipts go through a queue", 1500),
        ("tidepool", "auth/", "anthropic", "Passkeys beside the password login", 420),
        ("orchard", "assets/icons/", "google", "New tab bar icons", 300),
    ])
]))



def job(n, state, name, repo, who, provider, kind, cores, gb, heavy, expected, waited, ran=None, ended=None, failed=None, alone=False, why=None, place=None):
    """One job of the queue. `waited`, `ran`, `ended`: seconds ago it asked, started, ended."""
    slot = {"id": n, "holder": who, "provider": provider, "repo": repo, "command": f"npm run {kind}", "kind": kind, "pid": 1,
            "weight": {"cores": cores, "ram_mb": round(gb * 1024), "disk": "heavy" if heavy else "light", "exclusive": alone},
            "expected_secs": expected, "state": state, "lease_expires_at": at(-600), "created_at": at(waited),
            "started_at": ran and at(ran), "ended_at": ended and at(ended), "name": name}
    return {"slot": dict(slot, failed=failed) if failed else slot, "position": place, **({"waits_for": why} if why else {})}


JOBS = [
    job(41, "running", "Tests for the receipt queue", "tidepool", "checkout", "anthropic", "test", 4, 3.5, True, 260, 190, 150),
    job(42, "running", "Build the icon sheet", "orchard", "icons", "google", "build", 2, 1.5, False, 95, 50, 40),
    job(43, "queued", "Release build for the phone", "orchard", "offline", "anthropic", "build", 6, 6, True, 420, 130, why="waits for the disk: another job is using it heavily", place=1),
    job(44, "queued", "Tests for signing in with a passkey", "tidepool", "passkeys", "anthropic", "test", 4, 3, True, 180, 75, place=2),
    job(45, "queued", "Measure checkout before and after", "tidepool", "checkout", "anthropic", "bench", 8, 12, False, 240, 20, alone=True, place=3),
    job(40, "done", "Check every colour for contrast", "orchard", "palette", "google", "scan", 1, 0.5, False, 40, 700, 690, 655),
    job(39, "done", "Tests for signing in with a passkey", "tidepool", "passkeys", "anthropic", "test", 4, 3, True, 180, 1500, 1480, 1310, failed="exit code 1"),
    job(38, "done", "Build the shop", "tidepool", "checkout", "anthropic", "build", 4, 4, True, 200, 2400, 2380, 2190),
]
write(os.path.join(STATE, "demo-queue.json"), json.dumps({
    "summary": {"budget": {"cores": 8, "ram_mb": 13312}, "in_use": {"cores": 6, "ram_mb": 5120, "disk_heavy": 1, "exclusive": False, "running": 2},
                "queued": 3, "free_cores": 2, "free_ram_mb": 8192},
    "slots": JOBS, "unread": [],
}))

# Answers nobody opened yet, one of them a question.
write(os.path.join(STATE, "unread.txt"), f"{uid('review')} ?\n{uid('docs')}")

# Its own list of code folders, or Hearth adds this machine's; and the file whose presence means "signed in".
write(os.path.join(STATE, "config.json"), json.dumps({"code_roots": [CODE]}))
write(os.path.join(HOME, ".claude", ".credentials.json"), "{}")

for key, value in (("HEARTH_STATE_DIR", STATE), ("HEARTH_CLAUDE_PROJECTS", CLAUDE),
                   ("HEARTH_AGY_BRAIN", AGY), ("HEARTH_CODE_ROOTS", CODE), ("HEARTH_KEYS_DIR", os.path.join(HOME, "keys")),
                   ("HEARTH_OPENCODE_DB", os.path.join(HOME, "none.db"))):
    print(f"{key}={value}")

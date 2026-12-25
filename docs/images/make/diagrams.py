"""Draws the README's banner and diagrams as PNG, in Hearth's own colours, type and shapes (docs/design-system.md).

    python docs/images/make/diagrams.py <path to Edge or Chrome>

Each picture is an SVG drawn below, rendered headless at twice its size into docs/images. The banner uses
docs/images/focus.png, so make the screenshots first (demo_home.py).
"""
import os
import pathlib
import subprocess
import sys
import tempfile
from html import escape

HERE = pathlib.Path(__file__).resolve().parent
OUT = HERE.parent
BG, SURFACE, RAISED, LINE, STRONG = "#141518", "#1B1C21", "#22242B", "#2A2B31", "#3A3C44"
INK, BODY, MUTED = "#E6E7EC", "#B4B8C5", "#8A90A0"
EMBER, EMBER_BG, GOLD = "#E27D3E", "#281D17", "#F0AE62"
GREEN, GREEN_BG, AMBER, AMBER_BG, RED, RED_BG = "#4CC88E", "#152720", "#E5B45B", "#272015", "#E56F72", "#2B191B"


def text(x, y, s, size=15, color=BODY, weight=400, anchor="start"):
    return f'<text x="{x}" y="{y}" font-size="{size}" fill="{color}" font-weight="{weight}" text-anchor="{anchor}">{escape(s)}</text>'


def box(x, y, w, h, title, *lines, tone=None):
    """A card: a title and up to a few short lines. `tone` "ember" marks the picture's main thing."""
    fill, stroke = (EMBER_BG, "#6B4229") if tone == "ember" else (SURFACE, STRONG)
    out = [f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="10" fill="{fill}" stroke="{stroke}"/>']
    top = y + h / 2 - (len(lines) * 21) / 2 + 6
    out.append(text(x + 20, top, title, 17, INK, 600))
    out += [text(x + 20, top + 23 + 21 * i, s, 14.5, BODY if tone else MUTED) for i, s in enumerate(lines)]
    return "".join(out)


def arrow(points, label=None, at=None, color="#5B606E", dash=False, anchor="middle"):
    d = "M" + " L".join(f"{x} {y}" for x, y in points)
    name = {"#5B606E": "a", EMBER: "e"}[color]
    out = f'<path d="{d}" fill="none" stroke="{color}" stroke-width="1.6" stroke-linejoin="round" marker-end="url(#{name})"{" stroke-dasharray=\'5 5\'" if dash else ""}/>'
    if label:
        out += text(at[0], at[1], label, 14, GOLD if color == EMBER else MUTED, 500, anchor)
    return out


def pill(x, y, s, tone):
    ink, fill = {"green": (GREEN, GREEN_BG), "amber": (AMBER, AMBER_BG), "red": (RED, RED_BG), "idle": (MUTED, RAISED)}[tone]
    w = 20 + 7.6 * len(s)
    return f'<rect x="{x}" y="{y}" width="{w}" height="26" rx="6" fill="{fill}"/>' + text(x + w / 2, y + 18, s, 14, ink, 500, "middle")


def heading(s):
    return text(40, 44, s.upper(), 13, MUTED, 600).replace("<text", '<text letter-spacing="0.8"')


def parts():
    b = [heading("The parts")]
    b.append(arrow([(165, 96), (165, 58), (1105, 58), (1105, 80)], "starts sessions and continues them", (635, 50)))
    for y, t, s in ((96, "hearth-desktop", "the window you work in"), (192, "hearth-tray", "queue and quota, one click away"), (288, "hearth", "terminal UI and commands")):
        b.append(box(40, y, 270, 76, t, s))
        b.append(arrow([(310, y + 38), (390, y + 38), (390, 268), (480, 268)]))
    b.append(box(480, 96, 300, 76, "hearth-mcp", "the same things, as tools for agents"))
    b.append(box(480, 214, 300, 108, "hearth serve", "reads every session once for all,", "runs the build queue, carries mail", tone="ember"))
    b.append(box(480, 392, 300, 76, "~/.hearth", "settings, queue, mail, worktrees"))
    b.append(f'<rect x="954" y="80" width="302" height="242" rx="14" fill="none" stroke="{LINE}"/>')
    for y, t in ((96, "Claude Code"), (172, "Antigravity"), (248, "OpenCode")):
        b.append(box(970, y, 270, 58, t))
    b.append(box(970, 392, 270, 76, "Their own transcripts", "one file per conversation"))
    b.append(arrow([(970, 277), (910, 277), (910, 134), (780, 134)]))
    b.append(arrow([(970, 201), (910, 201), (910, 134), (780, 134)]))
    b.append(arrow([(970, 134), (780, 134)], "tools and mail", (846, 124)))
    b.append(arrow([(630, 172), (630, 214)]))
    b.append(arrow([(630, 322), (630, 392)]))
    b.append(arrow([(1105, 322), (1105, 392)], "write as they work", (1093, 362), anchor="end"))
    b.append(arrow([(780, 290), (850, 290), (850, 430), (970, 430)], "reads, never writes", (838, 362), dash=True, anchor="end"))
    return 1280, 508, "".join(b)


def message():
    b = [heading("Where a message goes")]
    b.append(box(40, 178, 200, 76, "You press Send", "in Hearth"))
    b.append(box(320, 178, 240, 76, "Is it open elsewhere?", "Hearth checks first"))
    b.append(box(690, 84, 260, 86, "Hearth runs the turn", "or adds to one it runs", tone="ember"))
    b.append(box(1010, 84, 230, 86, "A normal message", "saved like any other"))
    b.append(box(690, 270, 260, 86, "It waits in the inbox", "shown as waiting"))
    b.append(box(1010, 270, 230, 86, "Read at its next step", "shown as read"))
    b.append(arrow([(240, 216), (320, 216)]))
    b.append(arrow([(560, 200), (620, 200), (620, 127), (690, 127)], "no", (606, 160), anchor="end"))
    b.append(arrow([(560, 232), (620, 232), (620, 313), (690, 313)], "yes", (606, 282), anchor="end"))
    b.append(arrow([(950, 127), (1010, 127)]))
    b.append(arrow([(950, 313), (1010, 313)]))
    b.append(arrow([(820, 270), (820, 170)], "Continue here: ends it there first", (834, 226), EMBER, anchor="start"))
    return 1280, 396, "".join(b)


def queue():
    b = [heading("The build queue")]
    x0, unit = 330, 76
    for i in range(0, 12):
        x = x0 + i * unit
        b.append(f'<line x1="{x}" y1="80" x2="{x}" y2="300" stroke="{LINE}"/>')
    rows = [
        (92, "Agent A", "cargo test, 3 cores", 0, 0, 5, "runs at once"),
        (166, "Agent B", "cargo build, 4 cores", 1, 5, 6, "runs when all four cores are free"),
        (240, "Agent C", "lint, 1 core", 2, 2, 2, "fits beside A"),
    ]
    for y, who, what, asked, start, length, note in rows:
        b.append(text(40, y + 22, who, 17, INK, 600) + text(40, y + 44, what, 14.5, MUTED))
        if start > asked:
            b.append(f'<rect x="{x0 + asked * unit}" y="{y + 7}" width="{(start - asked) * unit - 6}" height="40" rx="7" fill="{AMBER_BG}" stroke="#5A4A2A" stroke-dasharray="5 5"/>')
            b.append(text(x0 + asked * unit + 16, y + 32, "waits its turn", 14.5, AMBER, 500))
        b.append(f'<rect x="{x0 + start * unit}" y="{y + 7}" width="{length * unit - 6}" height="40" rx="7" fill="{GREEN_BG}" stroke="#2C5A45"/>')
        b.append(text(x0 + start * unit + 16, y + 32, note, 14.5, GREEN, 500))
    b.append(text(40, 336, "With backfill on, a short job may pass a big one that is waiting, if it does not make it wait longer.", 15, BODY))
    b.append(text(1240, 336, "time", 14, MUTED, 400, "end"))
    return 1280, 366, "".join(b)


def route():
    b = [heading("Picking a route: who should do this review?")]
    rows = [
        ("1", "Claude Opus", "on your Claude plan", 0.08, RED, "8% left, under its floor of 15%", "Skipped", "red"),
        ("2", "Claude Opus", "on Antigravity", 0.52, GREEN, "52% left", "Picked", "green"),
        ("3", "Gemini Neon", "on Antigravity", 0.71, GREEN, "71% left", "Next in line", "idle"),
    ]
    for i, (n, model, where, left, color, note, verdict, tone) in enumerate(rows):
        y = 74 + i * 84
        picked = verdict == "Picked"
        b.append(f'<rect x="40" y="{y}" width="1200" height="70" rx="10" fill="{EMBER_BG if picked else SURFACE}" stroke="{"#6B4229" if picked else STRONG}"/>')
        b.append(text(66, y + 41, n, 16, MUTED, 600))
        b.append(text(104, y + 41, model, 17, INK, 600) + text(222, y + 41, where, 15, BODY))
        b.append(f'<rect x="520" y="{y + 32}" width="180" height="7" rx="3.5" fill="{RAISED}"/><rect x="520" y="{y + 32}" width="{180 * left}" height="7" rx="3.5" fill="{color}"/>')
        b.append(text(722, y + 41, note, 15, BODY))
        b.append(pill(1100, y + 22, verdict, tone))
    return 1280, 344, "".join(b)


def boxed():
    b = [heading("A boxed run")]
    b.append(box(40, 150, 220, 92, "You hand over a fix", "or a review"))
    b.append(box(330, 150, 250, 92, "A fresh worktree", "a copy of your project,", "made for this job"))
    b.append(box(650, 134, 270, 124, "Antigravity works in it", "no shell, web or tools", "no other agents", "files: only this copy", tone="ember"))
    b.append(box(990, 74, 250, 92, "Only the copy changed", "you get the changes", "to look at and take"))
    b.append(box(990, 226, 250, 92, "Your project changed", "the job fails", "and says what it touched"))
    b.append(arrow([(260, 196), (330, 196)]))
    b.append(arrow([(580, 196), (650, 196)]))
    b.append(arrow([(920, 180), (955, 180), (955, 120), (990, 120)]))
    b.append(arrow([(920, 212), (955, 212), (955, 272), (990, 272)]))
    b.append(text(785, 288, "Hearth compares the copy and", 14, MUTED, 500, "middle") + text(785, 307, "your project, before and after", 14, MUTED, 500, "middle"))
    return 1280, 350, "".join(b)


def phone():
    b = [heading("Your phone and your other PCs")]
    b.append(f'<rect x="40" y="76" width="560" height="284" rx="14" fill="none" stroke="{LINE}"/>')
    b.append(text(64, 106, "This PC", 15, BODY, 600))
    b.append(box(64, 124, 236, 92, "Your agents", "sessions, queue,", "what each plan has left"))
    b.append(box(64, 244, 236, 92, "Settings, Phones", "who may connect,", "which projects they see"))
    b.append(box(360, 172, 216, 116, "The door for phones", "off until you open it,", "hides keys, and projects", "you did not tick", tone="ember"))
    b.append(arrow([(300, 170), (330, 170), (330, 206), (360, 206)]))
    b.append(arrow([(300, 290), (330, 290), (330, 254), (360, 254)]))
    b.append(box(900, 84, 340, 116, "Your phone", "follows sessions, queue and plans", "if you allow it on the PC: answers,", "sends messages, stops an agent"))
    b.append(box(900, 252, 340, 92, "Your other PC", "shows these sessions in its own list,", "and changes nothing here"))
    b.append(arrow([(576, 206), (740, 206), (740, 142), (900, 142)]))
    b.append(arrow([(576, 254), (740, 254), (740, 298), (900, 298)]))
    b.append(text(666, 172, "encrypted,", 14, MUTED, 500, "middle") + text(666, 191, "on your network", 14, MUTED, 500, "middle"))
    return 1280, 396, "".join(b)


def pairing():
    b = [heading("Connecting a phone")]
    steps = [
        (40, "1. Tick projects", "on the PC: what the", "phone will see"),
        (350, "2. Show the code", "works once,", "for ten minutes"),
        (660, "3. Give it to the phone", "it now knows this PC", "by its certificate"),
        (970, "4. It watches", "that is all it can do", "until you say more"),
    ]
    for x, title, *lines in steps:
        b.append(box(x, 74, 270, 96, title, *lines, tone="ember" if x == 970 else None))
    for x in (310, 620, 930):
        b.append(arrow([(x, 122), (x + 40, 122)]))
    heads = (("See your sessions", 350), ("See the queue and plans", 560), ("Answer, send, stop", 810), ("See a private project", 1030))
    b += [text(x, 226, s, 14.5, MUTED, 500) for s, x in heads]
    rows = [
        ("A phone that watches", (("Yes", "green"), ("Yes", "green"), ("No", "idle"), ("Never", "red"))),
        ("A phone you let answer", (("Yes", "green"), ("Yes", "green"), ("Yes", "green"), ("Never", "red"))),
        ("Another PC", (("Yes", "green"), ("No", "idle"), ("No", "idle"), ("Never", "red"))),
    ]
    for i, (who, cells) in enumerate(rows):
        y = 242 + i * 50
        b.append(f'<line x1="40" y1="{y}" x2="1240" y2="{y}" stroke="{LINE}"/>')
        b.append(text(40, y + 32, who, 16, INK, 600))
        b += [pill(x, y + 13, word, tone) for (word, tone), (_, x) in zip(cells, heads)]
    b.append(text(40, 424, "You change this, or remove a phone, on the PC at any time. A removed one is cut off at once.", 15, BODY))
    return 1280, 454, "".join(b)


def held():
    b = [heading("An answer goes on without the window")]
    b.append(box(40, 84, 270, 92, "Hearth's window", "you send a message,", "and read the answer"))
    b.append(box(500, 84, 300, 92, "A small hidden program", "one for each answer: it holds", "the agent and notes all it says", tone="ember"))
    b.append(box(990, 84, 250, 92, "The agent", "works as always"))
    b.append(arrow([(310, 130), (500, 130)], "starts it, then follows", (404, 118)))
    b.append(arrow([(800, 130), (990, 130)], "runs", (894, 118)))
    b.append(box(40, 256, 270, 92, "The window goes away", "you quit, it crashes,", "or Hearth is updated"))
    b.append(box(500, 256, 300, 92, "The answer goes on", "a question to you waits", "for up to 12 hours"))
    b.append(box(990, 256, 250, 92, "You open Hearth again", "it shows what came", "and follows on"))
    b.append(arrow([(175, 176), (175, 256)], dash=True))
    b.append(arrow([(310, 302), (500, 302)]))
    b.append(arrow([(800, 302), (990, 302)]))
    b.append(arrow([(650, 176), (650, 256)]))
    return 1280, 384, "".join(b)


def banner():
    shot = (OUT / "focus.png").as_uri()
    icon = (OUT.parent / "brand" / "hearth.svg").as_uri()
    b = [
        '<defs><linearGradient id="fade"><stop offset="0" stop-color="#0F1013"/><stop offset="0.28" stop-color="#0F1013" stop-opacity="0.72"/>'
        '<stop offset="0.6" stop-color="#0F1013" stop-opacity="0"/></linearGradient>'
        '<clipPath id="win"><rect x="610" y="56" width="900" height="560" rx="12"/></clipPath></defs>',
        '<rect width="1280" height="400" fill="#0F1013"/>',
        f'<g clip-path="url(#win)"><image href="{shot}" x="610" y="56" width="924" height="560"/></g>',
        '<rect x="610" y="56" width="900" height="560" rx="12" fill="none" stroke="#3A3C44"/>',
        '<rect x="560" width="720" height="400" fill="url(#fade)"/>',
        f'<image href="{icon}" x="72" y="92" width="76" height="76"/>',
        text(168, 148, "Hearth", 54, INK, 600),
        text(74, 222, "One calm place for your coding agents.", 25, INK, 500),
        text(74, 262, "See every session, write to any of them,", 19, BODY),
        text(74, 290, "and let them share one machine.", 19, BODY),
        text(74, 336, "Claude Code   ·   Antigravity   ·   OpenCode", 15, MUTED, 500),
    ]
    return 1280, 400, "".join(b)


def page(w, h, body):
    fonts = "".join(
        f"@font-face{{font-family:Figtree;font-weight:{wt};src:url('{(HERE / 'fonts' / f'Figtree-{name}.ttf').as_uri()}')}}"
        for wt, name in ((400, "Regular"), (500, "Medium"), (600, "SemiBold"))
    )
    heads = "".join(
        f'<marker id="{i}" viewBox="0 0 10 10" refX="8.5" refY="5" markerWidth="8" markerHeight="8" orient="auto"><path d="M1 1 L9 5 L1 9" fill="none" stroke="{c}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></marker>'
        for i, c in (("a", "#5B606E"), ("e", EMBER))
    )
    return (
        f"<!doctype html><meta charset=utf-8><style>{fonts}*{{margin:0}}body{{background:{BG}}}svg{{display:block;font-family:Figtree}}</style>"
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><defs>{heads}</defs>'
        f'<rect width="{w}" height="{h}" fill="{BG}"/>{body}</svg>'
    )


def main():
    browser = sys.argv[1]
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        for name, draw in (("banner", banner), ("parts", parts), ("message", message), ("queue", queue), ("route", route), ("boxed-run", boxed), ("phone", phone), ("pairing", pairing), ("held", held)):
            w, h, body = draw()
            src = pathlib.Path(tmp, name + ".html")
            src.write_text(page(w, h, body), encoding="utf-8")
            subprocess.run([
                browser, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--allow-file-access-from-files", "--force-device-scale-factor=2",
                f"--user-data-dir={os.path.join(tmp, 'profile')}", f"--window-size={w},{h}", f"--screenshot={OUT / (name + '.png')}", src.as_uri(),
            ], check=True, capture_output=True, timeout=60)
            print(name)


main()

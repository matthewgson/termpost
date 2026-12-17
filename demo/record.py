#!/usr/bin/env python3
"""Record the GIFs in docs/media from `termpost demo` (made-up data).

    cargo build --release && python3 demo/record.py [scene ...]
    python3 demo/record.py themes   # a screenshot per colour scheme


Needs vhs (https://github.com/charmbracelet/vhs), ffmpeg, ImageMagick, jq
and the JetBrainsMono Nerd Font. Each scene is a list of steps; the script
turns it into a VHS tape, keeps a clock of when each caption starts, records
an MP4, burns the captions in with ffmpeg and exports a GIF.
"""

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release"
OUT = ROOT / "docs" / "media"
WIDTH, HEIGHT, FONT = 1280, 720, 15
TYPE_MS = 70  # VHS typing speed for keys and short text
FONT_CAPTION = "/System/Library/Fonts/Menlo.ttc"

WORK = Path(tempfile.mkdtemp(prefix="termpost-rec-"))
VIMRC = WORK / "demo.vim"
VIMRC.write_text(
    "set termguicolors\ncolorscheme retrobox\nset number\nset laststatus=2\nset noswapfile\n"
    "set shortmess+=I\nset cmdheight=1\nset nowrap\n"
)


class Scene:
    def __init__(self, name, launch, prelude=()):
        self.name, self.launch, self.prelude = name, launch, list(prelude)
        self.lines, self.t, self.caps = [], 0.0, []

    # --- steps -------------------------------------------------------------
    def cap(self, text):
        self.end_cap()
        self.caps.append([text, self.t, None])

    def end_cap(self):
        if self.caps and self.caps[-1][2] is None:
            self.caps[-1][2] = self.t

    def sleep(self, s):
        self.lines.append(f"Sleep {s}s")
        self.t += s

    def keys(self, s, gap=0.45):
        """Type normal-mode keys one at a time, `gap` seconds apart."""
        for ch in s:
            q = '"\\""' if ch == '"' else f'"{ch}"'
            self.lines.append(f"Type {q}")
            self.t += TYPE_MS / 1000
            self.sleep(gap)

    def key(self, k, gap=0.45, n=1):
        """A special key: Enter, Escape, Tab, Space, Ctrl+L …"""
        for _ in range(n):
            self.lines.append(k)
            self.t += TYPE_MS / 1000
            self.sleep(gap)

    def text(self, s, ms=45):
        q = s.replace("\\", "\\\\").replace('"', '\\"')
        self.lines.append(f'Type@{ms}ms "{q}"')
        self.t += len(s) * ms / 1000

    # --- output ------------------------------------------------------------
    def tape(self, mp4):
        env = {
            "PATH": f"{BIN}:/opt/homebrew/bin:/usr/bin:/bin",
            "EDITOR": f"nvim -u {VIMRC} -i NONE",
            "TERMPOST_DEMO_THEME": "gruvbox",
            "PS1": "%F{cyan}~/demo%f %F{yellow}❯%f ",
        }
        head = [
            f"Output {mp4.name}",
            "Set Shell zsh",
            'Set FontFamily "JetBrainsMono Nerd Font"',
            f"Set FontSize {FONT}",
            f"Set Width {WIDTH}",
            f"Set Height {HEIGHT}",
            "Set Padding 10",
            "Set Framerate 24",
            f"Set TypingSpeed {TYPE_MS}ms",
            'Set Theme { "background": "#282828", "foreground": "#ebdbb2", "black": "#282828", "red": "#cc241d", "green": "#98971a", "yellow": "#d79921", "blue": "#458588", "magenta": "#b16286", "cyan": "#689d6a", "white": "#a89984", "brightBlack": "#928374", "brightRed": "#fb4934", "brightGreen": "#b8bb26", "brightYellow": "#fabd2f", "brightBlue": "#83a598", "brightMagenta": "#d3869b", "brightCyan": "#8ec07c", "brightWhite": "#ebdbb2", "cursor": "#ebdbb2", "selection": "#504945" }',
        ]
        head += [f'Env {k} "{v}"' for k, v in env.items()]
        body = ["Hide", 'Type "unsetopt PROMPT_SP; clear"', "Enter"] + self.prelude
        if self.launch:
            body += [f'Type "{self.launch}"', "Enter", "Sleep 2.5s"]
        else:
            body += ['Type "clear"', "Enter", "Sleep 0.5s"]
        body += ["Show"] + self.lines
        return "\n".join(head + body) + "\n"


def caption_png(text, path):
    subprocess.run(
        ["magick", "-background", "none", "-fill", "white", "-font", FONT_CAPTION, "-pointsize", "22",
         f"label:{text}", str(WORK / "t.png")], check=True)
    w, h = map(int, subprocess.check_output(["magick", str(WORK / "t.png"), "-format", "%w %h", "info:"]).split())
    pw, ph = w + 44, h + 22
    subprocess.run(
        ["magick", "-size", f"{pw}x{ph}", "xc:none", "-fill", "rgba(17,17,17,0.88)", "-stroke", "rgba(142,192,124,0.9)",
         "-strokewidth", "2", "-draw", f"roundrectangle 1,1 {pw - 2},{ph - 2} 14,14", str(WORK / "t.png"),
         "-gravity", "center", "-composite", str(path)], check=True)


def render(scene):
    mp4 = WORK / f"{scene.name}.mp4"
    tape = WORK / f"{scene.name}.tape"
    tape.write_text(scene.tape(mp4))
    print(f"[{scene.name}] recording ({scene.t:.1f}s)…", flush=True)
    subprocess.run(["vhs", str(tape)], check=True, cwd=WORK, stdout=subprocess.DEVNULL)
    scene.end_cap()
    inputs, chain, last = ["-i", str(mp4)], [], "0:v"
    for i, (text, a, b) in enumerate(scene.caps):
        png = WORK / f"{scene.name}-cap{i}.png"
        caption_png(text, png)
        inputs += ["-i", str(png)]
        out = f"v{i}"
        chain.append(f"[{last}][{i + 1}:v]overlay=x=(W-w)/2:y=H-h-58:enable='between(t,{a:.2f},{b:.2f})'[{out}]")
        last = out
    capped = WORK / f"{scene.name}-cap.mp4"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", *inputs, "-filter_complex", ";".join(chain), "-map", f"[{last}]",
                    "-c:v", "libx264", "-crf", "16", "-pix_fmt", "yuv420p", str(capped)], check=True)
    OUT.mkdir(parents=True, exist_ok=True)
    gif = OUT / f"{scene.name}.gif"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(capped), "-vf",
                    "fps=12,split[a][b];[a]palettegen=max_colors=128:stats_mode=diff[p];[b][p]paletteuse=dither=none:diff_mode=rectangle",
                    str(gif)], check=True)
    shutil.copy(capped, OUT / f"{scene.name}.mp4") if os.environ.get("KEEP_MP4") else None
    print(f"[{scene.name}] {gif.relative_to(ROOT)}  {gif.stat().st_size / 1e6:.1f} MB")


# ---------------------------------------------------------------------------
# Scenes

def mail():
    s = Scene("mail", "termpost demo mail")
    s.cap("termpost: Apple Mail in your terminal  (demo data)")
    s.sleep(2.2)
    s.cap("j / k move through your inboxes")
    s.keys("jj", gap=0.6)
    s.sleep(0.8)
    s.cap("l opens the conversation; the focused pane is highlighted")
    s.keys("l")
    s.sleep(1.8)
    s.cap("za unfolds the quoted text")
    s.keys("za")
    s.sleep(1.0)
    s.keys("jjjjjj", gap=0.18)
    s.sleep(0.8)
    s.cap("J / K step through the messages of the thread")
    s.keys("J", gap=1.2)
    s.keys("J", gap=1.2)
    s.cap("h goes back; s flags, e archives, dd deletes")
    s.keys("h", gap=0.8)
    s.keys("jj", gap=0.6)
    s.keys("s", gap=1.0)
    s.keys("j", gap=0.6)
    s.keys("e", gap=1.4)
    s.cap("u undoes it: the message is back in the inbox")
    s.keys("u", gap=1.8)
    s.cap("Undo goes back step by step: delete, archive, move, flag, read")
    s.keys("dd", gap=0.25)
    s.sleep(1.0)
    s.keys("u", gap=1.8)
    s.cap("h again focuses the sidebar: accounts and mailboxes")
    s.keys("h", gap=0.8)
    s.keys("jjjjj", gap=0.35)
    s.keys("l", gap=1.6)
    s.cap("Actions run through Mail.app, so every account keeps syncing")
    s.sleep(2.4)
    return s


def reply():
    s = Scene("reply", "termpost demo mail")
    s.cap("r opens the reply in a compose pane beside the conversation")
    s.sleep(1.2)
    s.keys("r", gap=1.8)
    s.cap("It is a small vim: i to write above the quote, then :wq")
    s.keys("i", gap=0.2)
    s.text("Noon on Friday works. See you at Elm Street!")
    s.sleep(0.4)
    s.key("Escape", gap=0.4)
    s.text(":wq", ms=120)
    s.key("Enter", gap=1.0)
    s.cap("y sends; e edits again, m opens in Mail, p postpones, D discards")
    s.sleep(1.2)
    s.keys("y", gap=0.6)
    s.cap("It waits out Mail's undo-send delay (u takes it back)")
    s.sleep(5.0)
    s.cap("Sent: the reply joins the conversation")
    s.sleep(1.0)
    s.keys("l", gap=2.6)
    return s


def search():
    s = Scene("search", "termpost demo mail")
    s.cap("/ filters the list as you type")
    s.sleep(0.8)
    s.keys("/", gap=0.3)
    s.text("priya", ms=140)
    s.sleep(0.6)
    s.key("Enter", gap=1.4)
    s.key("Escape", gap=0.8)
    s.cap("Space / searches every account and folder (about 4 ms)")
    s.key("Space", gap=0.15)
    s.keys("/", gap=0.3)
    s.text("itinerary", ms=120)
    s.key("Enter", gap=1.0)
    s.keys("l", gap=2.5)
    s.cap("A lists attachments; gx opens the HTML in your browser")
    s.sleep(2.2)
    return s


def attachments():
    s = Scene("attachments", "termpost demo mail")
    s.cap("Mail with attachments: a paperclip, the count and the file name")
    s.sleep(2.6)
    s.cap("gA shows only mail with attachments, in any mailbox")
    s.keys("gA", gap=0.3)
    s.sleep(1.8)
    s.cap("A conversation lists every file on top, and who sent it when")
    s.keys("l", gap=2.6)
    s.cap("Tab picks a file: Enter opens it, D saves it to Downloads")
    s.key("Tab", gap=0.9)
    s.key("Tab", gap=0.9)
    s.keys("D", gap=2.2)
    s.cap("Files Mail hasn't downloaded yet are fetched through Mail")
    s.keys("h", gap=0.6)
    s.keys("gA", gap=0.3)
    s.sleep(1.8)
    return s


def calendar():
    s = Scene("calendar", "termpost demo cal")
    s.cap("The calendar: Day, Week, Month, Year and Agenda (D W M Y A)")
    s.sleep(1.4)
    s.keys("M", gap=1.4)
    s.keys("Y", gap=1.2)
    s.keys("A", gap=1.4)
    s.keys("W", gap=1.0)
    s.cap("h / l change day; Tab cycles events; Enter shows details")
    s.keys("hh", gap=0.6)
    s.key("Tab", gap=0.7, n=2)
    s.key("Enter", gap=2.6)
    s.key("Escape", gap=0.6)
    s.cap("o creates an event in the compose pane: just fill in the fields")
    s.keys("o", gap=1.4)
    s.text("Coffee with Maya")
    s.key("Escape", gap=0.3)
    s.keys("jjcc", gap=0.15)
    s.text("Start: today 17:00")
    s.key("Escape", gap=0.2)
    s.keys("jcc", gap=0.15)
    s.text("End: today 18:00")
    s.key("Escape", gap=0.2)
    s.keys("jjA", gap=0.15)
    s.text("Blue Door Cafe")
    s.key("Escape", gap=0.4)
    s.text(":wq", ms=120)
    s.key("Enter", gap=1.2)
    s.cap("Saved to Calendar.app through EventKit")
    s.key("Tab", gap=0.5)
    s.sleep(2.0)
    return s


def split():
    s = Scene("split", "termpost demo split")
    s.cap("Mail and calendar side by side")
    s.sleep(2.0)
    s.cap("Ctrl-h / Ctrl-l move between panes")
    s.key("Ctrl+L", gap=1.2)
    s.keys("jj", gap=0.4)
    s.key("Ctrl+H", gap=1.2)
    s.cap(": opens a command popup; Tab completes commands and arguments")
    s.keys(":", gap=0.5)
    s.text("the", ms=150)
    s.sleep(0.6)
    s.key("Tab", gap=0.5)
    s.key("Space", gap=0.2)
    s.text("to", ms=150)
    s.sleep(1.0)
    s.key("Tab", gap=0.8)
    s.key("Enter", gap=1.4)
    s.cap("Space opens the which-key menu")
    s.key("Space", gap=2.6)
    s.cap("Space t previews 23 colour schemes live")
    s.keys("t", gap=1.0)
    s.key("Down", gap=0.75, n=7)
    s.key("Escape", gap=1.2)
    return s


def agent():
    s = Scene("agent", "", prelude=[
        'Type "termpost demo accounts >/dev/null; export TERMPOST_DEMO=$TMPDIR/termpost-demo"', "Enter", "Sleep 1s"])
    s.cap("Every command prints JSON, for scripts and AI agents")
    s.sleep(0.6)
    s.text("termpost list --unread | jq -c '.[] | {id, from: .from.name, subject}'", ms=28)
    s.key("Enter", gap=2.4)
    s.cap("Read a message, or a whole thread with --thread")
    s.text("termpost read 4 | jq -r .body", ms=30)
    s.key("Enter", gap=2.4)
    s.cap("Agents send through the same outbox and undo delay")
    s.text("termpost send --reply 4 --body 'Noon works, see you Friday!' | jq -c", ms=28)
    s.key("Enter", gap=2.2)
    s.cap("…so you can still cancel before it leaves")
    s.text("termpost cancel $(termpost outbox | jq -r '.[0].id') | jq -c '{cancelled, subject}'", ms=26)
    s.key("Enter", gap=2.4)
    s.cap("The calendar too: list, add and delete events")
    s.text("termpost events --days 2 | jq -c '.[] | {title, start}'", ms=28)
    s.key("Enter", gap=3.0)
    return s


THEMES_OUT = OUT / "themes"


def themes():
    """One screenshot of the mail view per colour scheme, for the README."""
    names = [t["name"] for t in __import__("json").loads(
        subprocess.check_output([str(BIN / "termpost"), "themes"]))]
    THEMES_OUT.mkdir(parents=True, exist_ok=True)
    s = Scene("themes", "")
    s.lines = ["Hide"]
    for n in names:
        s.lines += [f'Type "TERMPOST_DEMO_THEME={n} termpost demo mail"', "Enter", "Sleep 2.5s",
                    'Type "jj"', "Sleep 0.3s", 'Type "l"', "Sleep 0.5s", 'Type "h"', "Sleep 5.5s",
                    f'Screenshot "{WORK / (n + ".png")}"', "Sleep 0.3s",
                    "Space", 'Type "qq"', "Sleep 1s", 'Type "clear"', "Enter", "Sleep 0.3s"]
    s.lines += ["Show", "Sleep 0.2s"]
    mp4 = WORK / "themes.mp4"
    tape = WORK / "themes.tape"
    tape.write_text(s.tape(mp4).replace("Set Padding 10", "Set Padding 0"))
    print(f"[themes] {len(names)} screenshots…", flush=True)
    subprocess.run(["vhs", str(tape)], check=True, cwd=WORK, stdout=subprocess.DEVNULL)
    # VHS leaves a margin in its own background colour round the terminal:
    # find it on a light theme and crop it off every screenshot.
    light = WORK / "catppuccin-latte.png"
    box = subprocess.check_output(["magick", str(light), "-fuzz", "3%", "-trim", "-format", "%wx%h%X%Y", "info:"],
                                  text=True).strip() if light.exists() else None
    for n in names:
        out = THEMES_OUT / f"{n}.png"
        crop = ["-crop", box, "+repage"] if box else []
        subprocess.run(["magick", str(WORK / f"{n}.png"), *crop, "-resize", "960x", "-strip", "+dither", "-colors", "160",
                        "-define", "png:compression-level=9", str(out)], check=True)
    print(f"[themes] {THEMES_OUT.relative_to(ROOT)}/*.png")


def scene_or_themes(n):
    if n == "themes":
        themes()
    else:
        render(SCENES[n]())


SCENES = {f.__name__: f for f in [mail, reply, attachments, search, calendar, split, agent]}

if __name__ == "__main__":
    names = sys.argv[1:] or list(SCENES)
    for n in names:
        scene_or_themes(n)
    shutil.rmtree(WORK, ignore_errors=True)

#!/usr/bin/env python3
"""Record actual RDD terminal output as an asciicast, GIF, or PNG."""

import argparse
import codecs
import errno
import json
import math
import os
from pathlib import Path
import re
import select
import shutil
import signal
import struct
import subprocess
import tempfile
import time

ENTER = "\x1b[?1049h"
EXIT = "\x1b[?1049l"
PAINTED = "\x1b[?2026l"
KEYS = {"left": b"\x1b[D", "right": b"\x1b[C", "up": b"\x1b[A",
        "down": b"\x1b[B", "enter": b"\r", "tab": b"\t", "esc": b"\x1b", "graphics": b"g"}
SCENES = {
    "reel": ["spin", "--seed", "42"],
    "wheel": ["wheel", "--seed", "42"],
    "dice": ["dice", "2d6", "--seed", "42"],
    "galton": ["galton", "--labels", "A,B,C,D,E", "--seed", "42"],
    "capsules": ["capsules", "A:3,B:2,C", "--draws", "8", "--seed", "42"],
    "walk": "walk-track",
    "boundary": "boundary-stay",
    "deck": "deck",
    "last-card": "last-card",
    "full-deck": "full-deck",
    "pool": "strategy-pool",
    "renewal": "renewal-keep",
    "composition": "renewal-walk-and-deck",
    "recovery": "recovery",
    "weighted-model": "weighted-model",
    "watch": ["watch"],
    "waiting": ["watch"],
}
PROFILES = {
    "desktop": (72, 18, "unicode", "nord"),
    "narrow": (32, 15, "unicode", "nord"),
    "shallow": (76, 9, "unicode", "nord"),
    "ascii": (48, 14, "ascii", "nord"),
    "light": (72, 18, "unicode", "github-light"),
}
GALLERY = ("reel", "wheel", "dice", "galton", "walk", "deck", "pool", "renewal")


def resize(fd, columns, rows):
    import fcntl
    import termios

    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, columns, 0, 0))


def stop(pid):
    """Ensure an interrupted capture leaves its PTY session behind."""
    if os.waitpid(pid, os.WNOHANG)[0]:
        return
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(pid, sig)
        except ProcessLookupError:
            pass
        for _ in range(10):
            if os.waitpid(pid, os.WNOHANG)[0]:
                return
            time.sleep(0.02)
    os.waitpid(pid, 0)


def capture(argv, env, size, cast, *, endpoint, final_size, duration, keys=b""):
    import fcntl
    import pty
    import termios

    master, slave = pty.openpty()
    resize(slave, *size)
    pid = os.fork()
    if pid == 0:
        try:
            os.close(master)
            os.setsid()
            fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
            for fd in range(3):
                os.dup2(slave, fd)
            os.close(slave)
            os.execve(argv[0], argv, env)
        except OSError:
            os._exit(127)
    os.close(slave)
    events = []
    decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
    started = time.monotonic()
    until = started + duration
    deadline = until + 8
    screen = ""
    seen_exit = False
    quit_sent = False
    waited = False
    try:
        while time.monotonic() < deadline:
            now = time.monotonic()
            if endpoint == "watch" and now >= until and not quit_sent:
                os.write(master, b"q")
                quit_sent = True
            if not select.select([master], [], [], 0.04)[0]:
                continue
            try:
                data = os.read(master, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                break
            if not data:
                break
            text = decoder.decode(data)
            screen += text
            if len(screen) > 8 * 1024 * 1024:
                raise RuntimeError("terminal capture exceeded 8 MiB")
            stamp = round(time.monotonic() - started, 4)
            if not seen_exit:
                text = text.split(EXIT, 1)[0]
                if text:
                    events.append([stamp, "o", text])
                seen_exit = EXIT in screen
            if PAINTED in screen and (keys or final_size):
                if final_size:
                    resize(master, *final_size)
                    events.append([stamp, "r", f"{final_size[0]}x{final_size[1]}"])
                    final_size = None
                if keys:
                    os.write(master, keys)
                    keys = b""
                continue
            if not quit_sent and (
                endpoint == "preview" and "Enter replay" in screen
                or endpoint == "still" and PAINTED in screen
            ):
                os.write(master, b"q")
                quit_sent = True
        else:
            raise RuntimeError("RDD did not finish before the capture deadline")
        while True:
            ended, status = os.waitpid(pid, os.WNOHANG)
            if ended:
                waited = True
                break
            if time.monotonic() >= deadline:
                raise RuntimeError("RDD closed its PTY without exiting")
            time.sleep(0.02)
        if status != 0 or ENTER not in screen or PAINTED not in screen or not seen_exit:
            raise RuntimeError(f"RDD did not complete a terminal session (wait status {status})")
        if endpoint in {"preview", "still"} and not quit_sent:
            raise RuntimeError("preview never reached the selected state")
        if endpoint == "watch" and not re.search(r"(?<![0-9])[1-9][0-9]* recent", screen):
            raise RuntimeError("watch captured no decisions")
    finally:
        os.close(master)
        if not waited:
            stop(pid)
    with cast.open("w", encoding="utf-8") as file:
        file.write(json.dumps({"version": 2, "width": size[0], "height": size[1],
                               "env": {"TERM": "xterm-256color"}}) + "\n")
        for event in events:
            file.write(json.dumps(event, ensure_ascii=False) + "\n")


def render(agg, cast, target, theme, font, hold, seconds=None):
    import sys
    if target.suffix == ".png":
        try:
            from PIL import Image
        except ImportError:
            sys.exit("PNG generation requires Pillow")
    with tempfile.TemporaryDirectory(dir=target.parent) as directory:
        gif = Path(directory, "render.gif")
        command = [agg, "--quiet", "--theme", theme, "--font-family", font,
                   "--font-size", "15", "--line-height", "1.25", "--fps-cap", "30",
                   "--idle-time-limit", str(hold), "--last-frame-duration", "1.5"]
        if seconds is not None:
            command.extend(["--select", f"{seconds}s"])
        subprocess.run([*command, cast, gif], check=True, timeout=90)
        if gif.stat().st_size <= 20:
            raise RuntimeError("agg produced an incomplete GIF")
        if target.suffix == ".gif":
            gif.replace(target)
        else:
            with Image.open(gif) as frames:
                frames.seek(frames.n_frames - 1)
                png = Path(directory, "render.png")
                frames.convert("RGB").save(png)
            png.replace(target)


def dimensions(text):
    try:
        cols, rows = map(int, text.lower().split("x"))
    except ValueError as error:
        raise argparse.ArgumentTypeError("expected COLSxROWS") from error
    if not (12 <= cols <= 240 and 5 <= rows <= 70):
        raise argparse.ArgumentTypeError("use 12–240 columns and 5–70 rows")
    return cols, rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scenes", nargs="*", choices=(*SCENES, "gallery"), metavar="SCENE")
    parser.add_argument("--list", action="store_true", help="list the named scenes")
    parser.add_argument("--rdd", type=Path, default=Path("target/release/rdd"))
    parser.add_argument("--agg", default="agg")
    parser.add_argument("--output", type=Path, default=Path("target/recordings"))
    parser.add_argument("--format", choices=("cast", "gif", "png", "both"), default="gif")
    parser.add_argument("--profile", choices=PROFILES, default="desktop")
    parser.add_argument("--size", type=dimensions, help="override COLSxROWS")
    parser.add_argument("--resize", type=dimensions, help="resize after the first frame")
    parser.add_argument("--keys", nargs="+", choices=KEYS, help="keys to send on the first frame")
    parser.add_argument("--sheet", type=Path, help="combine generated PNGs in a two-column sheet")
    parser.add_argument("--appearance", choices=("classic", "signal", "terminal", "mono"), default="classic")
    parser.add_argument("--graphics", choices=("subcells", "characters"),
                        help="select subcell graphics or conventional glyphs")
    parser.add_argument("--font", default="DejaVu Sans Mono,Menlo,Consolas",
                        help="agg font families; the first one installed is used")
    parser.add_argument("--hold", type=float, default=1.0, help="cap long idle gaps in seconds")
    parser.add_argument("--at", type=float, help="export the frame at this elapsed time")
    parser.add_argument("--seconds", type=float, default=22, help="capture duration for watch")
    parser.add_argument("--state-dir", type=Path, help="journal directory for a live observer")
    parser.add_argument("--from-cast", type=Path, help="render an existing asciicast")
    args = parser.parse_args()
    if args.list:
        print("\n".join(SCENES))
        return
    durations = (args.hold, args.seconds) if args.at is None else (args.hold, args.seconds, args.at)
    if (not all(map(math.isfinite, durations)) or args.hold <= 0 or args.seconds <= 0
            or args.at is not None and args.at < 0):
        parser.error("durations must be positive and frame time nonnegative")
    if args.at is not None and args.format != "png":
        parser.error("--at selects one frame for PNG output")
    if args.from_cast and (args.scenes or args.format == "cast" or not args.from_cast.is_file()):
        parser.error("--from-cast takes an existing cast and a GIF or PNG format")
    scenarios = tuple(dict.fromkeys(
        scene for name in args.scenes for scene in (GALLERY if name == "gallery" else (name,))
    ))
    if scenarios and os.name != "posix":
        parser.error("direct recording requires a POSIX PTY; use --from-cast to render an existing capture")
    if not scenarios and not args.from_cast:
        parser.error("name a scene, or use --list")
    if "watch" in scenarios and not args.state_dir:
        parser.error("watch requires --state-dir with the native agent's RDD_STATE_DIR")
    if args.sheet and (args.format not in {"png", "both"} or args.from_cast):
        parser.error("--sheet takes multiple scenes rendered as PNGs")
    sheet = []
    agg = shutil.which(args.agg)
    if args.format != "cast" and agg is None:
        parser.error("agg is required to render images")
    if not args.from_cast and not os.access(args.rdd, os.X_OK):
        parser.error(f"build RDD or specify --rdd: {args.rdd}")
    cols, rows, glyphs, theme = PROFILES[args.profile]
    size = args.size or (cols, rows)
    args.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=args.output) as directory:
        root = Path(directory).resolve()
        for name in scenarios or (args.from_cast.stem,):
            if args.from_cast:
                cast = args.from_cast
            else:
                cast = root / f"{name}.cast"
                command = SCENES[name]
                still = (isinstance(command, str) and args.format == "png"
                         and args.at is None and not args.resize and not args.keys)
                prefs = root / "presentation.json"
                settings = {"glyphs": glyphs, "theme": args.appearance,
                            "hints": not still, "settle_ms": 650,
                            "speed": "off" if still else "normal"}
                if args.graphics:
                    settings["graphics"] = args.graphics
                prefs.write_text(json.dumps(settings))
                env = dict(os.environ, TERM="xterm-256color", RDD_PRESENTATION=str(prefs),
                           RDD_STATE_DIR=str(args.state_dir.resolve() if name == "watch" else root),
                           RDD_JOURNAL="off")
                env.pop("NO_COLOR", None)
                endpoint = {"watch": "watch", "waiting": "still"}.get(name, "exit")
                if isinstance(command, str):
                    command = ["presentation", "--preview", "--example", command]
                    endpoint = "still" if still else "preview"
                capture([str(args.rdd.resolve()), *command], env, size, cast,
                        endpoint=endpoint, final_size=args.resize, duration=args.seconds,
                        keys=b"".join(KEYS[key] for key in args.keys or ()))
            kinds = ["gif", "png"] if args.format == "both" else [args.format]
            for kind in kinds:
                out = args.output / f"{name}.{kind}"
                if kind == "cast":
                    cast.replace(out)
                else:
                    render(agg, cast, out, theme, args.font, args.hold, args.at)
                if kind == "png" and args.sheet:
                    sheet.append(out)
                print(out)
    if sheet:
        from PIL import Image, ImageChops
        cells = []
        for path in sheet:
            with Image.open(path) as frame:
                backdrop = frame.getpixel((0, 0))
                difference = ImageChops.difference(frame, Image.new("RGB", frame.size, backdrop))
                bounds = difference.getbbox()
                if bounds is None:
                    raise RuntimeError(f"{path} has no visible content")
                cells.append(frame.crop(bounds))
        padding = 12
        width = max(cell.width for cell in cells) + padding * 2
        heights = [max(cell.height for cell in cells[i:i + 2]) + padding * 2
                   for i in range(0, len(cells), 2)]
        result = Image.new("RGB", (width * 2, sum(heights)), backdrop)
        y = 0
        for row, height in enumerate(heights):
            for column, cell in enumerate(cells[row * 2:row * 2 + 2]):
                result.paste(cell, (column * width + padding, y + padding))
            y += height
        result.save(args.sheet)
        print(args.sheet)


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        raise SystemExit(f"record: {error}") from error

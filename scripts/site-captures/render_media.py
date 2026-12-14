#!/usr/bin/env python3
"""Render a recorded asciicast to site media: MP4 + WebM clips and PNG stills.

The renderer replays the cast with pyte and draws each frame with Pillow in
the site theme (IBM Plex Mono, #0b0b0f background, purple as the only accent).
It never changes terminal content; it only draws what bashcrab printed.

  render_media.py CAST --name NAME [--still T:FILE ...] [--poster T]
                  [--start S] [--end E] [--hold-end S] [--speed-waits]
"""
from __future__ import annotations

import argparse
import colorsys
import json
import os
from pathlib import Path
import subprocess
import sys

import pyte
from PIL import Image, ImageDraw, ImageFont

FONT_DIR = Path(os.environ.get("PLEX_MONO_DIR", "/usr/share/fonts/truetype/sand-box/google/IBM Plex Mono"))
BG = (0x0B, 0x0B, 0x0F)
FG = (0xE8, 0xE8, 0xEA)
DIM = (0x8A, 0x8A, 0x93)
GREY = (0xA0, 0xA0, 0xA8)
ACCENT = (0xB7, 0x9C, 0xFF)
CURSOR = (0xB7, 0x9C, 0xFF)
CELL_BG = (0x1A, 0x1A, 0x22)
NAMED = {
    "default": FG, "white": FG, "brightwhite": FG, "green": FG, "brightgreen": FG,
    "black": DIM, "brightblack": DIM,
    "red": GREY, "brightred": GREY, "blue": GREY, "brightblue": GREY,
    "magenta": GREY, "brightmagenta": GREY, "cyan": GREY, "brightcyan": GREY,
    "yellow": ACCENT, "brightyellow": ACCENT, "brown": ACCENT,
}
W, PAD = 2400, 80


class DimScreen(pyte.Screen):
    """pyte drops SGR 2 (faint). Track it in the unused blink flag."""

    def select_graphic_rendition(self, *attrs, **kw):
        mapped = []
        for a in attrs:
            mapped.append(5 if a == 2 else 25 if a == 22 else a)
        if 22 in attrs:
            mapped.append(22)
        super().select_graphic_rendition(*mapped)


def colour(name: str, dim: bool) -> tuple:
    if dim:
        return DIM
    if name in NAMED:
        return NAMED[name]
    try:
        r, g, b = (int(name[i:i + 2], 16) / 255 for i in (0, 2, 4))
    except ValueError:
        return FG
    h, l, s = colorsys.rgb_to_hls(r, g, b)
    if s > 0.35 and 0.2 < l < 0.85:
        return ACCENT  # any saturated colour (bashcrab's orange prompt accent) -> purple
    v = int(0x60 + l * (0xE8 - 0x60))
    return (v, v, v + 2)


class Renderer:
    def __init__(self, cols, rows):
        self.cols, self.rows = cols, rows
        size = 33
        while True:
            f = ImageFont.truetype(str(FONT_DIR / "IBMPlexMono-Regular.ttf"), size)
            if f.getlength("M") * cols <= W - 2 * PAD or size < 12:
                break
            size -= 1
        self.font = f
        self.bold = ImageFont.truetype(str(FONT_DIR / "IBMPlexMono-SemiBold.ttf"), size)
        self.cw = f.getlength("M")
        self.lh = round(size * 1.25)
        self.h = rows * self.lh + 2 * PAD
        self.h += self.h % 4
        self.x0 = (W - self.cw * cols) / 2
        asc, desc = f.getmetrics()
        self.base = (self.lh - (asc + desc)) / 2

    def draw(self, screen: pyte.Screen, cursor=True) -> Image.Image:
        im = Image.new("RGB", (W, self.h), BG)
        d = ImageDraw.Draw(im)
        for y in range(self.rows):
            line = screen.buffer[y]
            py = PAD + y * self.lh
            for x in range(self.cols):
                ch = line[x]
                fg = colour(ch.fg, ch.blink)
                bg = None
                if ch.bg != "default":
                    bg = CELL_BG
                if ch.reverse:
                    fg, bg = BG, (fg if fg != DIM else GREY)
                px = self.x0 + x * self.cw
                if bg:
                    d.rectangle([px, py, px + self.cw, py + self.lh], fill=bg)
                if ch.data and ch.data != " ":
                    d.text((px, py + self.base), ch.data, font=self.bold if ch.bold else self.font, fill=fg)
        if cursor and not screen.cursor.hidden:
            cx, cy = screen.cursor.x, screen.cursor.y
            if 0 <= cx < self.cols and 0 <= cy < self.rows:
                px = self.x0 + cx * self.cw
                py = PAD + cy * self.lh
                d.rectangle([px, py + 4, px + 3, py + self.lh - 4], fill=CURSOR)
        return im


def load(cast: Path):
    lines = cast.read_text().splitlines()
    head = json.loads(lines[0])
    return head, [json.loads(l) for l in lines[1:]]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("cast", type=Path)
    ap.add_argument("--name", required=True)
    ap.add_argument("--out", type=Path, default=Path("media-out"))
    ap.add_argument("--still", action="append", default=[], help="T:file.png (2x)")
    ap.add_argument("--poster", type=float, default=None, help="poster time (1200 px)")
    ap.add_argument("--start", type=float, default=0.0)
    ap.add_argument("--end", type=float, default=None)
    ap.add_argument("--hold-end", type=float, default=0.0)
    ap.add_argument("--fps", type=int, default=30)
    ap.add_argument("--no-video", action="store_true")
    a = ap.parse_args()
    a.out.mkdir(parents=True, exist_ok=True)
    head, evs = load(a.cast)
    cols, rows = head["width"], head["height"]
    r = Renderer(cols, rows)
    screen = DimScreen(cols, rows)
    stream = pyte.Stream(screen)
    end = a.end if a.end is not None else evs[-1][0]
    stills = sorted((float(s.split(":", 1)[0]), s.split(":", 1)[1]) for s in a.still)
    if a.poster is not None:
        stills.append((a.poster, "__poster__"))
        stills.sort()
    i = 0

    def advance(t):
        nonlocal i
        while i < len(evs) and evs[i][0] <= t:
            stream.feed(evs[i][2])
            i += 1

    def save_still(name):
        im = r.draw(screen, cursor=True)
        if name == "__poster__":
            im = im.resize((1200, round(r.h * 1200 / W)), Image.LANCZOS)
            name = f"{a.name}-poster.png"
        p = a.out / name
        im.quantize(colors=64, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE).save(p, optimize=True)
        print("still", p, os.path.getsize(p))

    if a.no_video:
        for t, name in stills:
            advance(t)
            save_still(name)
        return
    h2 = round(r.h / 2)
    h2 += h2 % 2
    raw = a.out / f"{a.name}.raw.mp4"
    enc = subprocess.Popen(
        ["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{r.h}",
         "-r", str(a.fps), "-i", "-", "-vf", f"scale=1200:{h2}:flags=lanczos", "-c:v", "libx264",
         "-crf", "16", "-preset", "slow", "-pix_fmt", "yuv420p", "-an", str(raw)], stdin=subprocess.PIPE)
    advance(a.start)
    n = int(((end - a.start) + a.hold_end) * a.fps)
    last = None
    lastkey = None
    si = 0
    while si < len(stills) and stills[si][0] <= a.start:
        save_still(stills[si][1]); si += 1
    for k in range(n):
        t = a.start + k / a.fps
        advance(min(t, end))
        while si < len(stills) and stills[si][0] <= t:
            save_still(stills[si][1]); si += 1
        key = (i, screen.cursor.x, screen.cursor.y, screen.cursor.hidden)
        if key != lastkey:
            last = r.draw(screen).tobytes()
            lastkey = key
        enc.stdin.write(last)
    while si < len(stills):
        advance(stills[si][0])
        save_still(stills[si][1]); si += 1
    enc.stdin.close()
    enc.wait()
    mp4 = a.out / f"{a.name}.mp4"
    webm = a.out / f"{a.name}.webm"
    crf = os.environ.get("MP4_CRF", "23")
    subprocess.check_call(["ffmpeg", "-y", "-loglevel", "error", "-i", str(raw), "-c:v", "libx264", "-crf", crf,
                           "-preset", "veryslow", "-tune", "animation", "-pix_fmt", "yuv420p", "-movflags", "+faststart", "-an", str(mp4)])
    subprocess.check_call(["ffmpeg", "-y", "-loglevel", "error", "-i", str(raw), "-c:v", "libvpx-vp9", "-crf",
                           os.environ.get("WEBM_CRF", "34"), "-b:v", "0", "-row-mt", "1", "-an", str(webm)])
    raw.unlink()
    print("video", mp4, os.path.getsize(mp4), webm, os.path.getsize(webm), f"{n / a.fps:.1f}s", f"1200x{h2}")


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Before/after conversation presentation on light and dark themes.

Renders a realistic multi-step session (read → test → edit → submit) in the
pre-change shell-log style and the pi/Codex-inspired conversation style.

Requires: pyte, pillow. Optional font override via PLEX_MONO_DIR.
"""
from __future__ import annotations

import argparse
import colorsys
from pathlib import Path

import pyte
from PIL import Image, ImageDraw, ImageFont

COLS, ROWS = 96, 32
W, PAD = 1600, 48
SECONDARY = "\x1b[38;5;243m"
RESET = "\x1b[0m"
BOLD = "\x1b[1m"
GREEN = "\x1b[32m"
RED = "\x1b[31m"
MAGENTA = "\x1b[35m"
LEGACY_PROMPT = "\x1b[1;38;5;208m"
DIM = "\x1b[2m"


class DimScreen(pyte.Screen):
    """pyte drops SGR 2 (faint). Track it in the unused blink flag."""

    def select_graphic_rendition(self, *attrs, **kw):
        mapped = []
        for a in attrs:
            mapped.append(5 if a == 2 else 25 if a == 22 else a)
        if 22 in attrs:
            mapped.append(22)
        super().select_graphic_rendition(*mapped)


THEMES = {
    "dark": {
        "bg": (0x0B, 0x0B, 0x0F),
        "fg": (0xE8, 0xE8, 0xEA),
        "dim": (0x8A, 0x8A, 0x93),
        "grey": (0xA0, 0xA0, 0xA8),
        "accent": (0xC0, 0x9A, 0xE8),
        "green": (0x6B, 0xC4, 0x8A),
        "red": (0xE0, 0x6C, 0x75),
        "cell": (0x1A, 0x1A, 0x22),
    },
    "light": {
        "bg": (0xF5, 0xF0, 0xE6),
        "fg": (0x1C, 0x1B, 0x19),
        "dim": (0xC4, 0xBE, 0xB4),
        "grey": (0x6E, 0x6A, 0x62),
        "accent": (0x7A, 0x3F, 0x9E),
        "green": (0x2F, 0x6F, 0x4E),
        "red": (0xA1, 0x33, 0x33),
        "cell": (0xEB, 0xE4, 0xD8),
    },
}


def colour(theme, name: str, dim: bool):
    if dim:
        return theme["dim"]
    named = {
        "default": theme["fg"],
        "white": theme["fg"],
        "brightwhite": theme["fg"],
        "green": theme["green"],
        "brightgreen": theme["green"],
        "black": theme["dim"],
        "brightblack": theme["dim"],
        "red": theme["red"],
        "brightred": theme["red"],
        "blue": theme["grey"],
        "brightblue": theme["grey"],
        "magenta": theme["accent"],
        "brightmagenta": theme["accent"],
        "cyan": theme["grey"],
        "brightcyan": theme["grey"],
        "yellow": theme["accent"],
        "brightyellow": theme["accent"],
        "brown": theme["accent"],
    }
    if name in named:
        return named[name]
    try:
        r, g, b = (int(name[i : i + 2], 16) / 255 for i in (0, 2, 4))
    except ValueError:
        return theme["fg"]
    h, l, s = colorsys.rgb_to_hls(r, g, b)
    if s > 0.35 and 0.2 < l < 0.85:
        return theme["accent"]
    v = int(0x40 + l * (0xC0 - 0x40))
    if theme is THEMES["light"]:
        v = int(0x55 + l * (0x90 - 0x55))
    return (v, v, v)


def sample_before() -> str:
    """Shell-log conversation: raw `$ cmd` + output wall every step."""
    lines = [
        f"{BOLD}> fix the failing parser test{RESET}",
        "",
        "The trailing-comma test fails. I'll look at the parser.",
        "",
        f"{LEGACY_PROMPT}${RESET} {BOLD}rg{RESET} trailing src",
        f"{DIM}… 2 earlier lines · ctrl+o to expand{RESET}",
        f"  {DIM}src/parser.rs:142:    if tok == Tok::Comma {{ return Err(..) }}{RESET}",
        f"  {DIM}tests/parser.rs:88:fn trailing_comma() {{ … }}{RESET}",
        "",
        f"{LEGACY_PROMPT}${RESET} {BOLD}sed{RESET} {DIM}-n{RESET} '120,180p' src/parser.rs",
        f"{DIM}… 52 earlier lines · ctrl+o to expand{RESET}",
        f"  {DIM}120 │ fn parse_list(&mut self) -> Result<Node> {{{RESET}",
        f"  {DIM}142 │     if tok == Tok::Comma {{ return Err(..) }}{RESET}",
        f"  {DIM}180 │ }}{RESET}",
        "",
        f"{LEGACY_PROMPT}${RESET} {BOLD}sed{RESET} {DIM}-i{RESET} 's/Tok::Comma/Tok::Comma \\&\\& !self.peek_close()/' src/parser.rs",
        f"  {DIM}src/parser.rs  +2 -1{RESET}",
        "",
        f"{LEGACY_PROMPT}${RESET} {BOLD}cargo{RESET} test --lib",
        f"{DIM}… 40 earlier lines · ctrl+o to expand{RESET}",
        f"  {DIM}test result: ok. 318 passed; 0 failed; 0 ignored{RESET}",
        "",
        "Fixed: trailing commas are allowed before a closing bracket.",
        "",
        f"> {DIM}Ask bashcrab to do something…{RESET}",
        f"{DIM}sonnet-4.5 · yolo · step 4 · $0.012 · 41s{RESET}",
    ]
    return "\r\n".join(lines) + "\r\n"


def sample_after() -> str:
    """Conversation presentation: intent headers, Explored tree, Edit diff, footer."""
    lines = [
        f"{BOLD}> fix the failing parser test{RESET}",
        "",
        "The trailing-comma test fails. I'll look at the parser.",
        "",
        f"{GREEN}✓{RESET} {BOLD}Explored{RESET}",
        f"  {SECONDARY}└{RESET} {BOLD}Search{RESET}  {MAGENTA}\"trailing\" in src{RESET} {SECONDARY}· 3 matches{RESET}",
        f"    {BOLD}Read{RESET}  {MAGENTA}src/parser.rs:120-180{RESET}",
        f"  {SECONDARY}ctrl+o lists every command{RESET}",
        "",
        f"{GREEN}✓{RESET} {BOLD}Edit{RESET}  {MAGENTA}src/parser.rs{RESET}  +2 −1",
        f"{RED}  142     │ -    if tok == Tok::Comma {{ return Err(..) }}{RESET}",
        f"{GREEN}  142     │ +    if tok == Tok::Comma && !self.peek_close() {{{RESET}",
        f"{GREEN}  143     │ +        return Err(..) }}{RESET}",
        "",
        f"{GREEN}✓{RESET} {BOLD}Test{RESET}  {MAGENTA}cargo test{RESET}  {SECONDARY}318 passed · 0 failed{RESET}",
        f"  {SECONDARY}4.1 s · ctrl+o to expand{RESET}",
        "",
        "Fixed: trailing commas are allowed before a closing bracket.",
        "",
        f"> {SECONDARY}Ask bashcrab to do something…{RESET}",
        f"{SECONDARY}sonnet-4.5 · YOLO · step 4 · $0.012 · 00:41{RESET}",
    ]
    return "\r\n".join(lines) + "\r\n"


def render(text: str, theme_name: str, out: Path) -> None:
    theme = THEMES[theme_name]
    font_dir = Path(
        __import__("os").environ.get(
            "PLEX_MONO_DIR",
            "/usr/share/fonts/truetype/sand-box/google/IBM Plex Mono",
        )
    )
    regular = font_dir / "IBMPlexMono-Regular.ttf"
    bold = font_dir / "IBMPlexMono-SemiBold.ttf"
    if not regular.exists():
        regular = Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf")
        bold = regular
    size = 20
    font = ImageFont.truetype(str(regular), size)
    bold_font = ImageFont.truetype(str(bold), size)
    while font.getlength("M") * COLS > W - 2 * PAD and size > 12:
        size -= 1
        font = ImageFont.truetype(str(regular), size)
        bold_font = ImageFont.truetype(str(bold), size)
    cw = font.getlength("M")
    lh = round(size * 1.25)
    h = ROWS * lh + 2 * PAD
    h += h % 4
    x0 = (W - cw * COLS) / 2
    asc, desc = font.getmetrics()
    base = (lh - (asc + desc)) / 2

    screen = DimScreen(COLS, ROWS)
    stream = pyte.Stream(screen)
    stream.feed(text)
    im = Image.new("RGB", (W, h), theme["bg"])
    d = ImageDraw.Draw(im)
    for y in range(ROWS):
        line = screen.buffer[y]
        py = PAD + y * lh
        for x in range(COLS):
            ch = line[x]
            fg = colour(theme, ch.fg, ch.blink)
            bg = theme["cell"] if ch.bg != "default" else None
            if ch.reverse:
                fg, bg = theme["bg"], (fg if fg != theme["dim"] else theme["grey"])
            px = x0 + x * cw
            if bg:
                d.rectangle([px, py, px + cw, py + lh], fill=bg)
            if ch.data and ch.data != " ":
                d.text(
                    (px, py + base),
                    ch.data,
                    font=bold_font if ch.bold else font,
                    fill=fg,
                )
    out.parent.mkdir(parents=True, exist_ok=True)
    im.save(out, optimize=True)
    print(out, out.stat().st_size)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument(
        "--out",
        type=Path,
        default=Path("docs/conversation-presentation"),
    )
    ap.add_argument(
        "--artifacts",
        type=Path,
        default=Path("/opt/cursor/artifacts/conversation-presentation"),
    )
    args = ap.parse_args()
    for style, sample in (("before", sample_before), ("after", sample_after)):
        text = sample()
        for theme in ("light", "dark"):
            name = f"{style}-{theme}.png"
            render(text, theme, args.out / name)
            render(text, theme, args.artifacts / name)


if __name__ == "__main__":
    main()

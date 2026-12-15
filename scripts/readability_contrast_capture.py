#!/usr/bin/env python3
"""Render before/after conversation-output contrast on light and dark themes.

Does not invent a live agent transcript. It draws the same layout bashcrab
prints for collapsed command output, using the pre-fix ANSI dim body style
and the fixed style (default body + xterm grey 243 secondary labels).

Requires: pyte, pillow. Optional font override via PLEX_MONO_DIR.
"""
from __future__ import annotations

import argparse
import colorsys
from pathlib import Path

import pyte
from PIL import Image, ImageDraw, ImageFont

COLS, ROWS = 88, 28
W, PAD = 1600, 48
SECONDARY = "\x1b[38;5;243m"
DIM = "\x1b[2m"
RESET = "\x1b[0m"
BOLD_PROMPT = "\x1b[1;38;5;208m"
BOLD = "\x1b[1m"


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
        "accent": (0xB7, 0x9C, 0xFF),
        "cell": (0x1A, 0x1A, 0x22),
    },
    # Cream macOS-like light theme matching the maintainer screenshot.
    "light": {
        "bg": (0xF5, 0xF0, 0xE6),
        "fg": (0x1C, 0x1B, 0x19),
        "dim": (0xC4, 0xBE, 0xB4),
        "grey": (0x6E, 0x6A, 0x62),
        "accent": (0x7A, 0x4F, 0xBF),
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
        "green": theme["fg"],
        "brightgreen": theme["fg"],
        "black": theme["dim"],
        "brightblack": theme["dim"],
        "red": theme["grey"],
        "brightred": theme["grey"],
        "blue": theme["grey"],
        "brightblue": theme["grey"],
        "magenta": theme["grey"],
        "brightmagenta": theme["grey"],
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
    # Approximate 256-colour greys (secondary uses 243).
    v = int(0x40 + l * (0xC0 - 0x40))
    if theme is THEMES["light"]:
        v = int(0x55 + l * (0x90 - 0x55))
    return (v, v, v)


YAML_TAIL = [
    "        run: az acr build -r $ACR -t $IMAGE:$TAG -t $IMAGE:latest .",
    "  deploy:",
    "    needs: build",
    "    runs-on: ubuntu-latest",
    "    permissions:",
    "      contents: read",
    "      id-token: write",
    "    steps:",
    "      - uses: azure/login@v2",
    "        with:",
    "          client-id: ${{ secrets.AZURE_CLIENT_ID }}",
    "          tenant-id: ${{ secrets.AZURE_TENANT_ID }}",
    "          subscription-id: ${{ secrets.AZURE_SUBSCRIPTION_ID }}",
    "      - name: Deploy to Container Apps",
    "        run: |",
    "          az containerapp update \\",
    "            --name $APP --resource-group $RG \\",
    "            --image $IMAGE:$TAG",
    "      - name: Smoke check",
    "        run: curl -fsS \"$HEALTH_URL\" | jq .status",
]


def sample(style: str) -> str:
    if style == "before":
        body = DIM
        hint = DIM
    else:
        body = ""
        hint = SECONDARY
    lines = [
        f"{BOLD_PROMPT}${RESET} {BOLD}python3{RESET} -c '…print workflow yaml…'",
        f"{hint}… 110 earlier lines · ctrl+o to expand{RESET}",
    ]
    # Before: 20-line wall. After: 8-line collapsed preview.
    tail = YAML_TAIL if style == "before" else YAML_TAIL[-8:]
    for line in tail:
        if body:
            lines.append(f"  {body}{line}{RESET}")
        else:
            lines.append(f"  {line}")
    lines.append(f"> Ask bashcrab to do something…")
    if style == "before":
        lines[-1] = f"> {DIM}Ask bashcrab to do something…{RESET}"
        lines.append(f"{DIM}/demo · openrouter/deepseek/deepseek-v4.1-flash · yolo ·{RESET}")
    else:
        lines[-1] = f"> {SECONDARY}Ask bashcrab to do something…{RESET}"
        lines.append(
            f"{SECONDARY}/demo · openrouter/deepseek/deepseek-v4.1-flash · yolo ·{RESET}"
        )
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
        # DejaVu is widely available as a fallback for CI/agent VMs.
        regular = Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf")
        bold = regular
    size = 22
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
        default=Path("/opt/cursor/artifacts/readability-contrast"),
    )
    args = ap.parse_args()
    for style in ("before", "after"):
        text = sample(style)
        for theme in ("light", "dark"):
            render(text, theme, args.out / f"{style}-{theme}.png")


if __name__ == "__main__":
    main()

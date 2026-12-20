"""Validate a built manual without external test dependencies."""
from html import unescape
from pathlib import Path
import re
import sys

SITE = Path(__file__).resolve().parents[1]
errors = []

# Overview plus the field-manual pages (compare is a light README/BENCHMARKS digest).
ROUTES = (
    '',
    'install',
    'terminal',
    'run',
    'config',
    'cookbook',
    'compare',
    'how-it-works',
)

for section in ROUTES:
    path = SITE / 'public' / section / 'index.html'
    if not path.is_file():
        errors.append(f'Missing {path.relative_to(SITE)}')
        continue
    html = path.read_text()
    html_plain = unescape(html)
    text = unescape(re.sub('<[^>]+>', '', html))
    if 'width=device-width, initial-scale=1' not in html:
        errors.append(f'{section}: missing viewport')
    if 'og:image' not in html or 'twitter:card' not in html or 'rel="canonical"' not in html:
        errors.append(f'{section}: missing Open Graph / Twitter / canonical tags')
    if 'License MITNC-1.0' not in text:
        errors.append(f'{section}: missing MITNC-1.0 license notice')
    # Wording guardrails from RELEASING.md: inspired by, not a "port" / drop-in.
    # "cargo install bashcrab" is allowed so the Pages build keeps working once
    # v0.1.0 lands on crates.io; pages must still not claim a publish that is not
    # live (overview/install keep source install first until then).
    for forbidden in (r'\bport\b', 'drop-in', 'brew install', 'there is no tool-calling'):
        if re.search(forbidden, text, re.I):
            errors.append(f'{section}: unexpected {forbidden}')
    if section in ('', 'install') and "cargo install --locked --git https://github.com/aliirz/bashcrab --branch main --bin bashcrab" not in text:
        errors.append(f'{section or "Overview"}: missing main install command')
    if section == 'install':
        for phrase in ('git clone https://github.com/aliirz/bashcrab', 'cargo install --path .'):
            if phrase not in text:
                errors.append(f'Install missing: {phrase}')
    if not section:
        for phrase in (
            'A bash-only coding agent.',
            'Inspired by mini-swe-agent. Written in Rust.',
            '1.89',
            'The only tool is bash.',
        ):
            if phrase not in text:
                errors.append(f'Overview missing: {phrase}')
        for asset in (
            '/img/hero.webm',
            '/img/hero.mp4',
            '/img/hero-poster.png',
            '/img/approvals.png',
            '/img/destructive-gate.png',
        ):
            if asset not in html_plain:
                errors.append(f'Overview missing product visual: {asset}')
    if section == 'config' and '/img/agents-md.mp4' not in html_plain:
        errors.append('config: missing clip agents-md')
    if section == 'how-it-works':
        for anchor in ('loop-title', 'loop-desc'):
            if f'id="{anchor}"' not in html:
                errors.append(f'Missing diagram annotation {anchor}')
        if html.count('name="reply"') != 3:
            errors.append('Expected three agent reply paths')
    if section == 'terminal':
        for clip in ('approvals', 'destructive', 'steering', 'long-output'):
            if f'/img/{clip}.mp4' not in html_plain:
                errors.append(f'terminal: missing clip {clip}')
    # Media: every referenced /img/ file exists, every clip is muted, loops inline,
    # has a poster and a size, and never autoplays (motion-site.js starts it only
    # when the reader allows motion).
    for ref in set(re.findall(r'(?:src|poster)="(/img/[^"]+)"', html_plain)):
        if not (SITE / 'public' / ref.lstrip('/')).is_file():
            errors.append(f'{section}: missing media file {ref}')
    for video in re.findall(r'<video[^>]*>', html):
        for attr in ('muted', 'loop', 'playsinline', 'poster=', 'width=', 'height='):
            if attr not in video:
                errors.append(f'{section}: <video> without {attr}')
        if re.search(r'autoplay', video):
            errors.append(f'{section}: <video> must not autoplay')

# The old /ledger/ URL redirects to /terminal/.
legacy = SITE / 'public' / 'ledger' / 'index.html'
if not legacy.is_file() or '/terminal/' not in legacy.read_text():
    errors.append('Missing /ledger/ redirect to /terminal/')

# Size budget from the shot list: stills < 250 KB, hero clip <= 1.5 MB, other clips <= 1 MB.
img = SITE / 'static' / 'img'
for path in sorted(img.glob('*')):
    size = path.stat().st_size
    if path.suffix == '.png' and size >= 250_000:
        errors.append(f'{path.name}: {size} bytes (PNG budget is 250 KB)')
    if path.suffix in ('.mp4', '.webm'):
        budget = 1_500_000 if path.stem == 'hero' else 1_000_000
        if size > budget:
            errors.append(f'{path.name}: {size} bytes (budget is {budget})')

not_found = SITE / 'public' / '404.html'
if not not_found.is_file():
    errors.append('Missing 404.html')
else:
    nf = not_found.read_text()
    if 'Page not found' not in nf or 'href="/"' not in nf:
        errors.append('404.html should extend the manual chrome and link home')
    if 'License MITNC-1.0' not in nf:
        errors.append('404.html missing MITNC-1.0 license notice')

for asset in ('og.png', 'favicon.ico', 'js/motion-12.23.24.mjs', 'motion-site.js'):
    if not (SITE / 'public' / asset).is_file():
        errors.append(f'Missing public asset: {asset}')

css_path = SITE / 'public/site.css'
css = css_path.read_text() if css_path.is_file() else ''
for token in (
    '@media (min-width: 960px)',
    '@media (prefers-reduced-motion: reduce)',
    'animation: none',
    'min-width: 44px',
    'min-height: 44px',
    'overflow-x: auto',
    'overflow-wrap: anywhere',
    '#f6f8fa',
):
    if token not in css:
        errors.append(f'Missing CSS: {token}')
if '#fff7ec' in css.lower():
    errors.append('Unexpected upstream paper colour')
for frames in re.findall(r'@keyframes[^{}]+\{((?:\s*[^{}]+\{[^{}]*\})+)\s*\}', css):
    if re.search(r'\b(width|height|top|margin|left)\s*:', frames):
        errors.append('Animation changes layout')
if errors:
    sys.exit('\n'.join(errors))
print(f'Manual: {len(ROUTES)} routes, public copy, viewport, meta and motion checks passed.')

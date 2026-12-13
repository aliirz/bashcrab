"""Validate a built manual without external test dependencies."""
from html import unescape
from pathlib import Path
import re
import sys

SITE = Path(__file__).resolve().parents[1]
errors = []

# Core routes plus compare / CLI / trajectories added for the launch manual.
ROUTES = (
    '',
    'install',
    'ledger',
    'run',
    'config',
    'cookbook',
    'compare',
    'cli',
    'trajectories',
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
    # Wording guardrails from RELEASING.md: inspired by, not a "port" / drop-in.
    # "cargo install bashcrab" is allowed so the Pages build keeps working once
    # v0.1.0 lands on crates.io; pages must still not claim a publish that is not
    # live (overview/install keep source install first until then).
    for forbidden in (r'\bport\b', 'drop-in', 'brew install', 'there is no tool-calling'):
        if re.search(forbidden, text, re.I):
            errors.append(f'{section}: unexpected {forbidden}')
    if not section:
        for phrase in (
            'A bash-only coding agent.',
            'Inspired by mini-swe-agent. Written in Rust.',
            'git clone https://github.com/aliirz/bashcrab',
            'cargo install --path .',
            '1.89',
            'bash tool call',
        ):
            if phrase not in text:
                errors.append(f'Overview missing: {phrase}')
        for asset in ('/img/plain-scrollback.png', '/img/ledger-approval.png'):
            if asset not in html_plain:
                errors.append(f'Overview missing product visual: {asset}')

not_found = SITE / 'public' / '404.html'
if not not_found.is_file():
    errors.append('Missing 404.html')
else:
    nf = not_found.read_text()
    if 'Page not found' not in nf or 'href="/"' not in nf:
        errors.append('404.html should extend the manual chrome and link home')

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

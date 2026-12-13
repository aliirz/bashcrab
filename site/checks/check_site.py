"""Validate a built manual without external test dependencies."""
from html import unescape
from pathlib import Path
import re
import sys

SITE = Path(__file__).resolve().parents[1]
errors = []
for section in ('', 'install', 'ledger', 'run', 'config', 'cookbook'):
    path = SITE / 'public' / section / 'index.html'
    if not path.is_file():
        errors.append(f'Missing {path.relative_to(SITE)}')
        continue
    html = path.read_text()
    text = unescape(re.sub('<[^>]+>', '', html))
    if 'width=device-width, initial-scale=1' not in html:
        errors.append(f'{section}: missing viewport')
    for forbidden in (r'\bport\b', 'drop-in', 'cargo install bashcrab', 'brew install', 'there is no tool-calling'):
        if re.search(forbidden, text, re.I):
            errors.append(f'{section}: unexpected {forbidden}')
    if not section:
        for phrase in ('A bash-only coding agent.', 'Inspired by mini-swe-agent. Written in Rust.',
                       'git clone https://github.com/aliirz/bashcrab', 'cargo install --path .', '1.89', 'bash tool call'):
            if phrase not in text:
                errors.append(f'Overview missing: {phrase}')
css_path = SITE / 'public/site.css'
css = css_path.read_text() if css_path.is_file() else ''
for token in ('@media (min-width: 960px)', '@media (prefers-reduced-motion: reduce)', 'animation: none',
              'min-width: 44px', 'min-height: 44px', 'overflow-x: auto', '#f6f8fa'):
    if token not in css:
        errors.append(f'Missing CSS: {token}')
if '#fff7ec' in css.lower():
    errors.append('Unexpected upstream paper colour')
for frames in re.findall(r'@keyframes[^{}]+\{((?:\s*[^{}]+\{[^{}]*\})+)\s*\}', css):
    if re.search(r'\b(width|height|top|margin|left)\s*:', frames):
        errors.append('Animation changes layout')
if errors:
    sys.exit('\n'.join(errors))
print('Manual: 6 routes, public copy, viewport and motion checks passed.')

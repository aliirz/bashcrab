// Without JavaScript the contents list stays in the page flow.
const menu = document.querySelector('#menu');
const nav = document.querySelector('#nav');
const scrim = document.querySelector('.scrim');
const article = document.querySelector('main');
const wide = matchMedia('(min-width: 960px)');

function drawer(open, returnFocus = false) {
  document.body.classList.toggle('nav-open', open);
  menu.setAttribute('aria-expanded', String(open));
  menu.textContent = open ? 'Close' : 'Menu';
  scrim.hidden = !open;
  article.inert = open;
  if (open) nav.querySelector('[aria-current]')?.focus();
  else if (returnFocus) menu.focus();
}

if (menu && nav && scrim && article) {
  menu.hidden = false;
  document.body.classList.add('enhanced');
  menu.onclick = () => drawer(scrim.hidden, true);
  scrim.onclick = () => drawer(false, true);
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && !scrim.hidden) drawer(false, true);
  });
  wide.addEventListener('change', () => drawer(false));
  window.addEventListener('pageshow', () => drawer(false));
}

if (navigator.clipboard && article) {
  const live = document.createElement('div');
  live.className = 'live';
  live.setAttribute('aria-live', 'polite');
  live.setAttribute('aria-atomic', 'true');
  article.append(live);

  for (const pre of article.querySelectorAll('pre')) {
    const wrap = document.createElement('div');
    wrap.className = 'snippet';
    const code = pre.querySelector('code');
    const lang = [...(code?.classList || [])].find(c => c.startsWith('language-')) || '';
    if (lang === 'language-sh' || lang === 'language-bash') wrap.classList.add('snippet-shell');
    const label = lang === 'language-sh' || lang === 'language-bash'
      ? 'Copy shell command'
      : lang === 'language-rust'
        ? 'Copy Rust example'
        : lang === 'language-yaml'
          ? 'Copy YAML'
          : lang === 'language-json'
            ? 'Copy JSON'
            : 'Copy code';
    const copy = document.createElement('button');
    copy.className = 'copy';
    copy.type = 'button';
    copy.textContent = 'Copy';
    copy.setAttribute('aria-label', label);
    pre.replaceWith(wrap);
    wrap.append(pre, copy);
    copy.onclick = async () => {
      try {
        await navigator.clipboard.writeText(pre.textContent);
        copy.textContent = 'Copied';
        copy.setAttribute('aria-label', `${label}: copied`);
        live.textContent = 'Copied to clipboard';
      } catch {
        copy.textContent = 'Select to copy';
        live.textContent = 'Copy failed; select the text instead';
      }
      setTimeout(() => {
        copy.textContent = 'Copy';
        copy.setAttribute('aria-label', label);
        live.textContent = '';
      }, 1800);
    };
  }
}

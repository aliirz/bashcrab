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
  if (open) nav.querySelector('[aria-current]').focus();
  else if (returnFocus) menu.focus();
}
menu.hidden = false;
document.body.classList.add('enhanced');
menu.onclick = () => drawer(scrim.hidden, true);
scrim.onclick = () => drawer(false, true);
document.addEventListener('keydown', e => { if (e.key === 'Escape' && !scrim.hidden) drawer(false, true); });
wide.addEventListener('change', () => drawer(false));
window.addEventListener('pageshow', () => drawer(false));
if (navigator.clipboard) for (const pre of article.querySelectorAll('pre')) {
  const wrap = document.createElement('div');
  wrap.className = 'snippet';
  const copy = document.createElement('button');
  copy.className = 'copy';
  copy.textContent = 'Copy';
  copy.setAttribute('aria-label', 'Copy code');
  pre.replaceWith(wrap);
  wrap.append(pre, copy);
  copy.onclick = async () => {
    try { await navigator.clipboard.writeText(pre.textContent); copy.textContent = 'Copied'; }
    catch { copy.textContent = 'Select to copy'; }
    setTimeout(() => { copy.textContent = 'Copy'; }, 1800);
  };
}

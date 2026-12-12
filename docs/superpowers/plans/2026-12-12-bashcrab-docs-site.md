# bashcrab docs site Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A mobile-first Zola manual for bashcrab, with the existing crab mark and no public deploy.

**Architecture:** A branch cut from `cursor/parity-integ-54c8` holds `site/`. Zola renders six markdown pages through one base template. Base CSS is the 390px layout. A `min-width: 960px` query adds the sidebar. A Python checker asserts the built HTML and CSS against the spec. No chart page in this build.

**Tech Stack:** Zola 0.19 or newer, HTML, CSS, Python 3 for `site/checks/check_site.py`. No JS framework. No Google Fonts.

**Spec:** `docs/superpowers/specs/2026-12-12-bashcrab-docs-site-design.md`

## Global Constraints

- Branch `docs-site` from `origin/cursor/parity-integ-54c8`. Do not commit `site/` to `main`.
- Public sentence: "A bash-only coding agent. Inspired by mini-swe-agent. Written in Rust."
- Do not write "port", "100% port", "drop-in", "cargo install bashcrab", "brew install", or "there is no tool-calling".
- Install block is `git clone https://github.com/aliirz/bashcrab` then `cargo install --path .`, and it states Rust 1.89+.
- Default config on that tip is `config/mini.yaml`, which asks for a bash tool call. The quickstart says that. Fences are the textbased config, not the default.
- Do not paste mini's prompt templates. Do not document SWE-bench, ProgramBench, Singularity, Contree, or the parity trackers.
- Coral `#E5603B` only on the crab, the cursor block, focus, and links. Paper colors are sampled from `assets/bashcrab-banner-light.png` and `assets/bashcrab-banner.png`. Not `#fff7ec`.
- IBM Plex Sans and IBM Plex Mono, self-hosted under `site/static/fonts/`.
- Mobile first. Base CSS is for 390px. Sidebar only inside `@media (min-width: 960px)`.
- Header 56px, sticky, `padding-top: env(safe-area-inset-top)`. Hit targets at least 44×44px. Body 16px / 1.5.
- At 390px the page does not scroll sideways. Code blocks scroll inside themselves.
- Drawer opens on tap. Escape, the control, and the scrim close it. No hover-only UI.
- Motion is `transform` and `opacity` only. `prefers-reduced-motion: reduce` shows the still SVG.
- No fake Ledger image. No GitHub Pages, domain, or README link.
- Git author `aliirz <dejavu87@gmail.com>`.

## Review Focus

- A 390px viewport scrolls the page sideways because a code block or the wordmark overflows. Expected: the page width stays within the viewport and the code box scrolls inside itself.
- The drawer cannot be opened or closed without a hover. Expected: a 44px control toggles it, Escape and the scrim close it, and the background does not scroll while it is open.
- The quickstart denies tool-calling, or calls the project a port. Expected: it says the default config asks for one bash tool call, and the forbidden phrases are absent.
- The crab blink changes layout or keeps moving when reduced motion is set. Expected: keyframes use only transform and opacity, and reduced motion disables them.
- Light mode uses mini's cream `#fff7ec`. Expected: the light paper is the sampled banner color.

---

### Task 1: Branch and checker

**Files:**
- Create: `site/checks/check_site.py`
- Modify: none on `main`
- Test: `site/checks/check_site.py`

**Interfaces:**
- Consumes: nothing
- Produces: `python3 site/checks/check_site.py` exits 0 only when `site/public/` contains the pages and CSS rules this plan names. Exit 1 with a line per missing check.

- [ ] **Step 1: Cut the branch without touching `main`**

From the repo root, with the spec and this plan uncommitted:

```bash
git stash push -u -m "docs-site spec" -- docs/superpowers
git fetch origin cursor/parity-integ-54c8
git switch -c docs-site origin/cursor/parity-integ-54c8
git stash pop
```

Expected: branch `docs-site` tracks the integ tip. `main` has no new commit. If `stash pop` conflicts only in `docs/superpowers`, keep the stashed spec.

- [ ] **Step 2: Write the failing checker**

`check_site.py` reads `site/public/**/*.html` and `site/static/site.css` after a build. It fails now because those files do not exist. Assert all of:

- `index.html` contains `A bash-only coding agent.` and `Inspired by mini-swe-agent. Written in Rust.`
- `index.html` contains `width=device-width, initial-scale=1`
- `index.html` contains `git clone https://github.com/aliirz/bashcrab` and `cargo install --path .` and `1.89`
- No built HTML contains, case-insensitive: `100% port`, `drop-in`, `cargo install bashcrab`, `brew install`, `there is no tool-calling`
- Built pages exist for `/`, `/install/`, `/ledger/`, `/run/`, `/config/`, `/cookbook/`
- `site.css` base rules set `overflow-x: clip` on `html, body`
- `site.css` default rules hide `.sidebar` (`display: none` outside a media query)
- `site.css` contains `@media (min-width: 960px)` and, inside it, `.sidebar` shown
- `site.css` contains `min-height: 44px` and `min-width: 44px` on `.hit`
- `site.css` contains `@media (prefers-reduced-motion: reduce)` setting `animation: none` on `.crab`
- `@keyframes` blocks contain no `width`, `height`, `top`, `margin`, or `left`
- `site.css` does not contain `#fff7ec`
- Quickstart HTML contains `bash tool call`

- [ ] **Step 3: Run the checker and confirm it fails**

Run: `python3 site/checks/check_site.py`
Expected: exit 1, missing `site/public` or missing CSS.

- [ ] **Step 4: Commit the checker and the spec on `docs-site`**

```bash
git add docs/superpowers site/checks/check_site.py
git commit -m "docs: add bashcrab site spec and failing site checker"
```

### Task 2: Zola shell, mobile chrome, crab

**Files:**
- Create: `site/config.toml`, `site/templates/base.html`, `site/templates/page.html`, `site/static/site.css`, `site/static/crab.svg`, `site/static/fonts/*`, `site/content/_index.md`, `site/content/install.md`, `site/content/ledger.md`, `site/content/run.md`, `site/content/config.md`, `site/content/cookbook.md`
- Test: `site/checks/check_site.py`

**Interfaces:**
- Consumes: `python3 site/checks/check_site.py`
- Produces: `zola build` from `site/` writes `site/public/` and the checker passes

- [ ] **Step 1: Confirm Zola**

Run: `zola --version`
Expected: 0.19 or newer. If missing, install the official Zola release for this OS. Do not add Zola as a crate dependency of bashcrab.

- [ ] **Step 2: Sample banner colors and copy the mark**

Read the corner pixel of `assets/bashcrab-banner-light.png` and `assets/bashcrab-banner.png`. Write those two hex values as `--paper` and `--ink` in `site/static/site.css`, switched with `prefers-color-scheme`. Copy `assets/bashcrab-mark.svg` to `site/static/crab.svg`. Do not redraw it.

- [ ] **Step 3: Scaffold Zola and the base template**

`site/config.toml`: `base_url = "/"`, `title = "bashcrab"`, markdown highlighting on, no external search.

`base.html` includes the viewport meta, self-hosted Plex faces, a header with the crab SVG (class `crab`) and the wordmark, a `<button class="hit" aria-expanded="false" aria-controls="nav">` labeled Menu, and `<nav id="nav" class="sidebar">` with links Overview, Install, Ledger, Run, Config, Cookbook. A scrim element sits behind the nav. Below 960px the nav is the drawer. At 960px and up the button is not shown and the nav is the sidebar.

Download the OFL IBM Plex Sans and IBM Plex Mono woff2 files from `github.com/IBM/plex` into `site/static/fonts/`. `@font-face` points at those files. Do not use a fonts CDN.

Page content renders in `<main>` with a max measure of 40rem. Code blocks get `overflow-x: auto`.

- [ ] **Step 4: CSS for the phone, then the wide screen**

Base rules, not inside a media query: body margin 0, 16px / 1.5, paper background, no horizontal overflow on `html, body`. Header 56px, sticky, safe-area padding. `.hit` is at least 44×44. `.sidebar` is `display: none` until `.nav-open` on `<body>`, then it is a full-height drawer. `.sidebar` becomes a visible column only inside `@media (min-width: 960px)`.

Crab keyframes blink the cursor block and close the eyes using `transform` and `opacity` only. `@media (prefers-reduced-motion: reduce)` sets `.crab { animation: none; }`.

A few lines of inline script in `base.html` are allowed for the drawer only: toggle `.nav-open` and `aria-expanded`, close on Escape and scrim click, set `overflow: hidden` on `body` while open. No other script.

- [ ] **Step 5: Write the six pages to satisfy the checker**

Overview shows the public sentence, the clone install block, and links to the other pages. Install repeats the source install and Rust 1.89+, and says a published package is not up yet. Ledger describes confirm, the risk line, and typed `y` on a destructive command. Run documents `bashcrab run`, `-y`, and `--no-tui` from `src/main.rs` on this branch, plus the exit codes that branch returns. Config documents `agent` / `model` / `environment` and layered `-c`, and points at `config/mini.yaml` as the default. Cookbook shows a short Rust snippet that matches `examples/hello_world.rs` on this branch. The overview quickstart includes the words `bash tool call`.

- [ ] **Step 6: Build and pass the checker**

```bash
cd site && zola build
python3 checks/check_site.py
```

Expected: both exit 0.

- [ ] **Step 7: Commit**

```bash
git add site docs/superpowers
git commit -m "docs: add mobile-first bashcrab manual site"
```

### Task 3: Phone and wide check

**Files:**
- Modify: `site/static/site.css`, `site/templates/base.html` only if step 2 fails
- Test: manual viewport check, then the same checker

**Interfaces:**
- Consumes: the built site from Task 2
- Produces: a note in the commit message that 390 and 1280 were checked

- [ ] **Step 1: Serve**

Run: `cd site && zola serve`
Expected: a local URL.

- [ ] **Step 2: Check 390×844 and 1280×800**

At 390px: no sideways page scroll, install command visible, Menu opens the five links, Escape closes the drawer, the crab does not shift the header. At 1280px: sidebar visible, Menu hidden, same five links. Light and dark follow the system setting. If either width fails, fix CSS and re-run `python3 site/checks/check_site.py`.

- [ ] **Step 3: Commit any fixes**

```bash
git add site
git commit -m "docs: fix site layout at phone and desktop widths"
```

Skip the commit if step 2 needed no edits.

## Spec coverage

- Branch, copy rules, install truth, tool-calling wording: Task 1 assertions and Task 2 pages.
- Zola, templates, fonts, crab, mobile drawer, motion, reduced motion: Task 2.
- 390 and 1280 check: Task 3.
- Benchmarks page, Pages deploy, README link, Ledger recording: not in this plan, per the spec.

## Self-review

- Checker names every forbidden phrase and the required public sentence.
- Sidebar display rule is specified as default `display: none`, shown only at `min-width: 960px`.
- No chart files in this plan.
- Tasks share one checker path: `python3 site/checks/check_site.py` from the repo root, and `python3 checks/check_site.py` from `site/` after build. Implement the script so both work by resolving `site/` from the script location.

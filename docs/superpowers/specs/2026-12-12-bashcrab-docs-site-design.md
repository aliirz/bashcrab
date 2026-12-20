# bashcrab docs site

Date: 2026-12-12
Status: approved 2026-12-12, with mobile-first added at approval
Size: a small site. Five manual pages now, one benchmarks page later. Not a launch.

## Intent

bashcrab needs a public manual with its own personality. The site is how someone reads the tool before a crates.io or Homebrew package exists.

The public sentence is: a bash-only coding agent, inspired by [mini-swe-agent](https://mini-swe-agent.com/latest/), written in Rust. Do not call it a port, a drop-in replacement, or 100% compatible.

Ali expects bashcrab to lead later comparisons with pi and mini-swe-agent. The site may show that only after the numbers are measured.

## Why this shape

mini-swe-agent.com is a manual. You land in the explanation, the tool is shown as itself, and the doors under that are few. That information shape is what we are taking.

Their skin stays on their site: cream `#fff7ec`, indigo, deep-orange, Roboto, Material icons, floating project bubbles. Copying that skin would make bashcrab look like a reskin.

## Goals

- A static docs site. The homepage is the manual.
- Chrome we own: header, sidebar, type, the crab.
- Personality limited to the existing mark. Coral on the crab and the cursor block. Everything else is quiet.
- Honest install instructions for a tool that is not published yet.
- A reserved benchmarks page whose charts can compare pi, mini-swe-agent, and bashcrab without a redesign.

## Non-goals

- crates.io, docs.rs, Homebrew, a custom tap, GitHub Releases, or install badges that 404.
- Turning the site on for the public before Ali says it can go live, and before `main` matches the product the pages describe.
- A marketing homepage in front of the docs.
- Documenting SWE-bench, ProgramBench, Singularity, Contree, or the parity trackers (`PORT_MAP.md`, `PARITY.md`, `TEST_ORACLE.md`).
- Rewriting the README on `main` or on the integration branch. The site must not import those files. The integration README still says both "100% Rust port" and "there is no tool-calling API."

## Anti-goals

A failure even if the pages build:

- It looks like MkDocs Material, Starlight, Docusaurus, or the Rust book.
- It looks generated: Inter or Geist, purple gradients, glass, bento grids, gradient headlines, a bouncing mascot.
- It claims bashcrab finishes tasks faster, or that it beat pi or mini, before a measured row says so.
- The crab dances, particles drift, or a fake terminal window with traffic lights stands in for the product.

## Constraints

- Repo: `aliirz/bashcrab`. MITNC-1.0. Copyright Ali Raza, 2026.
- Brand assets already in `assets/`: coral crab `#E5603B`, eyes and dark field near `#0F1117`, light banner on a cool gray, wordmark with a block cursor, `$_` on the shell. Do not draw a second crab.
- Rust 1.89+ is the MSRV. `cargo install bashcrab` is not available. Name `bashcrab` is free on crates.io as of 2026-12-12, and still must not be advertised as published.
- `Cargo.toml` excludes `docs/superpowers/`. This spec does not ship in the crate. The site source must not be pulled into the crate either.
- Product the pages describe: `main` at `9c31de0`, where the integration work landed. Plain output is the default and `--tui` opens the Ledger. The model name prefix chooses the provider. Worded as inspired-by. Ledger TUI is the thing that is bashcrab's. Modes are confirm, step, and yolo. Trajectories use `mini-swe-agent-1.1` so mini's inspector can still open them. Say that as compatibility of the file, not as "we are mini."
- Open PRs say do not merge. `site/` is added on a new branch cut from `cursor/parity-integ-54c8` (PR #15 tip). `main` is not touched. The site does not go live, and the README does not link to it, until that product is what `main` is.

## Approaches

1. **Zola, our templates.** Picked. Markdown in the repo. Header, sidebar, and the crab blink are HTML and CSS we write. We build the mobile drawer and the section nav ourselves.
2. **mdBook with a custom theme.** Rejected. Sidebar and search come free, and the page still feels like the Rust book. Fighting that chrome is how a reskin happens.
3. **MkDocs Material.** Dropped. It is mini's stack. A custom CSS coat would still read as their docs.
4. **Starlight, Docusaurus, Nextra.** Dropped. Polished, and already the default look of generated docs sites.

## Decisions Ali made

- Public copy says inspired by mini-swe-agent, written in Rust. It does not say port.
- The site is a docs site. The homepage is the manual. Personality is original, and it stays quiet.
- Build it with Zola and our templates.
- crates.io, Homebrew, and GitHub Releases wait until the product on `main` is the one the pages describe.
- Later, add benchmark charts comparing pi, mini-swe-agent, and bashcrab. Ali is confident bashcrab will lead. That confidence is not copy.
- `site/` lands on a branch cut from `cursor/parity-integ-54c8`. Leave `main` alone.
- The five pages describe the daily tool on that branch: install from source, Ledger, `run`, config, cookbook. If tool-calling is the default there, the quickstart says so. The pages do not say "port" and do not say there is no tool-calling.
- Mobile first. The phone layout is the one that has to feel finished. Wider screens add the sidebar. Motion stays smooth on a phone: CSS only, no scroll-linked animation, no layout thrash.

## Calls the builder should treat as decided

These were proposed in the design conversation and not objected to. Ali can reject them while reading this doc.

- **Type.** IBM Plex Sans for prose and UI. IBM Plex Mono for commands, keys, and chart labels. The wordmark is the drawn one in `assets/`, not a font pretending to be it. Not Roboto. Not Inter.
- **Color.** Sample the light banner corner for the light paper. Sample the dark banner for the dark field. Do not use mini's cream `#fff7ec`. Coral `#E5603B` appears on the crab, the cursor block, focus, and the bashcrab series in a later chart. It is not a second text color for headings.
- **Theme.** Follow `prefers-color-scheme`. Both marks already exist.
- **Motion.** CSS only. The `$_` cursor and the wordmark block blink. The eyes close about every 7 seconds. Claws do not move. `prefers-reduced-motion: reduce` shows the still SVG. No autoplaying demo.
- **No fake Ledger.** `assets/` has banners and marks, not a TUI recording. v1 does not invent a terminal screenshot or a play button. A real capture can be added later, click-to-play, still frame until then.
- **v1 pages.** Overview, Install, Ledger, Run, Config, Cookbook. Overview is `/` and links to the other five. No search in v1. Pagefind can come with the benchmarks page, not before.
- **Benchmarks wait.** The route and the data shape are specified now. The nav link and the charts appear only when `site/data/benchmarks.json` has measured rows. No empty page, no "coming soon" card, no gray bars labeled with a hoped-for win.
- **First chart set, when measured.** Three named series: pi, mini-swe-agent, bashcrab. Metrics: cold start, peak memory, and time-to-first-action on a stated task with the model name recorded. A solve-rate chart is allowed only if all three ran the same model and the same task list. Different products get a one-line note of what each binary was, including version and commit.
- **Chart drawing.** Hairline axes. No gradient fills, no glow, no 3D. bashcrab's series in coral. The other two in two steps of the gray ramp. Static SVG generated at build from the JSON, so the page does not need a chart library.
- **Numbers on the overview.** None. "Written in Rust" is the sentence. The 2026-12-12 cloud-VM figure (about 2 ms vs mini's 254 ms for `--help`) stays out of the manual until someone remeasures on a machine we would stand behind, and even then it belongs on the benchmarks page with the host written next to it.
- **Where the site lives.** `site/` at the repo root of a branch cut from `cursor/parity-integ-54c8`. Do not commit it to `main`. Do not put Zola source in `docs/`. The integration branch already uses `docs/cookbook.md` for crate-level notes. The website cookbook is its own page.
- **Going live.** Prepared, not published. `site/config.toml` uses `base_url = "https://bashcrab.sh"`, `site/static/CNAME` names the domain, and `.github/workflows/pages.yml` runs only on manual dispatch. `site/DEPLOY.md` lists the DNS records and repository settings. Ali owns `bashcrab.sh` as of 2026-12-12, and no DNS record answered on that date. Ownership is not authorization to deploy; the first manual run is the flip, and the README link waits for it.

## Site shape

```
site/
  config.toml
  templates/
    base.html
    page.html
  static/
    crab.svg          # copied from ../assets at build, not redrawn
    site.css
    fonts/            # IBM Plex Sans and IBM Plex Mono, self-hosted
  content/
    _index.md         # overview, the homepage
    install.md
    ledger.md
    run.md
    config.md
    cookbook.md
```

The first build does not add `benchmarks.html`, `benchmarks.md`, or `benchmarks.json`. Those arrive with the later measurements. Self-host the fonts. Do not call Google Fonts at page load.

Header on every page: small crab, wordmark, and a control that opens the page list. No announcement bar. No footer of other products.

## Mobile first

The phone is the layout that has to feel finished. Write the base CSS for a 390px wide screen. Add the sidebar only inside `@media (min-width: 960px)`.

- Viewport: `width=device-width, initial-scale=1`.
- Header height 56px, sticky, with `padding-top: env(safe-area-inset-top)`. The drawer control and every nav link have a 44×44px hit target.
- At 390px the page does not scroll sideways. Code blocks scroll inside their own box.
- Body text 16px, line-height 1.5. Nothing the reader taps is under 16px, so iOS does not zoom the page on focus.
- The drawer is the navigation below 960px. Tap opens it. Escape, the control, and a tap on the scrim close it. Background scroll locks while it is open. No hover-only disclosure.
- Motion uses `transform` and `opacity` only. Do not animate `width`, `height`, `top`, or `margin`. No scroll-linked animation. The blink must not cause layout shift.
- Check both 390×844 and 1280×800. Both show the install command and a way to reach all five pages without horizontal page scroll.

Prose column about 40rem. Sidebar on wide screens lists the same pages. On a narrow screen the links sit in a drawer behind one control. Headings at weight 500 or below. Body around 16px. Commands in mono, in a hairline box, with a copy control that does not introduce an icon set.

Overview, first screen:

```
[crab]  bashcrab

A bash-only coding agent.
Inspired by mini-swe-agent. Written in Rust.

git clone https://github.com/aliirz/bashcrab
cd bashcrab && cargo install --path .

Ledger     Run     Config     Cookbook
```

Install page repeats the source install, states Rust 1.89+, and says a published package is not up yet. It does not show brew or crates commands "for later."

Ledger page describes confirm, the risk line, and typed `y` on a destructive command. It does not claim the TUI matches mini's prompt_toolkit UI. Interactive behavior can be described where it is true. The Ledger look is ours.

Run page: `bashcrab run`, `-y`, `--no-tui`, and the exit codes the integration tip actually returns. Describe only flags that exist on `cursor/parity-integ-54c8`. Name that commit in an HTML comment, not on the page. If the default action path on that commit is tool-calling, say so in the quickstart. Do not copy the README sentence that denies tool-calling.

Config page: YAML shape `agent` / `model` / `environment`, layered `-c`, and the trajectory file. Link to mini's docs for the idea. Do not paste mini's default prompt templates verbatim.

Cookbook page: a short library example in Rust, matching the shape of `examples/hello_world.rs` on the integration branch. If that example is not on the branch the site is built from, the page shows a smaller snippet that compiles against the public API on that branch. Do not document an API the branch does not have.

## Benchmarks page (later)

This page is part of the plan and not part of the first build.

When Ali has measurements, add `site/data/benchmarks.json` and surface the nav link in the same header. One page, three charts, a method note under them.

JSON shape:

```json
{
  "measured_at": "YYYY-MM-DD",
  "host": "machine description a reader can judge",
  "rows": [
    {
      "tool": "bashcrab",
      "version": "git describe or crate version",
      "commit": "full sha",
      "metric": "cold_start_ms",
      "value": 2.05,
      "samples": 25,
      "command": "bashcrab --help"
    }
  ]
}
```

Allowed `tool` values: `bashcrab`, `mini-swe-agent`, `pi`. Allowed `metric` values for the first set: `cold_start_ms`, `rss_mib`, `time_to_first_action_ms`. A later metric `solve_rate` is permitted only when `model` and `task_list` are set on every row in that comparison.

The template refuses to render a chart if any of the three tools is missing for that metric, or if a value is null. It does not interpolate a win. The sentence above the charts names the host, the date, and the commands. It does not say "faster" unless the bashcrab value is lower than both others on that metric. If bashcrab loses a metric, the chart still shows, with no apology and no hiding the row.

`pi` in the charts means the pi coding-agent CLI (`pi`, from the pi-coding-agent project), not a Raspberry Pi and not an unrelated package. It is a different kind of agent than mini-swe-agent and bashcrab. The method note says what each binary is, in one line each, so a reader does not treat a startup chart as a SWE-bench result.

## Copy rules

- Inspired by mini-swe-agent. Written in Rust.
- mini-swe-agent is credited to the SWE-agent team. bashcrab is Ali Raza's project.
- Link to https://mini-swe-agent.com/latest/ and https://github.com/SWE-agent/mini-swe-agent. Do not imply Princeton or Stanford built bashcrab.
- No "100% port", "drop-in", "beats Claude Code", "used by Meta", or any of mini's adoption lines.
- No benchmark number on any v1 page.

## Left to the builder

- Zola version pin, exact template split, and the mobile drawer markup.
- Spacing scale and radii, kept small. Hairline borders. No drop shadows. No blur.
- Sampling the banner pixels and writing the two background colors into `site.css`.
- A syntax theme that does not add a second accent color.
- How `assets/` is copied into `site/static/` at build time without forking the SVG.
- The blink timing, within the rule above.

## Out of scope until a later request

- Publishing the crate or a Homebrew formula.
- Enabling GitHub Pages or buying a domain.
- Capturing a Ledger recording.
- Running the pi / mini / bashcrab measurements.
- A search index.
- Translating the parity trackers into user docs.

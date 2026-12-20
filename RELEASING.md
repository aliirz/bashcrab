# Releasing bashcrab

The first publish is `0.1.0`. Nothing below uploads anything until the last
step, and `cargo publish` is the one command that cannot be undone.

## Before the first publish

- [ ] The crate name `bashcrab` is still free on crates.io.
- [ ] `Cargo.toml` describes the project the way the site does: inspired by
      mini-swe-agent, written in Rust. It must not say "port".
- [ ] `version`, `description`, `license-file`, `repository`, `homepage`,
      `documentation`, `authors`, `keywords`, `categories` are filled in.
- [ ] `README.md` matches the current CLI: plain output by default, `--tui`
      for the Ledger, exit codes `0`/`1`/`130`.
- [ ] The site at <https://bashcrab.sh> describes the same behaviour.

## Verify

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets -- --skip docker_python_slim_completes_task
cargo package --list
cargo publish --dry-run
```

`cargo package --list` must not contain `site/`, `.superpowers/`, `.github/`,
`.fleet-test.json` or `Dockerfile.test`. `cargo publish --dry-run` builds the
packaged crate, so it catches a missing `include_str!` asset such as
`config/mini.yaml` or `assets/completions/`.

Check the docs build as docs.rs would:

```sh
cargo doc --no-deps
```

The manual:

```sh
cd site && zola build && python3 checks/check_site.py
```

## Publish

```sh
git tag -a v0.1.0 -m "bashcrab 0.1.0"
git push origin v0.1.0
cargo publish
```

Then create the GitHub release from the tag, and confirm
<https://crates.io/crates/bashcrab> and <https://docs.rs/bashcrab> build.

## After the first publish

- [ ] Install page: replace the source build with `cargo install bashcrab`,
      keeping source install for people tracking `main`.
- [ ] README: add the crates.io and docs.rs badges.
- [ ] Note the release in the site's Overview if it changes the quickstart.

## If a release is wrong

`cargo yank --version 0.1.0` stops new projects from resolving it. Yanking
does not delete the version, so fix forward with `0.1.1` rather than trying
to reuse a number.

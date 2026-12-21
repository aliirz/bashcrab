# Releasing bashcrab

Publishing a GitHub Release (including a prerelease) triggers
[`release.yml`](.github/workflows/release.yml). A tag push alone does nothing.

1. Update Cargo.toml, Cargo.lock and the pinned commands in README.md,
   site/content/install.md and site/content/_index.md. Commit to main.
2. Run the checks below on the clean release commit. Inspect the package list
   for LICENSE, config and completions. Keep site and development files out.
3. Publish a release using the version from Cargo.toml. Omit `--prerelease`
   for stable releases.

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets -- --skip docker_python_slim_completes_task
cargo package --locked --list
cargo publish --locked --dry-run
cargo doc --locked --no-deps
(cd site && zola build && python3 checks/check_site.py)
```

```sh
version=$(cargo metadata --locked --no-deps --format-version 1 | jq -r '.packages[0].version')
git tag -a "v$version" -m "bashcrab $version"
git push origin "v$version"
gh release create "v$version" --verify-tag --prerelease --generate-notes
```

The workflow checks the tag against main and the manifest, runs tests and
builds the packaged crate. Two jobs then publish independently.

* Cargo uses the Actions secret `CARGO_REGISTRY_TOKEN`. After the first upload,
  replace the publish-new token with a publish-update token scoped to bashcrab.
* Homebrew uses `HOMEBREW_TAP_KEY`, the private half of a write deploy key
  on aliirz/homebrew-bashcrab. It pins the tagged source archive by SHA-256.
  Check with `brew install aliirz/bashcrab/bashcrab` and `brew test bashcrab`.

Check crates.io, docs.rs and the tap before deploying Pages manually.
Retry only failed jobs. Published crate versions are immutable. If necessary
yank the affected version and release a new version without moving the tag.

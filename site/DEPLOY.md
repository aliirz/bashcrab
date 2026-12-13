# Publishing the manual

The workflow at `.github/workflows/pages.yml` runs when someone starts it by
hand. Confirm DNS and Pages settings before the first public deploy.

Publish when `main` is the product these pages describe.

## One-time setup

1. Register the domain at the registrar. Point the apex at GitHub Pages with
   four `A` records: `185.199.108.153`, `185.199.109.153`,
   `185.199.110.153`, `185.199.111.153`. Point `www` at
   `aliirz.github.io` with a `CNAME` record.
2. In the repository, open **Settings → Pages**. Set **Source** to
   **GitHub Actions**, then set the custom domain to `bashcrab.sh` and enable
   **Enforce HTTPS** once the certificate exists.
3. Check that `site/config.toml` still has `base_url = "https://bashcrab.sh"`.

## Publish

Run the **Pages** workflow from the Actions tab on the branch you want public.
The build runs `zola build` and `python3 checks/check_site.py` before it
uploads anything, so a broken route or a forbidden phrase stops the deploy.

## After the first deploy

- Add the site link to the README.
- Add a push trigger to the workflow only if every push to `main` should ship.

## After crates.io (`v0.1.0`)

1. On Install and Overview, lead with `cargo install bashcrab --locked` and
   keep the source build for people tracking `main`.
2. `check_site.py` already allows that crates.io install line so the Pages
   build does not fail when you flip the docs.
3. Point any remaining commit-hash doc links at the `v0.1.0` tag.

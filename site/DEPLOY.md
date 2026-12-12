# Publishing the manual

Nothing here is live. The workflow at `.github/workflows/pages.yml` runs only
when someone starts it by hand, and `bashcrab.sh` has no DNS records yet.

Publish when `main` is the product these pages describe, not before.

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

# Turna

Flutter language-learning application repository.

## OpenWiki site

The browsable OpenWiki site is generated directly from `openwiki/` with Zensical; no copied documentation tree is required. Install the documentation dependency and start the local preview with:

```bash
python -m pip install -r requirements-docs.txt
python -m zensical serve
```

Equivalently, use `make docs-install` once and then `make docs-serve` on systems with `make`. `python -m zensical build --strict` (or `make docs-build`) validates the site and writes the static output to `dist/openwiki/`.

Navigation is derived automatically from the `openwiki/` directory, so new OpenWiki pages do not require navigation edits. Treat OpenWiki pages as generated content: update the underlying source or documentation inputs and regenerate them through the OpenWiki workflow rather than maintaining a separate rendered copy. `.github/workflows/openwiki-site.yml` validates pull requests and deploys the `Notwish` branch to GitHub Pages.

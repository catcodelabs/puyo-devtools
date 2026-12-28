# puyo-devtools

`puyo-devtools` (`pdt`) is the CLI toolchain for authoring, validating, staging, and promoting `.oyup` manifests used by `puyo`. It checks `[oyup]`, `[source]`, and optional `[manifest]` sections locally before sending batches to the remote `api.php` endpoint.

### Scope and Capabilities

* **Auth & local layout:** Stores XDG credentials (`auth.toml` with `0600` permissions on Unix) via `pdt login`, and reads/writes `<pkg>.oyup` files from `--path` (default `.`, checking `<path>/<pkg>.oyup` and `<path>/oyup/<pkg>.oyup`).
* **Manifest scaffolding & linting:** Generates `<pkg>.oyup` templates with `pdt new` and checks filename/metadata alignment, `manifest_mode` rules (`fallback`, `override`, `repo_only`), and optional `--strict` embedded manifest requirements.
* **Index checks & staging:** Checks `pkgindex.txt` via `pdt exists`, and pushes manifests or `remove:<pkg>` items with SHA-256 digests to the user's `req/` slot via `api.php?action=push` (with `--dry-run` JSON preview and `--force-warn`).
* **Maintainer actions:** Supports `pdt promote` (merging staged batches into `pkg/` and updating `pkgindex.txt` / `merge.txt`) and `pdt clear-removed`.

### Quick Usage

```bash
# Contributor
pdt login --user <user> --token <token>
pdt --path ../puyo new puyo-devtools --source-repo https://github.com/catcodelabs/puyo-devtools.git
pdt --path ../puyo lint --strict
pdt exists puyo
pdt --path ../puyo push puyo-devtools --dry-run

# Maintainer
pdt promote --user <user> --pushed-repo puyo-repo --batch <batch_id>

# Administrator
pdt clear-removed
```

### Layout & Integration Notes

* **Remote endpoint:** Defaults to `https://voxy.lancat.de/puyo-repo` (override with `--remote`), using bearer auth plus `X-Pdt-User` against `api.php` rather than static file uploads.
* **Manifest sync:** Keep `OyupManifest` and `PuyoManifest` rules aligned with `puyo` so linted `.oyup` files resolve cleanly during builds.

## License

`puyo-devtools` is part of [CatCodeLabs](https://github.com/catcodelabs), and is therefore licensed under the GNU General Public License v3.0. See `LICENSE` for more information.

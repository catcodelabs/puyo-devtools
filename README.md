# puyo-devtools

`puyo-devtools` (`pdt`) provides the authoring and repository workflow for `.oyup` package manifests used by `puyo`, mirroring the `xbps-src` and `void-packages` ergonomics in Rust. Rather than hand-editing remote indexes or letting local templates drift from parser expectations, `pdt` validates `[oyup]`, `[source]`, and optional `[manifest]` sections against `OyupManifest` / `PuyoManifest` rules before any network or Git operation occurs.

### Scope and Capabilities

* **Manifest scaffolding & validation:** Generates `<pkg>.oyup` files and checks filename/metadata alignment, `manifest_mode` invariants (`fallback`, `override`, `repo_only`), and backend overrides (`makepkg`, `xbps`, `apt`, plus legacy aliases) with optional `--strict` checks.


* **Repository synchronization:** Pulls individual `<pkg>.oyup` manifests or `index.txt` batches from a remote repository (defaulting to `https://voxy.lancat.de/puyo-repo`), guarding local edits unless `--force` is passed.


* **Publishing workflows:** Supports `--dry-run` previews and two transport paths (`http-put` with optional `PUYO_REPO_TOKEN` bearer auth, or `git` add/commit/push).



### Quick Usage

```bash
pdt lint --strict
pdt new <pkg> --source-repo https://github.com/catcodelabs/<pkg>.git
pdt pull <pkg>
pdt push <pkg> --method git --dry-run
```

### Layout & Integration Notes

* **Workspace sharing:** Keep `OyupManifest` and `PuyoManifest` in a shared crate with `puyo` so linting and resolution stay locked to the same schema.


* **Remote hosting:** Pair `http-put` with an authenticated upload/index handler (or stick to `git` commits/PRs) if the backing server at `voxy.lancat.de/puyo-repo` is static.
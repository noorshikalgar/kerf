# Kerf — Git workflow

- `main` — released, always green. Only receives PRs from `develop`.
- `develop` — integration. Only receives PRs from `feat/*`, `fix/*`, `docs/*`.
- Work happens on short-lived branches off `develop`.
- **No direct merges or pushes to `main`/`develop`.** Every change lands via a GitHub PR (`gh pr create` → review → `gh pr merge --merge`).
- A PR merges only when `cargo build`, `cargo test`, `cargo clippy` pass locally (CI to be added).
- Commits: Conventional Commits (`feat:`, `fix:`, `docs:`, `chore:`, `test:`).

## CI / releases

- **CI** (`.github/workflows/ci.yml`): PRs into `develop` run **macOS only** (fmt, clippy, tests — a few minutes). PRs into `main` and pushes to `main` run **macOS + Linux + Windows** plus release perf tests. Docs / Markdown-only changes skip CI. Only `develop` / `main` save the build cache, so PRs start warm.
- **Release** (`.github/workflows/release.yml`): push a tag `vX.Y.Z` that matches `Cargo.toml` → per-platform tests and packages — universal `Kerf.app` zip (macOS), `tar.gz` with installer + desktop entry (Linux), `zip` with icon-embedded `kerf.exe` (Windows) — then one job publishes them with `SHA256SUMS.txt` and install notes. `workflow_dispatch` builds the artifacts without releasing.
- To cut a release: bump `version` in `Cargo.toml` and in the download links of `site/index.html`, write `.github/release-notes.md` → PR → merge to `main` → `git tag vX.Y.Z && git push origin vX.Y.Z`. The release then starts `pages.yml`, so the page goes out right after the files.
- Only the page changed: run the **Page** workflow by hand on `main`.
- Not yet: macOS notarization (Apple Developer ID), Windows code signing, ARM Linux/Windows builds.

# Releasing

Releases are built by `.github/workflows/release.yml` when a `vX.Y.Z` tag is
pushed. It makes a **draft** GitHub Release with a macOS universal `.dmg` and
Linux `.AppImage` and `.deb`; nothing is public until you publish it.

1. Bump `version` to `X.Y.Z` in all four places:
   `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`,
   `crates/dotic-core/Cargo.toml`, `ui/package.json`.
   Run `cargo check` to refresh `Cargo.lock`.
2. Commit on `main` (through a PR, so CI runs).
3. Tag and push: `git tag vX.Y.Z && git push origin vX.Y.Z`.
   The workflow fails straight away if the tag doesn't match
   `tauri.conf.json` (`scripts/check-tag-version.sh`).
4. Wait for the Release workflow (Actions tab) to finish on both platforms.
5. Open the draft release, download the `.dmg` and the AppImage, and open
   each once.
6. Press **Publish**. The website's download buttons pick it up on the next
   page load.

## Pre-releases

Tag `vX.Y.Z-rc.N` (the base `X.Y.Z` must still match the app version). It is
marked as a pre-release and never shows on the website: GitHub's "latest
release" skips drafts and pre-releases. Delete the draft and the tag when you
are done testing.

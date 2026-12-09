# CI, Release Builds and Product Page Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every PR is checked on macOS and Linux, a version tag produces a draft Release with a macOS universal `.dmg` and Linux `.AppImage`/`.deb`, a static product page on GitHub Pages links to the latest downloads, and relaunching the app always shows its window.

**Architecture:** Three GitHub Actions workflows (`ci.yml`, `release.yml` with `tauri-action`, `pages.yml`), a tiny tested shell script for the tag/version check, a hand-written static site in `site/` whose only logic (picking download links from the GitHub API) lives in one tested ES module, and a small app change (single-instance plugin + macOS `RunEvent::Reopen`) that calls the existing `tray::show_main_window`.

**Tech Stack:** GitHub Actions, `tauri-apps/tauri-action`, `tauri-plugin-single-instance` 2, Rust/Tauri 2, pnpm 12.23.0, Node 26 (`.node-version`), plain HTML/CSS/ES modules, `node --test`.

**Spec:** `docs/superpowers/specs/2026-12-08-ci-release-site-design.md`

## Global Constraints

- Platforms: macOS and Linux only. No Windows job, bundle or wording that promises Windows.
- No signing, notarization, secrets or updater. Release files are unsigned.
- Repo: `MatiasBarrionuevo/autodotic`; page URL `https://matiasbarrionuevo.github.io/autodotic/`.
- Release trigger: tags matching `v*.*.*`. Tag minus leading `v` and minus any `-suffix` must equal `src-tauri/tauri.conf.json` `version`.
- Bundles: macOS `--target universal-apple-darwin --bundles dmg` on `macos-latest`; Linux `--bundles appimage,deb` on `ubuntu-22.04`.
- Linux packages for build/test: `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf`.
- Releases are created as **drafts**; tags containing `-` are pre-releases.
- Permissions: `ci.yml` and `pages.yml` build jobs `contents: read`; only `release.yml` has `contents: write`; `pages.yml` deploy job `pages: write` + `id-token: write`.
- Third-party actions pinned to a full commit SHA with `# vX.Y.Z` comment.
- CI order everywhere: `pnpm install --frozen-lockfile` → `pnpm --dir ui build` → cargo.
- License: MIT.
- Screenshots and page copy: **no real data** — no real task titles, ticket keys, repo paths, tokens, branch prefixes or people's names.
- Commits are authored by the repo-local identity (noreply address); end messages with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Push with `git push` (origin is the `github.com-personal` alias). The `gh` CLI is logged in as a different account: use it read-only (`gh run`, `gh release view/download` with `-R MatiasBarrionuevo/autodotic`), except the draft/tag cleanup in Task 7 which is done by Matias or with his OK.

## Review Focus

1. **No published release yet, or the GitHub API fails / rate-limits (60/h per IP)** → every download button still works, pointing at `https://github.com/MatiasBarrionuevo/autodotic/releases`. Tested in Task 4 (`falls back when release is null`).
2. **A release missing one file** (e.g. Linux job failed and Matias published anyway) → the other buttons get direct links, the missing one falls back to the Releases page. Tested in Task 4 (`missing asset falls back`).
3. **Lookalike assets** (`.dmg.sig`, `.AppImage.tar.gz`, `.deb.sig` if signing is added later) → never chosen as the download. Tested in Task 4 (`ignores signature and archive files`).
4. **Wrong tag** (`v0.1.1` while config says `0.1.0`, `0.1.0` without `v`, `v0.1.0-rc.1` with matching base) → mismatches fail with a message naming both values; rc with a matching base passes. Tested in Task 3.
5. **App launched a second time** (Linux launcher, macOS Finder/Spotlight while it runs in the menu bar) → the existing window comes forward, no second process, no port/database clash. Manual checks in Task 2 (macOS) and Task 7 (Linux).

---

### Task 1: Cleanup so CI can be strict

**Files:**
- Modify: all files `cargo fmt --all` touches
- Modify: `crates/dotic-core/src/service/handoff.rs:419`, `crates/dotic-core/src/store/notifications.rs:12`, `crates/dotic-core/tests/service_projects.rs:82` (the 3 clippy warnings)
- Modify: `pnpm-workspace.yaml` (remove the `minimumReleaseAgeExclude` block and its TEMPORARY comment)
- Modify: `src-tauri/Cargo.toml`, `crates/dotic-core/Cargo.toml` (add `license = "MIT"` under `[package]`)

- [ ] **Step 1:** Run `cargo fmt --all`. Expected: `cargo fmt --all --check` exits 0.
- [ ] **Step 2:** Fix the 3 clippy warnings (`&PathBuf`→`&Path`; the 8-argument function: `#[allow(clippy::too_many_arguments)]` with a one-line reason is fine if a refactor would ripple; large enum variant: `Box` the big variant or `#[allow]` with a reason). No behaviour change.
- [ ] **Step 3:** Run `cargo clippy --workspace --all-targets -- -D warnings`. Expected: exit 0.
- [ ] **Step 4:** Remove the `minimumReleaseAgeExclude` block; add `license = "MIT"` to both manifests.
- [ ] **Step 5:** Run `pnpm install --frozen-lockfile && pnpm --dir ui install --frozen-lockfile`. Expected: success, `git diff pnpm-lock.yaml` empty. If it fails on release age, restore the block (spec allows) and note it in the commit message.
- [ ] **Step 6:** Run `pnpm --dir ui build && pnpm --dir ui test && cargo test --workspace`. Expected: all pass.
- [ ] **Step 7: Commit** — `chore: rustfmt, clippy clean, MIT license field, drop expired pnpm exclude`.

### Task 2: Relaunch shows the window (single instance + macOS reopen)

**Files:**
- Modify: `src-tauri/Cargo.toml` (add `tauri-plugin-single-instance = "2"`)
- Modify: `src-tauri/src/main.rs:66-73` (plugin registration), `src-tauri/src/main.rs:138-145` (run-event handler)

**Interfaces:**
- Consumes: `tray::show_main_window(app: &AppHandle)` (`src-tauri/src/tray.rs:99`), unchanged.

- [ ] **Step 1:** Register `tauri_plugin_single_instance::init(|app, _argv, _cwd| tray::show_main_window(app))` as the **first** `.plugin(...)` in `main()`.
- [ ] **Step 2:** In the `.run(|app, event| …)` closure, add a `tauri::RunEvent::Reopen { .. }` arm (macOS only, `#[cfg(target_os = "macos")]`) that calls `tray::show_main_window(app)`. Keep the existing `Exit` handling.
- [ ] **Step 3:** Run `cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`. Expected: pass.
- [ ] **Step 4: Manual check on macOS.** Run `pnpm tauri build --bundles app`, open the built `.app`, close its window (it hides), then open the `.app` again from Finder. Expected: the window comes forward; `pgrep -fl AuTo-DoTic` shows one process. Run the binary from a terminal a second time: it exits at once and the window shows. Quit from the tray afterwards. (If Matias's own copy is running, quit it first — two different builds share the data dir and port.)
- [ ] **Step 5: Commit** — `feat: relaunching the app shows its window (single instance, macOS reopen)`.

### Task 3: CI and release workflows

**Files:**
- Create: `scripts/check-tag-version.sh`, `scripts/check-tag-version.test.sh`
- Create: `.github/workflows/ci.yml`, `.github/workflows/release.yml`

**Interfaces:**
- Produces: `scripts/check-tag-version.sh <tag> [conf-path]` — exit 0 if the tag matches, exit 1 printing `tag <tag> does not match tauri.conf.json version <version>`. `conf-path` defaults to `src-tauri/tauri.conf.json`. Uses `node -p` to read the JSON (Node is on every runner).
- Produces: CI job names `ui` and `rust (macos-latest)` / `rust (ubuntu-22.04)` — Matias marks these required in branch protection.

- [ ] **Step 1: Write the failing test** `scripts/check-tag-version.test.sh`: writes a temp conf with `"version": "0.1.0"` and asserts:
  - `v0.1.0` → exit 0
  - `v0.1.0-rc.1` → exit 0
  - `v0.1.1` → exit 1 and output contains `does not match` and `0.1.0`
  - `0.1.0` → exit 1
  - `v0.1.0.1` → exit 1
- [ ] **Step 2:** Run `sh scripts/check-tag-version.test.sh`. Expected: FAIL (script missing).
- [ ] **Step 3:** Implement `scripts/check-tag-version.sh` (POSIX sh, `set -eu`): strip leading `v` (required), strip a `-…` suffix, compare to the conf version.
- [ ] **Step 4:** Run the test. Expected: all cases pass.
- [ ] **Step 5:** Write `ci.yml`:
  - `on: pull_request` and `push: branches: [main]`; `permissions: contents: read`; `concurrency: { group: ci-${{ github.ref }}, cancel-in-progress: true }`.
  - Job `ui` (`ubuntu-latest`): checkout → `pnpm/action-setup` (version `12.23.0`) → `actions/setup-node` (22, cache pnpm) → `pnpm install --frozen-lockfile` → `pnpm --dir ui build` → `pnpm --dir ui test` → `sh scripts/check-tag-version.test.sh`.
  - Job `rust`, matrix `os: [macos-latest, ubuntu-22.04]`, `name: rust (${{ matrix.os }})`, `fail-fast: false`: checkout → apt packages (ubuntu only) → pnpm + node → install → `pnpm --dir ui build` → `dtolnay/rust-toolchain@stable` with `rustfmt, clippy` → `Swatinem/rust-cache` → `cargo fmt --all --check` (ubuntu only) → `cargo clippy --workspace --all-targets -- -D warnings` → `cargo test --workspace`.
- [ ] **Step 6:** Write `release.yml`:
  - `on: push: tags: ['v*.*.*']`; `permissions: contents: write`.
  - Job `release`, matrix with `include:` entries — `{ platform: macos-latest, args: '--target universal-apple-darwin --bundles dmg' }`, `{ platform: ubuntu-22.04, args: '--bundles appimage,deb' }`; `fail-fast: false`.
  - Steps: checkout → `sh scripts/check-tag-version.sh "${GITHUB_REF_NAME}"` → apt packages (ubuntu) → pnpm + node → `pnpm install --frozen-lockfile` → rust toolchain (macOS adds targets `aarch64-apple-darwin,x86_64-apple-darwin`) → rust-cache → `tauri-apps/tauri-action` with `tagName: ${{ github.ref_name }}`, `releaseName: AuTo-DoTic ${{ github.ref_name }}`, `releaseDraft: true`, `prerelease: ${{ contains(github.ref_name, '-') }}`, `args: ${{ matrix.args }}`, `releaseBody:` the unsigned-build install notes (same text as the page's install section, Task 4) plus "Generated notes below.", and `GITHUB_TOKEN` env.
  - `tauriScript: pnpm tauri` (root `package.json` has the CLI; `beforeBuildCommand` already builds the UI).
- [ ] **Step 7:** Pin every third-party action to a full SHA (`gh api repos/<owner>/<repo>/commits/<tag> --jq .sha`), version in a comment. If `actionlint` is available (`go run github.com/rhysd/actionlint/cmd/actionlint@latest` or a binary), run it on both files. Expected: no errors.
- [ ] **Step 8:** Locally rerun the CI commands in order (as in Step 5) on macOS. Expected: all pass.
- [ ] **Step 9: Commit** — `ci: PR checks on macOS and Linux, tagged release builds via tauri-action`.

### Task 4: Product page and Pages workflow

**Files:**
- Create: `site/download.js`, `site/download.test.mjs`, `site/index.html`, `site/getting-started.html`, `site/style.css`, `site/img/icon.png` (copy of `src-tauri/icons/128x128@2x.png`)
- Create: `.github/workflows/pages.yml`
- Modify: `.github/workflows/ci.yml` (add a `node --test site/` step to the `ui` job)

**Interfaces:**
- Produces: `site/download.js` ES module:
  - `export const RELEASES_URL = 'https://github.com/MatiasBarrionuevo/autodotic/releases'`
  - `export function pickDownloads(release: object|null) -> { version: string|null, mac: string, appimage: string, deb: string }` — pure. `release` is the JSON of `GET /repos/MatiasBarrionuevo/autodotic/releases/latest` (fields `tag_name`, `assets[].name`, `assets[].browser_download_url`). Picks the asset whose name ends exactly with `.dmg`, `.AppImage`, `.deb`; any missing → `RELEASES_URL`; `release` null → all `RELEASES_URL`, version null.
  - `export async function wireDownloads(doc: Document, fetchImpl = fetch) -> void` — fetches the latest release (any error or non-200 → `null`), calls `pickDownloads`, sets `href` on `#dl-mac`, `#dl-appimage`, `#dl-deb`, and the text of `#dl-version` (`vX.Y.Z`, or hidden when null). Buttons ship in the HTML with `href` = `RELEASES_URL`, so the page works with JS off.
- Screenshot filenames used by `index.html` (filled in Task 5): `site/img/tasks.png`, `site/img/approvals.png`, `site/img/checks.png`, `site/img/handoff.png`, `site/img/projects.png`.

- [ ] **Step 1: Write the failing tests** `site/download.test.mjs` (`node:test` + `node:assert`):
  - `picks each platform file` — assets `AuTo-DoTic_0.1.0_universal.dmg`, `AuTo-DoTic_0.1.0_amd64.AppImage`, `AuTo-DoTic_0.1.0_amd64.deb`, tag `v0.1.0` → three direct URLs, version `v0.1.0`.
  - `falls back when release is null` → all three equal `RELEASES_URL`, version null.
  - `missing asset falls back` — no `.deb` → `deb === RELEASES_URL`, others direct.
  - `ignores signature and archive files` — assets `x.dmg.sig`, `x.AppImage.tar.gz`, `x.deb.sig` only → all `RELEASES_URL`.
  - `wireDownloads falls back on fetch error` — fake `fetchImpl` that rejects, and one returning `{ ok: false, status: 404 }`; a minimal fake `doc` with `getElementById` → hrefs equal `RELEASES_URL`.
- [ ] **Step 2:** Run `node --test site/`. Expected: FAIL (module missing).
- [ ] **Step 3:** Implement `site/download.js`.
- [ ] **Step 4:** Run `node --test site/`. Expected: PASS. Add `node --test site/` as a step in `ci.yml`'s `ui` job, after `pnpm --dir ui test`.
- [ ] **Step 5:** Write `site/index.html` + `site/style.css`, sections in this order:
  1. Header: icon, "AuTo-DoTic", tagline "A menu-bar to-do list you share with your AI agents", sub-line "Your side tasks and your agents' leftovers in one place. Agents propose; you approve. Everything stays on your machine.", primary buttons (`#dl-mac` "Download for macOS", `#dl-appimage` "Linux AppImage", `#dl-deb` "Linux .deb"), `#dl-version`, link "Getting started".
  2. Features, one screenshot each: Tasks (list and detail) · Agents over MCP (local server, bearer token, `claude mcp add`) · Approvals (proposed edits and checks wait for you) · Scheduled checks · Hand-off (an agent works the task in its own git worktree) · Local only (SQLite on your machine, server on 127.0.0.1).
  3. Install notes: macOS — "This build isn't signed yet. The first time, right-click the app → Open → Open. Or run `xattr -dr com.apple.quarantine /Applications/AuTo-DoTic.app`." Linux AppImage — `chmod +x AuTo-DoTic_*.AppImage` then run it. Linux .deb — `sudo apt install ./AuTo-DoTic_*_amd64.deb`. Linux tray — "On plain GNOME (e.g. Fedora) install the AppIndicator extension to see the tray icon; without it, open AuTo-DoTic again from your launcher to show the window." Requirements: macOS on Apple Silicon or Intel; Linux x86_64 with WebKitGTK 4.1.
  4. Feedback: "Tried it? Tell me what worked and what didn't" → `https://github.com/MatiasBarrionuevo/autodotic/issues/new?template=feedback.yml`. Footer: MIT license, link to the repo.
  - Load `download.js` with `<script type="module">` calling `wireDownloads(document)`. Visual style: reuse the app's palette from `ui/src/styles.css`; responsive down to 360 px; images have `alt` text and `width`/`height`.
- [ ] **Step 6:** Write `site/getting-started.html`, numbered steps, each ending with "You should see: …":
  1. Install (link to install notes) → 2. Open: the window starts hidden; the tray icon (menu bar on macOS) opens it; closing the window hides it; quit from the tray → 3. Settings → create a token (e.g. `claude-code`), copied once → 4. `claude mcp add --transport http auto-dotic http://127.0.0.1:47821/mcp --header "Authorization: Bearer <token>"` → 5. Settings → Branch prefix (e.g. your name) → 6. Projects → add a project with a repo (path + base branch) → 7. Projects → General → enable a launcher, after reading its `--allowedTools` → 8. Make a task agent-ok with "launch agent" and watch the Agent work panel.
  - Note: "Continue in Terminal is macOS-only for now; Read (the transcript) works everywhere."
  - Copy the facts from `README.md` (Connect an agent; Hand-off and launchers; Branches) — do not invent behaviour.
- [ ] **Step 7:** Write `pages.yml`: `on: push: branches: [main], paths: ['site/**', '.github/workflows/pages.yml']` and `workflow_dispatch`; `concurrency: { group: pages, cancel-in-progress: false }`; job `build` (`contents: read`): checkout → `actions/configure-pages` → `actions/upload-pages-artifact` with `path: site`; job `deploy` (`needs: build`, `pages: write`, `id-token: write`, `environment: { name: github-pages, url: ${{ steps.deployment.outputs.page_url }} }`): `actions/deploy-pages`. Pin SHAs.
- [ ] **Step 8:** Preview: `python3 -m http.server -d site 8000`, open `http://localhost:8000` and `/getting-started.html` in a browser at desktop and 360 px width. Expected: layout intact, all three buttons have an `href` (the release fetch falls back since no release exists yet), no console errors except the expected 404 fetch. Missing screenshots show their alt text (filled in Task 5).
- [ ] **Step 9: Commit** — `feat(site): product page, getting-started guide, Pages workflow`.

### Task 5: Screenshots from a demo database (needs Matias at the screen)

**Files:**
- Create: `site/img/tasks.png`, `approvals.png`, `checks.png`, `handoff.png`, `projects.png`

- [ ] **Step 1:** Quit Matias's running AuTo-DoTic (same port). Start a demo copy with a separate data dir: `pnpm tauri dev --config '{"identifier":"com.matias.autodotic.demo"}'`. Confirm the task list is empty — if it isn't, stop: it's reading real data.
- [ ] **Step 2:** Fill it with this made-up content only (UI, or MCP with a demo token):
  - Project "Acme Web" with repo path `~/code/acme-web`, base `main`; branch prefix `alex`.
  - Tasks: "Rotate the staging API key" (human-only, due tomorrow); "Bump React to 19.2" (agent-ok, ticket `WEB-42`, check `gh pr checks 118` every 15 min); "Write release notes for 2.4" (agent-ok, review before done); "Check the nightly backup finished" (check `test -f /var/backups/nightly.ok`); "Fix flaky login test" (agent-ok, launcher `code`, a hand-off armed at a time).
  - One proposed edit from agent `claude-code` on the human-only task, and one pending check.
- [ ] **Step 3:** Capture each screen at 2× in light mode (macOS: `screencapture -x -o -l <window id>`, or Cmd-Shift-4 then Space). Save as `site/img/<name>.png`, max 1600 px wide (`sips -Z 1600`).
- [ ] **Step 4:** Look at every image: no real names, paths, tokens or tasks. Preview the page again (Task 4 Step 8). Expected: all five images load.
- [ ] **Step 5:** Delete the demo data dir (`~/Library/Application Support/com.matias.autodotic.demo`). Restart Matias's own app.
- [ ] **Step 6: Commit** — `feat(site): screenshots from demo data`.

### Task 6: README, feedback template, release checklist

**Files:**
- Modify: `README.md` (new top section, existing content kept)
- Create: `.github/ISSUE_TEMPLATE/feedback.yml`, `.github/ISSUE_TEMPLATE/config.yml`
- Create: `docs/releasing.md`

- [ ] **Step 1:** README top, after the title: one line description, "**Download:** [latest release](…/releases/latest) · **Website:** https://matiasbarrionuevo.github.io/autodotic/ · macOS and Linux · MIT". Change "Requirements" heading to "Build from source".
- [ ] **Step 2:** `feedback.yml` issue form: title prefix `[Feedback] `, label `feedback`; fields: OS (dropdown macOS / Linux – Ubuntu / Linux – other), app version (input), "What did you try?" (required), "What did you expect, and what happened?" (required), "Would you keep using it? Why or why not?". `config.yml`: `blank_issues_enabled: true`.
- [ ] **Step 3:** `docs/releasing.md`: 1. bump `version` in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, `crates/dotic-core/Cargo.toml`, `ui/package.json` (and `cargo check` to refresh `Cargo.lock`) → 2. commit on `main` → 3. `git tag vX.Y.Z && git push origin vX.Y.Z` → 4. wait for the Release workflow → 5. open the draft, download and open the `.dmg` and AppImage → 6. Publish. Pre-releases: tag `vX.Y.Z-rc.N`; they never show on the page (the API's "latest" skips drafts and pre-releases).
- [ ] **Step 4:** Check both YAML files parse: `ruby -ryaml -e 'ARGV.each { |f| YAML.load_file(f) }' .github/ISSUE_TEMPLATE/*.yml`. Expected: no output, exit 0.
- [ ] **Step 5: Commit** — `docs: download links, feedback form, release checklist`.

### Task 7: Release dry run and Linux test

- [ ] **Step 1:** `git push` (feat/v1). Then `git tag v0.1.0-rc.1 && git push origin v0.1.0-rc.1`.
- [ ] **Step 2:** `gh run watch -R MatiasBarrionuevo/autodotic` on the Release run. Expected: both matrix jobs green; `gh release view v0.1.0-rc.1 -R MatiasBarrionuevo/autodotic` shows a draft pre-release with `.dmg`, `.AppImage`, `.deb`.
- [ ] **Step 3:** macOS: download the `.dmg` (`gh release download v0.1.0-rc.1 -p '*.dmg'`), install, open via right-click → Open (Matias's own copy quit first). Expected: opens; `lipo -archs` on the binary shows `x86_64 arm64`.
- [ ] **Step 4:** Linux (Matias or a coworker; a VM is fine): on Ubuntu install the `.deb` and separately run the AppImage; launch, close window, relaunch from the app launcher → window returns; create a token; `claude mcp add …`; add a check and run it; hand off a task with a launcher. On a plain-GNOME desktop if available: confirm relaunch shows the window without a tray icon. Record results for the PR description.
- [ ] **Step 5:** Fix anything found (new commits, back through the relevant task's checks).
- [ ] **Step 6:** With Matias's OK: delete the draft and the tag — `gh release delete v0.1.0-rc.1 -R MatiasBarrionuevo/autodotic --yes` (needs the personal account in `gh`, or do it in the browser) and `git push origin :refs/tags/v0.1.0-rc.1 && git tag -d v0.1.0-rc.1`.
- [ ] **Step 7:** Hand back to Matias: open the PR `feat/v1` → `main` (first CI run), then the manual steps from the spec §8 (Pages source, branch protection, tag `v0.1.0` on `main` after merge, publish).

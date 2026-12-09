# CI, release builds and product page — design

Date: 2026-12-08 · Status: draft for Matias's approval

## 1. Intent

AuTo-DoTic is now public on GitHub (`MatiasBarrionuevo/autodotic`). Matias
wants to show it to coworkers, and later other people, and **get feedback on
whether it is useful in daily work**. Today the only way to try it is to build
it from source (Rust, Node, pnpm), and nothing checks a change automatically.

Before the `feat/v1` → `main` pull request is merged, the repo should:

1. check every pull request automatically,
2. build installable apps for macOS and Linux when a version is tagged, and
3. have a product page that shows what the app does and where to download it,
   plus a short getting-started guide.

Success: a coworker on macOS or Linux goes from the product page to a running,
connected app in about five minutes without building anything, so the
feedback is about the product, not about setup friction.

## 2. Decisions Matias made

- **Audience:** coworkers first (mostly **macOS and Linux**), then other people
  giving feedback. Not yet a polished release for strangers.
- **Windows is out for now.** (Checks, launchers and hand-offs run through
  `$SHELL -lc`, process-group killing and the 0600 token file are Unix-only;
  a Windows build would start but its core features would not work.)
- **No Apple signing or notarization for now.** Matias will pay for an Apple
  Developer account only once the app proves useful. Testers open the app with
  right-click → Open (or `xattr`), and the page explains how.
- **Linux gets the same bar as macOS** (option B): testers on Linux must be
  able to reach the app even where no tray icon shows (plain GNOME, e.g.
  Fedora), so a small app change is in scope (6.4) along with a manual test on
  a real Linux desktop.
- **Builds use Tauri's official action (`tauri-action`), approach 1A.**
- **The product page is a hand-written static site in `site/`, approach 2A.**

## 3. Goals, non-goals, anti-goals

**Goals**
- Every PR (and every push to `main`) runs formatting, lint, Rust tests and UI
  type check + tests, and a failing check blocks the merge.
- Pushing a tag `vX.Y.Z` produces a draft GitHub Release with a macOS universal
  `.dmg` and Linux `.AppImage` and `.deb`.
- A product page on GitHub Pages: what it is, screenshots of the main features,
  download buttons for the latest release, install notes for unsigned builds,
  and a getting-started page.

**Non-goals (for now)**
- Windows builds or Windows support.
- Code signing / notarization (macOS or Linux).
- Auto-update (`tauri-plugin-updater`).
- Linux arm64, `.rpm`, Flatpak, Snap, Homebrew cask.
- A docs framework, search, or moving the README's rules section to the site.
- An in-app first-run wizard (the guide is a page, not app code).
- "Continue in Terminal" on Linux. It stays macOS-only: which terminal to open
  differs per distro and desktop. The getting-started page says so; Read
  (the transcript) works everywhere.

**Anti-goals (would be a failure even if it works)**
- **Screenshots or page content that leak personal or work data**: real task
  titles, ticket keys, repo paths, tokens, branch prefixes or coworkers' names.
  Screenshots must come from a demo database with made-up tasks.
- A download button that points at nothing or at an outdated build.
- CI that is flaky or so slow (well over ~15 minutes per PR) that it gets
  ignored or switched off.
- Workflows with more access than they need (e.g. write access to the repo on
  PR checks) — this is a public repo and PRs can come from forks.

## 4. Constraints

- Stack: Rust workspace (`crates/dotic-core`, `src-tauri`), Tauri 2, React UI
  in `ui/` built with Vite, pnpm workspace. `ui/dist` must exist before any
  cargo build (`generate_context!` needs it); the CI order is
  `pnpm install` → `pnpm --dir ui build` → cargo.
- Several Rust test files are `#![cfg(unix)]` and one is Linux-only
  (`shutdown_kills.rs`); tests use `git`, `pgrep` and `sh`. The core already
  falls back to `/bin/sh` when zsh is missing.
- Current state: `cargo fmt --check` reports 40 diffs and `cargo clippy` 3
  warnings. They are fixed in a cleanup commit before CI turns them into
  errors.
- Versions live in four places, all `0.1.0` today: `src-tauri/tauri.conf.json`,
  `src-tauri/Cargo.toml`, `crates/dotic-core/Cargo.toml`, `ui/package.json`.
  The tag must match `tauri.conf.json`'s version (that is what the bundles are
  named after).
- Linux build needs system packages: `libwebkit2gtk-4.1-dev`,
  `libayatana-appindicator3-dev` (tray), `librsvg2-dev`, `patchelf`.
- `pnpm-workspace.yaml` has a temporary `minimumReleaseAgeExclude` block whose
  removal date has passed; CI must install with `--frozen-lockfile`.
  *(Builder's call)* The cleanup commit deletes the block. Removing it does not
  change the lockfile (the excluded packages are now well past the age limit);
  verify with `pnpm install --frozen-lockfile`, and keep the block if that
  fails.
- **License:** MIT. `LICENSE` (Copyright 2026 Matias Barrionuevo) is on
  `main`, from the GitHub-created initial commit, and reaches `feat/v1` when the
  PR merges. *(Builder's call)* Add `license = "MIT"` to the Cargo manifests so
  the `.deb` carries it; the README and page say "MIT".
- GitHub Pages must be switched to "Source: GitHub Actions" in the repo
  settings, and branch protection on `main` is set in the repo settings. Both
  are manual steps for Matias.
- The GitHub CLI on this machine is logged in as the work account
  (`TIGMatias`); pushes for this repo go through the `github.com-personal` SSH
  alias. Anything that acts on GitHub as Matias uses the personal account.

## 5. Approaches considered

**Builds**
- **1A — `tauri-action` (chosen).** Tag push → builds on macOS and Linux
  runners → draft Release with the files. Little workflow code, maintained by
  Tauri, and signing/updater can be added later with a few inputs.
- 1B — hand-written `pnpm tauri build` per runner + `gh release upload`. Full
  control, but more code that re-does what 1A already does.

**Product page**
- **2A — hand-written static page in `site/` (chosen).** Plain HTML/CSS, no
  new framework, deployed by a Pages workflow. Enough for a landing page and a
  getting-started page.
- 2B — Astro Starlight / VitePress docs site. Search and navigation, but a new
  tool and build step, generic look; more than a feedback round needs.
- 2C — README + Releases only. Almost no work, but no place to show the
  product, which Matias asked for.

## 6. Design

### 6.1 CI workflow (`.github/workflows/ci.yml`)

Runs on `pull_request` and on `push` to `main`. `permissions: contents: read`.
Cancels an older run on the same branch when a new commit arrives.

- **`ui` job (ubuntu):** pnpm install (frozen) → `tsc -b` + `vite build` (the
  existing `pnpm --dir ui build`) → `vitest run`. OS-independent, so one OS.
- **`rust` job, matrix `macos-latest` + `ubuntu-22.04`:** install Linux
  packages (ubuntu only) → pnpm install → `pnpm --dir ui build` →
  `cargo fmt --all --check` (one OS is enough) →
  `cargo clippy --workspace --all-targets -- -D warnings` →
  `cargo test --workspace`. Rust build cache (e.g. `Swatinem/rust-cache`).
- Job names are stable so they can be listed as required checks in branch
  protection.

### 6.2 Release workflow (`.github/workflows/release.yml`)

Runs on push of a tag matching `v*.*.*`. `permissions: contents: write` (only
this workflow).

- First step checks that the tag equals `v` + `tauri.conf.json`'s `version`
  and fails with a clear message if not.
- Matrix:
  - `macos-latest`, Rust targets `aarch64-apple-darwin` +
    `x86_64-apple-darwin`, `--target universal-apple-darwin`, bundle `dmg`.
  - `ubuntu-22.04` (older glibc so the AppImage runs on more distros),
    bundles `appimage` and `deb`.
- `tauri-action` creates one **draft** Release named after the tag, with
  generated notes, and attaches all files. Matias reviews and publishes it.
- No signing secrets. The release notes include the same "opening an unsigned
  build" text as the page.

### 6.3 Product page (`site/` + `.github/workflows/pages.yml`)

Static HTML + CSS (a little JS only for the download buttons). Deployed with
the official Pages actions on push to `main` that touches `site/**`, and by
hand (`workflow_dispatch`). Served at
`https://matiasbarrionuevo.github.io/autodotic/`.

**`index.html` — landing page**
- What it is in one line ("A menu-bar to-do list you share with your AI
  agents"), and who it is for.
- Feature sections with a screenshot each: task list and detail; agents over
  MCP; approvals (proposed edits and checks); scheduled checks; hand-off to an
  agent in its own worktree; local-only data.
- Download: buttons for macOS (`.dmg`), Linux (`.AppImage`, `.deb`). On load,
  JS reads `api.github.com/repos/MatiasBarrionuevo/autodotic/releases/latest`
  and points each button at the matching file; if that fails or there is no
  release yet, buttons point to the Releases page. Shows the version number.
- Install notes: macOS right-click → Open (and the `xattr -dr
  com.apple.quarantine` alternative); AppImage `chmod +x`; `.deb` with `apt`.
- "Give feedback" link to GitHub Issues.

**`getting-started.html`**
The five-minute path, in order: install → open (tray icon; closing the window
hides it) → create a token in Settings → `claude mcp add …` → set the branch
prefix → add a project with a repo → enable a launcher (and read its tool
grants) → first hand-off. Each step says what you should see.

**README** gets a short top section: one line, link to the page, link to
Releases. The existing content stays.

### 6.4 App change: one instance, window on relaunch

- Add `tauri-plugin-single-instance` (official Tauri plugin), registered
  first. When the app is launched while it is already running, the new
  process exits and the running one calls the existing
  `tray::show_main_window`.
- Result: on any desktop, opening AuTo-DoTic from the app menu or launcher
  always brings the window back, tray or no tray. It also stops a second copy
  from starting and competing for the MCP port and the database.
- No other behaviour changes: the window still starts hidden and closing it
  still hides it.
- **Manual test on a real Linux desktop** (Ubuntu with its default tray
  support, and one plain-GNOME desktop if a coworker has one; a VM is fine):
  install the `.deb` and run the AppImage, launch, relaunch to bring the
  window back, create a token, connect `claude mcp add`, run a check, hand off
  a task. Findings go in the PR.
- Install notes and getting-started mention: on plain GNOME the tray icon
  needs the AppIndicator extension; without it, reopen the app from the
  launcher to show the window.

### 6.5 Repo hygiene that comes with it

- Cleanup commit: `cargo fmt --all` and fix the 3 clippy warnings, no
  behaviour change.
- Release checklist in `docs/` or the README: bump the four versions → commit →
  tag `vX.Y.Z` → push tag → review draft → publish.
- `.github/ISSUE_TEMPLATE` with a "feedback" template (what you tried, what
  you expected, OS) to make feedback easy to give.

### 6.6 Where the work lands, and the first release

On `feat/v1`, before the PR to `main` is opened, so the PR itself is the first
run of CI. The page goes live after the merge (Pages deploys from `main`).

*(Builder's call)* First release, in order:
1. Before the merge, test the release workflow with a pre-release tag
   `v0.1.0-rc.1` on `feat/v1`. The tag check compares the part before any `-`
   with `tauri.conf.json`'s version, and `tauri-action` marks tags with a `-`
   as pre-releases. Download and open the `.dmg` and the AppImage once, then
   delete the draft and the tag.
2. After the merge, tag `v0.1.0` on `main` and publish that release.
3. Until it is published, the page's download buttons fall back to the
   Releases page (6.3).

## 7. Left to the builder

- Exact action versions; pin third-party actions to a full commit SHA with
  the version in a comment.
- Caching details, job names, concurrency group names.
- Page visual design within the anti-goals; reuse the app's icon and palette.
- How the demo database for screenshots is made (a script, or a throwaway app
  data dir filled by hand) and how screenshots are captured.
- Whether `cargo fmt` runs on one or both OSes.

## 8. Manual steps for Matias

1. Repo Settings → Pages → Source: GitHub Actions.
2. After the first CI run on the PR: Settings → Branches → protect `main`
   (require PR, require the CI checks, no force-push).
3. Review and publish the first draft Release (`v0.1.0`).

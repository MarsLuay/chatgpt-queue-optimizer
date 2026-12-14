# Installers

The Rust CLI in `Installers/native` is the only installer and publisher implementation. Python and PowerShell installer scripts have been removed. The `run-helper.sh` and `run-helper.bat` wrappers build only the `cpo-release` Cargo binary through `libraries/rust-build` when available, with direct Cargo fallback for standalone clones. The CLI's WASM compilation, browser packaging, and asset caches remain project-owned.

## One-click installation

Windows: run `Installers\Install ChatGPT Queue Optimizer.bat`.

macOS: install Rust using <https://rustup.rs/>, then run:

```bash
open "Installers/Install ChatGPT Queue Optimizer.app"
```

The native installer detects Chrome and Firefox, attempts missing browser dependencies through existing winget or Homebrew, builds or restores cached WASM and store packages, and installs locally. The Windows bootstrap can install rustup through winget; a compatible native build toolchain is required. The macOS bootstrap requires an existing Cargo installation. No Python is required.

```bash
Installers/native/run-helper.sh install-auto --repo-dir .
```

On Windows, use `Installers/native/run-helper.bat install-auto --repo-dir .`.

Options: `--browser Chrome|Firefox|Chromium|All`, `--chrome-path PATH`, `--firefox-path PATH`, `--chromium-path PATH`, `--skip-chrome`, `--skip-firefox`, `--no-dependencies`, `--update-repo` (fast-forward origin/main), `--no-restart` (prepare local artifacts without requiring or launching a browser), `--no-temporary-loader` (legacy compatibility flag; normal-profile Firefox debugging is now the default on non-Windows).

On Windows, native COM UI Automation installs the unpacked Chromium/Chrome extension or temporary Firefox add-on in the selected browser. It validates package identity, verifies the foreground browser and browser-owned picker, and fails closed on ambiguous controls. It does not terminate existing browser sessions or modify signature settings.

On macOS and Linux, Chrome/Chromium opens its extensions page and the native installer provides the exact stable unpacked directory and expected ID. The user must complete Load unpacked/Reload manually; this is reported as requiring attention, not verified success. On macOS Firefox first attempts the validated local XPI through an explicitly configured existing Unix-domain debugger socket (CPO_FIREFOX_DEBUG_SOCKET, current-user private directory), without opening any tab. Otherwise it automatically requests a temporary Unix socket in the running browser's uniquely identified existing profile. If no listener appears, it requests one graceful quit, enables `devtools.chrome.enabled` and `devtools.debugger.remote-enabled` in the verified inactive profile's prefs.js using a checked atomic replacement, and reopens the same profile without activation; set `CPO_FIREFOX_NO_RESTART=1` to disable both the restart and automatic preference update. These two developer preferences remain enabled for future runs. All other preferences, including the existing connection authorization setting, are preserved; user.js and enterprise policy are not changed and may override the new values. It never force quits, creates a profile, or retries a rejected connection by restarting. The private socket pathname is removed on completion; Firefox closes the underlying listener when it quits. Session restore is governed by Firefox and private windows or unsaved work may not survive a restart. If this fails, it attempts guarded Accessibility automation only when the existing Firefox debugger is selected; if Firefox is in the background it requests a nonactivating tab via LaunchServices, and if the user is browsing in Firefox it defers rather than switching tabs. The file picker is only operated when the target is verified; failure requires manual completion. Accessibility/Automation permission and live Firefox/macOS UI validation are required. The installer never creates a profile, exposes a TCP listener, changes signature verification or connection authorization preferences, force quits Firefox, or claims unverified success. Linux uses the manual debugger unless a local debugger socket is explicitly supplied. Windows retains native UI Automation. Isolated web-ext sessions are reserved for explicit publisher/test workflows. Persistent release Firefox installation requires a signed extension; the former unsigned profile/policy override and CRX external registration are deliberately not reproduced.

Diagnostics: `build/installer.log`, `build/installer-help-links.txt`, and per-session `build/logs/firefox-web-ext-*.log`.

## Windows local browser UI

```powershell
& '.\install locally.bat'
& '.\install locally.bat' -Browser Firefox
& '.\install locally.bat' -Browser Chromium
& '.\install locally.bat' -Browser Chrome
& '.\install locally.bat' -Browser All
```

Use explicit browser paths with `-FirefoxPath`, `-ChromiumPath`, or `-ChromePath` if multiple installations exist. Chromium uses a stable development key and local extension directory. Firefox uses content-hashed temporary XPIs. The native UI backend requires a visible Windows desktop and English accessible controls. Logs are written under `build/logs/install-local-*.log`. There is no legacy PowerShell fallback.

## External installer artifacts (macOS)

The ObsidianNotes strict external-storage launcher supplies `CPO_ARTIFACT_ROOT` in its verified private external volume. The native helper validates the checkout-specific directory, generates WASM and JS there, and stores packaged extension trees, ZIP/XPI files, build-profile snapshots and logs in its `build/` child. Browser deployment uses those paths directly. Existing source-local artifacts are not deleted. Keep the volume mounted while using an unpacked extension. Standalone builds retain the repository-local layout. Automatic and managed AMO publishing also work with external output selected. The publisher creates an isolated, private external validation directory containing only tracked source plus copies of the active generated packages and the resolved native lockfile, when available. It initializes a scratch Git index so the existing tracked-file secret check still runs, then executes npm dependency installation, the unchanged combined JavaScript test/lint/typecheck workflow, native Cargo tests, and the Rust WASM-module source tests. Temporary npm/Cargo outputs remain external; scratch is removed after validation on normal exit. Interrupted validation may leave a private scratch directory for manual inspection. AMO credentials are removed from validation subprocess environments. Original source and generated artifacts are checked for changes before the existing version bump and submission. The rebuilt Firefox payload must match the validated fingerprint apart from the release version and source receipt. The normal clean-main, credential, version, submission receipt, commit and push safeguards remain in place. Missing credentials, failed validation or an unavailable external mount still prevent automatic publishing; unsigned local installation remains a separate attempt.

## Build and publish

```bash
Installers/native/run-helper.sh build --repo-dir .
Installers/native/run-helper.sh package --repo-dir .
Installers/native/run-helper.sh publish --local-only
```

On Windows, use `Installers/native/run-helper.bat` with the same arguments.

The Rust package command builds Chrome Web Store and Firefox AMO archives. Publishing uses pinned web-ext 10.7.0 through npm for Mozilla's supported signing and submission workflow. Normal Firefox installation also attempts the unsigned local source through the normal-profile Firefox debugger (or Windows native UIA), even when the signed AMO release is configured. The unsigned development copy is temporary and is removed when Firefox restarts; no signature enforcement is disabled. The `auto-publish` command compares a deterministic fingerprint embedded in the Firefox package with the latest signed AMO XPI. If the source differs, it runs the managed preflight, chooses a version higher than both the repository and AMO versions, submits the `listed` release, and commits the source fingerprint receipt so a pending submission is not repeatedly uploaded. Mozilla approval may remain pending after submission. The GitHub Actions workflow runs on changes to `main`; configure repository secrets `WEB_EXT_API_KEY` and `WEB_EXT_API_SECRET` using credentials from <https://addons.mozilla.org/developers/addon/api/key/>. A manual workflow dispatch supports `force` for an intentional resubmission. Local dependency installs use the same automatic check only for the canonical `standard` build profile when both credentials are present; `--dev` and `--build` never publish non-standard artifacts. Without credentials, signed publishing is skipped and the unsigned install is still attempted.

Windows `upload.bat` invokes managed-publish: fast-forward main, validate the clean checkout, run preflight, bump the patch version, submit to the existing AMO listing, then commit and push the version after acceptance. AMO credentials are read from environment variables or hidden prompts and redacted from logs. No live submission happens without an explicit publishing command.

On macOS, build the native publisher once, then open its app:

```bash
Installers/native/run-helper.sh install-upload-launcher
open upload.app
```

The macOS publisher runs publish for the current version without automatic Git synchronization or version bump. Both publishing paths launch an isolated Firefox test. See `build/logs/upload.log` and `build/logs/upload-firefox-test.log`.

## Verification

```bash
cargo test --manifest-path Installers/native/Cargo.toml
Installers/native/run-helper.sh check-secrets --repo-root .
```

On Windows, use `Installers/native/run-helper.bat check-secrets --repo-root .`.

Windows UI must additionally be verified in a live desktop session; package builds alone cannot establish browser installation parity.

Package cache: verified independent standard, build and dev snapshots under `build/optimizer-profile-cache`. A profile switch restores unchanged artifacts without compiling WASM or recreating ZIP archives. Cache input includes actual Rust/extension sources, compiler identity, installer executable and profile; missing or changed outputs invalidate the active receipt. The stable browser-facing artifact path remains shared.

`run-helper` defaults to the shared RustBuild release profile; set `RUST_BUILD_PROFILE=dev` or `fast-build` to select another supported build profile. `RUST_BUILD_PROFILE=uninstall` removes only the native CLI Cargo target cache, never browser-extension state. Standalone clones support `dev`, `build`, and cache cleanup; `fast-build` requires the shared RustBuild checkout.

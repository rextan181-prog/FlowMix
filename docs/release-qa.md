# Release QA: internal candidates and stable releases

## Internal development only

A candidate such as `2.4.0-beta.3` is not a public release. The source checks accept only exact `alpha.N`, `beta.N`, `rc.N` candidate names, and the candidate validation path refuses all staging, signature and release-asset arguments. The GitHub Release workflow is still triggered only by stable `vMAJOR.MINOR.PATCH` tags, and its first step rejects every prerelease suffix **before** dependencies, signing secrets, or artifact handling are reached. It also reruns the source gate in stable-only mode after dependency installation. No candidate can generate `latest.json` via the candidate gate. Do not manually attach a beta to the stable Latest release or replace existing updater assets. An owner-approved voluntary prerelease has a separate manual packaging/acceptance process in [manual-candidate-release.md](manual-candidate-release.md); the stable workflow never publishes it.

For a local source check after dependencies are available (does not build or install anything):

```powershell
pwsh -NoProfile -File ./tools/run_source_gates.ps1
```

This enforces the version equality, updater trust settings, Python tests and all current Node regression files. CI subsequently checks frontend build, strict Clippy and Rust tests. An approved stable-tag workflow performs those source regressions, Clippy and Rust tests before the installer build and the existing signed-artifact checks. Keep version fields aligned across `package.json`, both root `package-lock.json` version entries, `src-tauri/tauri.conf.json`, `Cargo.toml` and `Cargo.lock`.

## Required acceptance before an authorized stable tag

- Retain the current stable release and a version-matched clean source commit. Review all candidate diffs; no local receipts, Python caches, signing keys or copied executables in the commit. Record the exact commit, toolchain and source gate results.
- In a disposable Windows 10/11 VM or separately approved test computer, verify fresh install and upgrade from the previous stable version, normal non-administrator account, launch/tray/hotkeys, file associations and proper removal. This is separate from the current user's working audio configuration.
- Verify audio and settings behavior across actual devices, disconnected/reconnected headphones, default-device changes, sleep/resume, APO on/off, and profile migration. A copied raw EXE shares the application's data identity and is not an isolated portable build; use a separate test account or VM.
- Confirm WebView2 prerequisites. The current standard NSIS config uses the Tauri default download bootstrapper when the runtime is missing; a machine with the runtime already installed can behave differently offline. Do not claim fully offline installation until an intentional installer mode and clean offline test establish it.
- Exercise update success and recoverable failure/cancel cases in a disposable VM using an authorized test build and non-production test infrastructure. Verify profile backup/restore and a documented previous-version reinstall. Existing local restart on installer launch error is not proof of rollback after an installer starts and then fails. Never alter production updater metadata or publish test packages under the Latest endpoint.
- Prepare version-specific release notes, check final signed installer identity and SHA-256, Tauri signature over the exact final bytes, signed version, manifest URL, and build provenance. Windows Authenticode and the Tauri updater signature are separate; report the actual status accurately. Do not use any signing keys or initiate the release build until the owner explicitly approves the exact stable version and commit.
- Only after owner approval, an authorized maintainer may create the reviewed stable tag using the existing release process. The workflow retains verified stable-tag checks, generates and revalidates exactly the expected four assets, verifies the signed version against the pinned public key, and only then creates the stable release. Verify public asset list and updater metadata after authorized publication. Do not bypass these gates or promote candidate files by hand.

This patch does not change release endpoints, signing credentials, or trigger/publication policy; it adds mandatory regression gates before building a stable release. Browser/synthetic tests and hermetic Rust tests are not a substitute for real device or installer acceptance.

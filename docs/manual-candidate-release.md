# Owner-approved manual prerelease (example: v2.5.0-beta.1)

This is a release **procedure**, not approval to run it. Do not tag, push, dispatch CI, build an installer or publish until the owner approves the exact reviewed candidate version and source commit. The current public stable 2.3.0 and its updater metadata must remain unchanged.

## 1. Prepare and review without publication

- Keep the beta source and stable 2.3.0 separate. Align every source/lockfile version to the exact candidate before approval. Run the existing candidate source gate and the hermetic tests; record device QA separately. The stable validator must reject the beta as a stable release.
- GitHub requires the manual workflow to exist on the default branch. Register that reviewed workflow file only through a separately approved maintainer change; do not merge beta application files, change stable tags/assets, or push any commit just to enable it without approval. See [GitHub manual workflows](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow). After approval, an authorized maintainer may dispatch the separate **Candidate package (manual, no release)** workflow from the reviewed branch, entering its exact candidate tag (for example `v2.5.0-beta.1`) and full lowercase source commit SHA. The workflow confirms the actual checkout equals the approved SHA, validates the candidate and the no-updater overlay, runs the source/Python/Node/Rust/Clippy gates with explicit `recovery-v2-native`, `local-control-v1` and `midi-surface-v2` features, builds the x64 CLI from its locked crate, stages the sidecar, then builds an unsigned NSIS candidate using locked Cargo dependencies and `tauri/custom-protocol`. It has read-only repository contents permission, receives no updater signing secrets, and can upload only Actions artifacts and attest build provenance for the exact three candidate files. It never writes a tag or GitHub Release.
- The packaging step verifies the built application and NSIS installer FileVersion/ProductVersion against the exact beta, verifies x64 app/CLI PE, verifies embedded frontend and exact feature flags, checks generated NSIS main/CLI source and CLI uninstall declarations with SHA-256, stages only the expected NSIS installer, `CANDIDATE.json`, and `CANDIDATE-SHA256SUMS.txt`, and rejects unexpected files. `CANDIDATE.json` v3 is intentionally **not** a Tauri update manifest; it records the manual-only channel, exact source commit, feature profile, installer hash/size, application size and separate compiled/expected installed SHA-256, bundled CLI hash/size, and NSIS recipe hash. Locked Tauri temporarily changes the unique `__TAURI_BUNDLE_TYPE_VAR_UNK` marker to `__TAURI_BUNDLE_TYPE_VAR_NSS` while packaging and restores the raw executable afterward (tauri-utils 2.11.1, platform.rs). The validator predicts only this exact three-byte transformation in memory, fails on absent/duplicated raw marker, and never modifies a binary. This prediction is not payload extraction: actual installed app must match `application.sha256` exactly, not `compiled_sha256`, with no tolerated additional changes. No `latest.json`, `.sig`, or stable update artifacts are produced. A header/checksum check alone does not establish installer payload identity; provenance verification and VM acceptance are required.

## 2. Mandatory isolated acceptance, before a public preview

- **Not side-by-side or portable.** The current application identifier, config/log location, single-instance behavior, autostart registry entry and certain audio settings overlap stable installations. Merely changing the Tauri bundle identifier or overriding APPDATA would not isolate every native state path: `src-tauri/tauri.conf.json` sets `com.flowmix.desktop`, `src-tauri/src/lib.rs` uses a fixed local single-instance mutex, `src-tauri/src/logging.rs` has its own hard-coded log directory, and `src-tauri/src/autostart.rs` names the shared current-user Run value FlowMix. The profile store uses the app data directory; APO and audio endpoints can affect system state. Install only on a disposable Windows VM/snapshot or a fully authorized dedicated test computer after backing up relevant state. A separate Windows account does not isolate machine-wide APO configuration. Do not launch an internal beta on the owner's working system while stable/another beta is running. Tell volunteer testers the beta may replace their stable install; prefer a VM and offer an explicit back-up and restore checklist.
- In a clean Windows 10 and 11 VM, use a standard account, test the actual candidate installer and exact post-install application version/hash and adjacent `flowmixctl.exe` SHA-256/size against the receipt; ensure CLI `--help`, safe offline error without host, same-user controlled app/volume/mute readback and uninstall removal of both binaries. Test existing vs absent WebView2 runtime, offline behavior, cancellation/denied elevation, failed upgrade, restart, config/profile migration, file association, uninstall, and restoration from a pre-install VM snapshot. The existing installer does not guarantee rollback once an installer process begins; confirm recovery by restoring the known-good state rather than relying on an automatic rollback promise.
- On a separate snapshot with stable 2.3.0 installed, check the normal updater **check only**. It must still identify only the public stable channel after a candidate release. A beta manually installed may later discover a newer **stable** release through the existing endpoint and require the user's explicit Update action; this is not a beta update channel. The locked updater default compares versions, so 2.3.0 is not a newer release than a 2.4.0 beta; 2.4.0 stable can be newer. This is a source review, not a live check. Never use live stable release infrastructure for test update packages. No public install/update attempt is permitted on the owner's working session.
- If a future QA mode is proposed, require centralized isolated paths for config, logs, WebView data and temporary files, a distinct instance identity, no autostart/file association/remote-service/system route or APO mutation, an explicitly isolated synthetic audio backend, and before/after state-hash checks proving no writes outside its approved test workspace. Until such mode is implemented and independently proved, use the VM snapshot gate; a raw EXE or different bundle identifier is not isolation.
- Confirm Authenticode status honestly. This candidate workflow intentionally does not sign releases with production signing keys. Build provenance and checksums are not Windows Authenticode or Tauri updater signatures. Do not advise testers to disable Windows protections.

## 3. Exact authorized publication procedure (after acceptance)

Use a trusted maintainer checkout of the exact reviewed commit and downloaded Actions artifact from the matching workflow run. Replace the example placeholders with the actual approved commit and absolute candidate artifact folder. Keep the stable release snapshots/receipt locally. **These commands are not executed by the packaging workflow.**

```powershell
$repo = 'rextan181-prog/FlowMix'
$tag = 'v2.5.0-beta.1' # exact owner-approved candidate
$commit = '<approved lowercase 40-hex source commit>'
$assets = '<absolute downloaded artifact directory>'
$name = "FlowMix_$($tag.Substring(1))_x64-setup.exe"
$installer = Join-Path $assets $name
$receipt = Join-Path $assets 'CANDIDATE.json'
$sums = Join-Path $assets 'CANDIDATE-SHA256SUMS.txt'
$actual = (git rev-parse HEAD).Trim()
if ($LASTEXITCODE -ne 0 -or $actual -cne $commit) { throw 'Wrong reviewed checkout' }
python -B tools/check_candidate_assets.py $tag --commit $commit --assets $assets
if ($LASTEXITCODE -ne 0) { throw 'Candidate asset check failed' }
# Verify before every further step; abort on any failed command or disagreement.
foreach ($file in @($installer, $receipt, $sums)) {
    gh attestation verify $file --repo $repo --signer-workflow "$repo/.github/workflows/candidate.yml" --source-digest $commit
    if ($LASTEXITCODE -ne 0) { throw "Candidate provenance verification failed: $file" }
}
$stableBefore = gh api "repos/$repo/releases/latest" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $stableBefore.tag_name -cne 'v2.3.0' -or $stableBefore.prerelease -or $stableBefore.draft) { throw 'Stable baseline changed; stop and reevaluate' }
# Independently download/read the stable latest.json and record its SHA-256 and exact asset list; do not modify any existing release.
```

Only after the owner has approved the **exact candidate package, source commit, prerelease notes, visibility and tag**, an authorized maintainer may create the candidate tag on that exact commit (never retarget an existing tag), push only that tag, and confirm the remote tag resolves to the reviewed commit. If the tag exists or a draft exists, stop; reconcile the actual state instead of overwriting/retrying blindly. Use the existing trusted repository review and push process, not a local unreviewed checkout. Prepare accurate release notes describing beta limitations, manual opt-in, no rollback guarantee, installation warning, provenance and actual signing status.

From the approved checkout and verified files, create a **draft** prerelease with an explicit negative Latest flag and exactly the three verified files (no wildcard):

```powershell
# Draft creation requires the previously approved, verified remote tag.
gh release create $tag $installer $receipt $sums --repo $repo --verify-tag --draft --prerelease --latest=false --title "FlowMix $tag (manual preview)" --notes-file '<approved candidate release notes>'
# Inspect draft by its exact tag. Confirm draft/prerelease flags, exact three asset names and sizes, then download and revalidate the three draft assets and each asset attestation.
gh release view $tag --repo $repo --json tagName,isDraft,isPrerelease,assets,url
# Only after readback and approval; do not use --latest or edit stable release.
gh release edit $tag --repo $repo --draft=false --prerelease --latest=false
# Confirm exact candidate is public and marked prerelease; confirm stable Latest remains the same.
gh release view $tag --repo $repo --json tagName,isDraft,isPrerelease,assets,url
$stableAfter = gh api "repos/$repo/releases/latest" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $stableAfter.id -ne $stableBefore.id -or $stableAfter.tag_name -cne $stableBefore.tag_name) { throw 'Latest release changed unexpectedly; stop' }
# Compare stable asset IDs, names, sizes, digests (where available), and downloaded latest.json SHA-256. Stop/report any discrepancy; never auto-repair stable.
```

GitHub release creation/upload/edit is not atomic; on an error, inspect the exact candidate tag and draft state, compare assets and flags, and report a partial outcome instead of declaring success or retrying blindly. Cancelled workflow runs, missing attestations, wrong versions, failed checks or incomplete asset sets cannot authorize publication. The stable workflow still accepts only stable tags and its own updater signing/manifest policy. GitHub supports explicit non-Latest release creation ([CLI reference](https://cli.github.com/manual/gh_release_create), [release API](https://docs.github.com/en/rest/releases/releases)). This procedure cannot prevent a manual administrator from changing Latest outside the approved workflow; respect the explicit `--latest=false` safeguard and verify both endpoints after release. No `latest.json` or updater `.sig` ever belongs in the candidate asset set.

The Windows candidate CLI is built and tested separately with RUSTFLAGS="-C target-feature=+crt-static". The packaging validator inspects its PE import directory and rejects unbundled VC++ Redistributable DLLs, malformed imports and delay imports. Do not install a runtime merely to make the clean-guest acceptance pass; the bundled CLI must work on the fresh guest with the supported Windows OS runtime.

The manual CI CLI gate uses 	ools/test_candidate_cli_windows.ps1. On ordinary Windows it runs the full CLI suite. On an elevated GitHub-hosted Windows runner it runs all tests other than the one ordinary-user transport test, explicitly proving elevated client and server rejection, then runs the exact compiled test executable as a temporarily created, verified ordinary local account (identity test and real named-pipe fake-dispatch roundtrip). Both exact tests must execute and pass; the temporary account and test artifact are removed. No runtime elevation check is weakened, and an elevated developer workstation is refused unless operating in the explicit disposable Sandbox fixture mode.

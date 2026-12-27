# FlowMix recovery v2 foundation (standalone, not integrated)
## Status
- Runnable Rust foundation; no FlowMix app entry point, no audio/system mutation.
- Final local test receipt: cargo fmt --check PASS; cargo test --offline --locked --lib PASS (54 tests, 0 failures); cargo clippy --offline --locked --all-targets -- -D warnings PASS.
- Windows fixture tests exercised the same-directory archive/replace helper in disposable directories, not a user's actual settings or hardware.
- The preceding engineering design used a separate Python policy oracle; 46/46 Python model tests passed. Native lifecycle fixes were delivered separately.

## Foundation files
- schema.rs: strict canonical versioned envelope, SHA-256 integrity, exact scalar bits, separate mute/volume fields, full per-session scope, revision, phase constraints and bounds.
- store.rs / disk.rs: conditional revision update, dual-slot verification, high-water mark, degraded read-only on missing/torn/conflicting slot, write-through Windows replace/archive adapter.
- migration.rs: preserve exact original legacy bytes first; never confer runtime ownership on legacy app-level hints. Invalid legacy/future versions remain preserved. Reopening migration is idempotent.
- identity.rs: current raw native evidence must be complete, unambiguous and verified across matching observations; display-synthetic identity is not proof.
- policy.rs: durable prepare before native mutation; reread current exact identity/value; confirm result by readback and native status; preserve unresolved work on any uncertainty. Manual supersession wins, even same-value event. New effect epoch requires explicit re-arm. Cross-crash review-only; one-shot ticket requires matching identity/current value/revision and explicit user intent.
- tests.rs / policy_tests.rs: fake adapter and isolated Windows filesystem fixtures, not real COM or physical sound.

## Minimum next stage, before enabling new behavior
1. Port the adapter to an independent branch. Supply raw native session instance identifier, stable endpoint identity, PID + process creation identity, Windows logon identity, handle/topology observation generation, and exact readbacks; never use UI app-key or synthesized grouping as identity.
2. Integrate ownership/event context with manual controls, native OnSimpleVolumeChanged events and independently verified current session presence. Route volume, peak guard, ducking and Solo ownership per session and field. Do not retry failed/ambiguous writes against a replacement session; no application-level replay.
3. Move durable I/O into a dedicated serial worker: native MTA/UI stays responsive; no write until verified prepare acknowledgement and fresh native preflight. Deadline/queue failure disables the automatic action with persistent truthful status. Verify shutdown flushing, journal failure, manual overrides while pending, exact acknowledgement and disk-full behavior.
4. Implement a persistent bilingual review UI displaying exact-session proposals only; current value + historical baseline, select intended session manually, confirmation ticket expires as soon as current session/value/generation changes. Legacy archive is historical guidance, not current identity, and must remain manually recoverable without inventing ownership. Preserve both old source bytes and v2 slots across upgrades/downgrades. Never show 'restored' without native readback and journal acknowledgement.
5. Controlled isolated Windows VM (fresh synthetic app-data, test audio processes/devices, not the developer's day-to-day audio): compare mixed per-app sessions (both original mute states and unequal volume), second endpoint for same app, manual external mixer/COM changes incl same value, PID reuse/session replacement, invalid/partial COM enumeration, disappeared/returning sessions, HRESULT/readback failures and rounding, write/ack/disk failures before/after each phase, terminate process between prepare/write/confirm and restore/write/confirm, corrupt/torn slots and legacy duplicate archive, existing older startup and clean restart. Confirm no unintended device/app changes, no stale replay, no lost evidence, no silent attenuation. Use actual native metrics/readbacks and audible controlled tests after fake unit tests.

## Beta.4 release gate
**P1 unresolved**: startup app-level recovery retirement and Solo ownership/restore error paths; do not represent as repaired in current integrated beta.4. Standalone foundation alone does not close this gate.

## Legacy mitigation exploration
See beta4-mitigation/PROTOTYPE-NOT-READY.md. This is intentionally not an approved production patch. Do not apply it to the integrated candidate.

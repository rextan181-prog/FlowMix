# Code signing policy / Политика подписания кода

**Status: preparation, not SignPath enrollment.** FlowMix is preparing for legitimate Windows Authenticode code signing. It has not been accepted by SignPath Foundation and does not currently have a SignPath Foundation certificate. This policy distinguishes existing release verification from the additional requirements that must be completed before using a Foundation certificate. It is not a statement that all acceptance requirements are met.

## Current release verification

- Official source: [rextan181-prog/FlowMix](https://github.com/rextan181-prog/FlowMix), GPL-3.0-or-later ([LICENSE](LICENSE)). Official downloads: [GitHub Releases](https://github.com/rextan181-prog/FlowMix/releases). The publicly released installer format is Windows NSIS. The public releases at the time of this preparation are 2.1.0 and 2.2.0; development/test builds are separate and must not be presented as published releases.
- Releases are built from official version tags in [GitHub Actions](.github/workflows/release.yml), with build-provenance attestations and release hashes. The local release validation work adds stable-tag/source-version checks, exact installer naming and Tauri updater-signature/SHA/manifest validation. Check the actual release and workflow revision before relying on a check. Build provenance is evidence of origin, not a claim of byte-for-byte reproducibility or an independent malware clearance.
- The Tauri updater verifies the release installer with its own embedded updater public key and signature (`.sig`). **That is distinct from an Authenticode Windows publisher signature.** The current local application and NSIS installer had product name FlowMix and file/product version 2.2.0 in a read-only PE metadata check; both were unsigned in that check. This does not constitute a signing certificate or proof of trust for a future build.
- Obtain official downloads from the repository. Compare the SHA-256 to the release's `SHA256SUMS.txt` and verify the GitHub attestation using the documented commands. Check the actual Windows publisher signature once signed builds are available. An unsigned build may display Windows warnings; do not treat provenance or an old scan as proof of safety, disable protection, or proceed with an unexpected or mismatching file. Report discrepancies under [SECURITY.md](SECURITY.md).

## Proposed signing roles and security

The repository is managed under [@rextan181-prog](https://github.com/rextan181-prog). The following assignments are **proposed and require the repository owner's explicit confirmation** before requesting a production signing certificate:

| SignPath role | Proposed responsibility |
|---|---|
| Authors / committers | The repository owner account and any explicitly trusted maintainers identified by the owner; responsible for source and build configuration. |
| Reviewers | The owner and/or named trusted team members designated by the owner. Contributions from people outside the trusted committers, including build scripts and workflow changes, must be reviewed before merging. |
| Signing approvers | The owner and any explicitly designated trusted release approvers. Each signing request requires deliberate manual release approval of the exact source/tag and artifact, rather than unattended approval. |

All participating members must enable multi-factor authentication on GitHub and SignPath and keep signing credentials in the approved service and protected CI credential storage. **MFA and actual team membership/permissions are not verified by this document.** Confirm roles and security settings before applying/enabling signing. Do not publish or transmit signing credentials in issues, logs, configuration files or support material.

## Future SignPath integration (conditional)

If SignPath Foundation accepts the project, the signing publisher would be SignPath Foundation (not a personal certificate issued to the project). At that time the repository home and download/release pages will display the required accurate provider/certificate attribution and confirmed team roles. The project will comply with the Foundation's [terms](https://signpath.org/terms) and [trusted GitHub build system](https://docs.signpath.io/trusted-build-systems/github) rather than circumventing any source or approval checks.

Before requesting production signing, implement and verify:

1. Restrict signing to this repository's verifiable official source/build workflow, reviewed changes and exact release tag. Require manual approval for each release signing; do not allow arbitrary local EXEs to be signed or unsigned/prerelease artifacts to masquerade as an official release.
2. Review dependencies, installer contents and third-party rights; use a reproducible dependency lock strategy and pinned build toolchain/actions where practical. Define specific SignPath artifact configuration and [file metadata restrictions](https://docs.signpath.io/artifact-configuration/reference): own executable/installer ProductName = FlowMix, consistent product/file release version matching the source/tag, no unintended binaries. Validate the final artifact and actual Authenticode signer/signature.
3. Sign only binaries built from the project's own source as allowed by SignPath. Third-party tools/runtime components remain covered by their own publishers/permissions, and must not be re-signed as FlowMix's own code. Verify the installer contents, dependency licenses and the permitted system-library exception where applicable.
4. Arrange the trusted build/sign/install package sequence so the intended own application and the final installer receive the approved Windows signatures. After any Authenticode signing changes the installer bytes, generate/verify the final Tauri updater `.sig`, `latest.json`, SHA-256 and provenance against those exact final bytes. Verify all metadata/assets before publishing. Do not reuse stale updater signatures or hashes.
5. Update [the privacy policy](PRIVACY.md), user notices, uninstall/restore guidance and release notes for the actual signed release, verify removal and persistent Windows changes, and cooperate with legitimate security reports. Consider a software bill of materials to document dependencies.

### Third-party data and optional tools

FlowMix source is GPL-3.0-or-later. The included OPRA catalog is separately attributed open data under CC BY-SA 4.0, with its source version, attribution, adaptations and selection documented in [docs/autoeq-sources.md](docs/autoeq-sources.md). The new online AutoEq import is on demand, from a pinned official source for personal use; third-party result files are not included in the FlowMix distribution and their data rights may vary. These separate data/asset licenses, including OPRA attribution and logo, and the precise interpretation of SignPath's component conditions still need to be reviewed with the complete dependency and installer inventory; they are not represented as a blanket OSI approval of all data.

Equalizer APO is an optional separate upstream installation selected by the user, not a binary maintained or signed by FlowMix. The current download path uses the official upstream latest-download endpoint and basic installer-format validation; this alone is not cryptographic proof of upstream identity. Before production signing, review the external-install path and use a verified pinned upstream release/signature or an explicitly user-directed official installation flow. Do not sign third-party binaries with the project's certificate.

## Privacy and security contact

See [Privacy policy](PRIVACY.md) for local audio measurements, opt-in measurement, network requests and optional LAN remote behavior, system changes, backups and uninstallation. Report concerns according to [SECURITY.md](SECURITY.md). The project will assist investigation of legitimate reports or allegations as required by SignPath's policy.

SignPath's [application page](https://signpath.org/apply) is available when these preparations and owner responsibilities have been confirmed. Acceptance is the Foundation's decision based on its conditions, project control and verifiable reputation. **An application has not been submitted as part of this preparation; no certificate, signing subscription or approval is claimed.**

---

## По-русски — статус и обязательства

Сейчас FlowMix готовится к легитимной Windows Authenticode-подписи. SignPath Foundation ещё не принял проект, сертификат не получен; текущие локальные EXE и установщик 2.2.0 при проверке метаданных не подписаны Authenticode. Уже существующие GH-аттестация, SHA-256 и Tauri-подпись обновления не заменяют Windows-подпись издателя. Проверяйте происхождение и хэш официального релиза; не отключайте защитные механизмы из-за неподписанного файла.

Предлагаемые роли: владелец [репозитория rextan181-prog](https://github.com/rextan181-prog) и подтверждённые им участники — авторы/коммиттеры и проверяющие; отдельно подтверждённые доверенные участники — утверждающие каждую заявку на подпись вручную. Реальные участники, права и MFA в GitHub и SignPath пока не подтверждены. После принятия проекта Foundation будет издателем сертификата; только тогда добавляется действительная атрибуция поставщика в README и страницы загрузки.

Перед рабочей подписью нужно утвердить роли, MFA, проверку изменений/CI, доверенную сборку только собственного официального кода, ручное утверждение каждого подписания, конфигурацию артефактов и проверку ProductName/версии/издателя, собрать опись лицензий и состава установщика, проверить установку/удаление и стороннюю загрузку Equalizer APO. Важно сформировать Tauri `.sig`, SHA-256, `latest.json` и подтверждение происхождения уже для окончательно подписанных байтов. Подробнее — [условия SignPath](https://signpath.org/terms), [интеграция GitHub](https://docs.signpath.io/trusted-build-systems/github), [политика конфиденциальности](PRIVACY.md) и [безопасность](SECURITY.md).

Это подготовительная политика, а не подтверждение допуска. [Форма заявки](https://signpath.org/apply) существует, но заявка в рамках этой подготовки не отправлялась.

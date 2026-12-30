"""Hermetic stable pre-acceptance tests. All PE/signature inputs below are synthetic.
Signature-verification calls are mocked only in evidence tests, never in the executable gate.
No application, installer, signing service, network or credentials are loaded.
"""
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import check_candidate_assets as candidate
import check_release as stable
import check_stable_profile as profile
from test_candidate_assets import pe_bytes

ROOT = Path(__file__).resolve().parents[1]
TAG = "v2.5.0"
VERSION = "2.5.0"
COMMIT = "d" * 40
BRANCH = "review/flowmix-2.5.0-stable-stage"
NAME = "FlowMix_2.5.0_x64-setup.exe"


class StableSourceTests(unittest.TestCase):
    def test_exact_proposed_source_alignment_and_existing_trust(self):
        profile.require_source(ROOT, TAG)
        self.assertEqual(stable.read_json(ROOT / "src-tauri" / "tauri.release.conf.json"), profile.RELEASE_OVERLAY)
        candidate.require_manual_overlay(ROOT)
        self.assertRaises(ValueError, candidate.identity, TAG, COMMIT)
        self.assertRaises(ValueError, profile.identity, "v2.5.0-beta.1", COMMIT)
        # Existing beta's signature/asset gates are not weakened or reused for stable.
        self.assertRaises(ValueError, profile.identity, "v2.5.1", COMMIT)
        self.assertRaises(ValueError, profile.identity, TAG, "A" * 40)

    def test_automatic_v250_tag_publication_is_unarmed(self):
        text = (ROOT / ".github/workflows/release.yml").read_text("utf8")
        self.assertIn("if ($env:GITHUB_REF_NAME -ceq 'v2.5.0')", text)
        self.assertLess(text.index("Block unaccepted automatic publication"), text.index("actions/checkout@v4"))
        # Current offline proposal deliberately omits the workflow from active .github.
        # If later explicitly registered into a reviewed branch, this test must still run
        # and verify that it is the no-publication stage, never demand an unsafe bypass.
        stage = ROOT / ".github/workflows/stable-stage.yml"
        if stage.is_file():
            draft = stage.read_text("utf8")
            self.assertIn("workflow_dispatch:", draft)
            self.assertIn("environment: stable-release-signing", draft)
            self.assertIn("github.ref_name == 'review/flowmix-2.5.0-stable-stage'", draft)
            self.assertIn("refs/heads/review/flowmix-2.5.0-stable-stage", draft)
            self.assertIn("contents: read", draft)
            self.assertIn("persist-credentials: false", draft)
            for forbidden in ("contents: write", "gh release", "git push", "git tag", "workflow_run:", "push:"):
                self.assertNotIn(forbidden, draft)
            for line in draft.splitlines():
                if "uses: " in line:
                    self.assertRegex(line, r"uses: [^@]+@[0-9a-f]{40}(?:\s|$)")

    def test_exact_stable_overlay_no_updater_or_identity_drift(self):
        for o in ({"bundle": {"createUpdaterArtifacts": False, "externalBin": [candidate.CLI_SIDECAR]}},
                  {"bundle": {"createUpdaterArtifacts": 1, "externalBin": [candidate.CLI_SIDECAR]}},
                  {"bundle": {"createUpdaterArtifacts": True}},
                  {"bundle": {"createUpdaterArtifacts": True, "externalBin": ["other"]}},
                  dict(profile.RELEASE_OVERLAY, identifier="fixture")):
            with self.subTest(o=o), patch.object(stable, "read_json", return_value=o):
                with self.assertRaisesRegex(ValueError, "stable overlay"):
                    profile.require_release_overlay(ROOT)


class StableEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="stable-fixture-", dir=Path(__file__).resolve().parent)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "src-tauri").mkdir()
        (self.root / "tools").mkdir()
        (self.root / "src-tauri/tauri.release.conf.json").write_text(json.dumps(profile.RELEASE_OVERLAY), encoding="utf8")
        (self.root / "tools/tauri.candidate.conf.json").write_text(json.dumps(candidate.OVERLAY), encoding="utf8")
        self.app = self.root / "flowmix.exe"
        self.cli = self.root / "flowmixctl.exe"
        self.app.write_bytes(pe_bytes(b"app" + candidate.TAURI_RAW_MARKER))
        self.cli.write_bytes(pe_bytes(b"cli"))
        self.assets = self.root / "four"
        self.assets.mkdir()
        (self.assets / NAME).write_bytes(pe_bytes(b"installer", x64=False))
        (self.assets / (NAME + ".sig")).write_bytes(b"FAKE_SIGNATURE_FOR_GATE_MOCK_ONLY")
        (self.assets / "latest.json").write_text("SYNTHETIC", encoding="utf8")
        (self.assets / "SHA256SUMS.txt").write_text("SYNTHETIC", encoding="utf8")
        self.evidence = self.root / "evidence"
        self.evidence.mkdir()
        self.output = self.evidence / profile.RECEIPT
        self.embedding = self.evidence / "embedding.json"
        self.zip = self.root / "fake-verifier.zip"
        self._source_mock = patch.object(stable, "inputs", return_value=b"synthetic trust fixture")
        self._source_mock.start()
        self.addCleanup(self._source_mock.stop)
        self.side = profile.stage_cli(self.root, self.cli)
        self.recipe = self.root / "installer.nsi"
        # Minimal synthetic rendered recipe fixture; real NSIS output is checked in CI.
        self.recipe.write_text("\n".join((
            f'!define VERSION "{VERSION}"', f'!define MAINBINARYSRCPATH "{self.app}"',
            'IfErrors 0 +3', '  SetErrorLevel 2', '  Abort',
            'IfFileExists "${file}" +3 0', '  SetErrorLevel 2', '  Abort',
            'Section Install', '  AllowSkipFiles off', '  SetOverwrite on',
            '  ClearErrors', '  SetOutPath $INSTDIR', '  !insertmacro FlowMixRequireSuccess "path"',
            '  GetTempFileName $0 "$INSTDIR"', '  !insertmacro FlowMixRequireSuccess "probe"',
            '  ClearErrors', '  Delete "$0"', '  !insertmacro FlowMixRequireSuccess "cleanup"',
            '  Call CheckIfAppIsRunning',
            '  ClearErrors', '  File "${MAINBINARYSRCPATH}"', '  !insertmacro FlowMixRequireSuccess "main"',
            r'  !insertmacro FlowMixRequireFile "$INSTDIR\${MAINBINARYNAME}.exe" "main"',
            '  ClearErrors', f'  File /a "/oname=flowmixctl.exe" "{self.side}"',
            '  !insertmacro FlowMixRequireSuccess "FlowMix: sidecar extraction failed."',
            r'  !insertmacro FlowMixRequireFile "$INSTDIR\flowmixctl.exe" "FlowMix: sidecar missing."',
            '  ClearErrors', '  WriteUninstaller "$INSTDIR\\uninstall.exe"',
            '  !insertmacro FlowMixRequireSuccess "uninstaller"',
            r'  !insertmacro FlowMixRequireFile "$INSTDIR\uninstall.exe" "uninstaller"',
            '  ; Create file associations', 'SectionEnd', 'Section Uninstall',
            r'  Delete "$INSTDIR\flowmixctl.exe"', 'SectionEnd', '',
        )), encoding="utf8")
        self.report = {"sha256": stable.digest(self.app), "bytes": self.app.stat().st_size,
                       "features": list(profile.FEATURES[1:]), "tauri": ["custom-protocol","compression"],
                       "frontendDist": "../dist", "resources": [{"route":"/index.html","sha256":"a"*64,"length":123}]}
        self.embedding.write_text(json.dumps(self.report), encoding="utf8")

    def build(self, app_version=VERSION, auth="NotSigned", output=None, branch=BRANCH):
        return profile.make_receipt(self.root, TAG, COMMIT, branch, self.assets, self.zip, self.app, self.cli, self.recipe,
                                    self.embedding, app_version, VERSION, VERSION, VERSION, auth, "NotSigned", output or self.output)

    def verify(self, commit=COMMIT, branch=BRANCH):
        return profile.verify_receipt(self.root, TAG, commit, branch, self.assets, self.zip, self.output, self.embedding)

    def test_stage_cli_exclusive_and_exact_static_imports(self):
        self.assertEqual(stable.digest(self.side), stable.digest(self.cli))
        with self.assertRaisesRegex(ValueError, "already exists"):
            profile.stage_cli(self.root, self.cli)
        self.cli.write_bytes(pe_bytes(b"bad", imports=("kernel32.dll","VCRUNTIME140.dll")))
        with self.assertRaisesRegex(ValueError, "Redistributable"):
            profile.stage_cli(self.root, self.cli)

    def test_signed_asset_gate_calls_unchanged_real_validator(self):
        with patch.object(profile.subprocess, "run") as call:
            profile.verify_release_assets(self.root, TAG, self.assets, self.zip)
            args = call.call_args.args[0]
            self.assertIn("check_release.py", args[2])
            self.assertIn("--minisign-zip", args)
            self.assertIn("--assets", args)
            self.assertNotIn("--candidate", args)
            self.assertTrue(call.call_args.kwargs["check"])
        (self.assets / "STABLE_BUILD_RECEIPT.json").write_text("not public", encoding="utf8")
        with patch.object(profile.subprocess, "run") as call, self.assertRaisesRegex(ValueError, "extra candidate assets"):
            profile.verify_release_assets(self.root, TAG, self.assets, self.zip)
            call.assert_not_called()

    def test_receipt_correct_exact_bytes_and_no_publication_claim(self):
        with patch.object(profile, "verify_release_assets") as sig:
            r = self.build()
            sig.assert_called_once_with(self.root, TAG, self.assets, self.zip)
            self.assertEqual(r, self.verify())
        self.assertEqual(r["source_commit"], COMMIT)
        self.assertEqual(r["staging_branch"], BRANCH)
        self.assertEqual(r["features"], list(candidate.FEATURES))
        self.assertTrue(r["updater_signature_verified"])  # mocked signature only in this test
        self.assertFalse(r["native_acceptance"])
        self.assertFalse(r["publication_authorized"])
        self.assertEqual(r["distribution"], "signed-staging-only")
        self.assertEqual(set(r["public_assets"]), set(profile.required_files(TAG)))
        self.assertEqual(r["cli"]["sha256"], stable.digest(self.cli))
        self.assertEqual(r["application"]["compiled_sha256"], stable.digest(self.app))
        self.assertEqual(r["application"]["expected_installed_sha256"],
                         candidate.expected_nsis_app(self.app)[1])
        self.assertEqual(r["embedding_report"]["sha256"], stable.digest(self.embedding))
        self.assertEqual(set(x.name for x in self.assets.iterdir()), set(profile.required_files(TAG)))

    def test_signature_failure_cannot_create_receipt(self):
        with patch.object(profile, "verify_release_assets", side_effect=ValueError("signature failed")), self.assertRaisesRegex(ValueError,"signature failed"):
            self.build()
        self.assertFalse(self.output.exists())

    def test_deny_wrong_versions_signature_readback_and_receipt_path(self):
        with patch.object(profile, "verify_release_assets"):
            for bad in ("2.5.0-beta.1","2.3.0"):
                with self.subTest(bad=bad), self.assertRaisesRegex(ValueError,"FileVersion"):
                    self.build(app_version=bad)
            with self.assertRaisesRegex(ValueError, "staging branch"):
                self.build(branch="main")
            with self.assertRaisesRegex(ValueError, "Authenticode"):
                self.build(auth="HashMismatch")
            with self.assertRaisesRegex(ValueError,"separate evidence"):
                self.build(output=self.assets / profile.RECEIPT)
        self.assertFalse(self.output.exists())

    def test_embedding_requires_exact_features_match_and_raw_application(self):
        for bad in (dict(self.report, features=[]),
                    dict(self.report, features=list(profile.FEATURES[1:])+["extra"]),
                    dict(self.report, sha256="f"*64),
                    dict(self.report, tauri=["custom-protocol"]),
                    dict(self.report, resources=[])):
            self.embedding.write_text(json.dumps(bad), encoding="utf8")
            with patch.object(profile,"verify_release_assets"), self.assertRaises(ValueError):
                self.build()
            self.assertFalse(self.output.exists())

    def test_receipt_deny_changed_assets_or_false_approval(self):
        with patch.object(profile, "verify_release_assets"):
            r = self.build()
            with self.assertRaisesRegex(ValueError,"identity"):
                self.verify("e"*40)
            with self.assertRaisesRegex(ValueError,"staging branch"):
                self.verify(branch="review/flowmix-2.5.0-stable")
            mutated = dict(r, publication_authorized=True)
            self.output.write_text(json.dumps(mutated), encoding="utf8")
            with self.assertRaisesRegex(ValueError,"approval"):
                self.verify()
            self.output.write_text(json.dumps(r), encoding="utf8")
            (self.assets / NAME).write_bytes(pe_bytes(b"changed", x64=False))
            with self.assertRaisesRegex(ValueError, "asset bytes/hash"):
                self.verify()

    def test_bad_rendered_guards_block_stable_receipt(self):
        good = self.recipe.read_text(encoding="utf8")
        guard = r'!insertmacro FlowMixRequireFile "$INSTDIR\flowmixctl.exe" "FlowMix: sidecar missing."'
        self.assertIn(guard, good)
        variants = (
            good.replace(guard, '; missing sidecar presence guard'),
            good.replace(guard, guard.replace('flowmixctl.exe', 'wrong.exe')),
            good.replace('AllowSkipFiles off', 'AllowSkipFiles on'),
        )
        for bad in variants:
            with self.subTest(bad=bad), patch.object(profile, "verify_release_assets"), self.assertRaises(ValueError):
                self.assertNotEqual(bad, good)
                self.recipe.write_text(bad, encoding="utf8")
                self.build()
            self.assertFalse(self.output.exists())
        self.recipe.write_text(good, encoding="utf8")
        with patch.object(profile, "verify_release_assets"):
            record = self.build()
        self.assertTrue(self.output.is_file())
        self.assertEqual(record["nsis_recipe_sha256"], stable.digest(self.recipe))

    def test_nsis_sidecar_recipe_gate_still_exact(self):
        self.side.write_bytes(pe_bytes(b"wrong sidecar"))
        with patch.object(profile, "verify_release_assets"), self.assertRaisesRegex(ValueError,"sidecar differs"):
            self.build()
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()

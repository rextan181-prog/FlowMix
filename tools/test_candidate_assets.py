"""Synthetic packaging-contract tests. Never build, download, sign or run an installer."""
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import check_candidate_assets as candidate

TAG = "v2.4.0-beta.4"
COMMIT = "a" * 40
INSTALLER = "FlowMix_2.4.0-beta.4_x64-setup.exe"


class CandidateAssetTests(unittest.TestCase):
    def setUp(self):
        # Explicit test workspace; TemporaryDirectory only cleans its own unique fixture.
        self.temp = tempfile.TemporaryDirectory(prefix="candidate-fixture-", dir=Path(__file__).resolve().parent)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / "nsis"
        self.assets = self.root / "assets"
        self.source.mkdir()
        (self.source / INSTALLER).write_bytes(b"MZsynthetic-installer-fixture")
        self.app = self.root / "flowmix.exe"
        self.app.write_bytes(b"MZsynthetic-app-fixture")

    def stage(self, version=TAG[1:]):
        candidate.stage(TAG, COMMIT, self.source, self.assets, self.app, version)

    def test_exact_manual_asset_set_and_source_receipt(self):
        self.stage()
        receipt = candidate.verify(TAG, COMMIT, self.assets)
        self.assertEqual(receipt["source_commit"], COMMIT)
        self.assertFalse(receipt["updater_artifacts"])
        self.assertNotIn("platforms", receipt)
        self.assertEqual({p.name for p in self.assets.iterdir()}, {INSTALLER, candidate.MANIFEST, candidate.CHECKSUMS})
        self.assertEqual(receipt["installer"]["sha256"], candidate.stable.digest(self.source / INSTALLER))
        self.assertEqual(receipt["application"]["sha256"], candidate.stable.digest(self.app))

    def test_candidate_only_tag_and_exact_commit(self):
        for tag in ("v2.4.0", "2.4.0-beta.4", "v2.4.0-preview.4", "v2.4.0-beta.0"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                candidate.identity(tag, COMMIT)
        for commit in ("a" * 39, "b" * 41, "A" * 40, "g" * 40):
            with self.subTest(commit=commit), self.assertRaisesRegex(ValueError, "source commit"):
                candidate.identity(TAG, commit)
        self.assertEqual(candidate.identity(TAG, COMMIT), (TAG[1:], INSTALLER))

    def test_stage_rejects_updater_file_or_extra_artifact(self):
        for extra in ("latest.json", INSTALLER + ".sig", "extra.zip", "SHA256SUMS.txt"):
            with self.subTest(extra=extra):
                extra_path = self.source / extra
                extra_path.write_text("synthetic", encoding="utf-8")
                try:
                    with self.assertRaisesRegex(ValueError, "extra candidate assets"):
                        self.stage()
                    self.assertFalse(self.assets.exists())
                finally:
                    extra_path.unlink()

    def test_bad_app_version_or_invalid_executable_cannot_stage(self):
        with self.assertRaisesRegex(ValueError, "version"):
            self.stage("2.4.0")
        self.assertFalse(self.assets.exists())
        self.app.write_bytes(b"synthetic-not-an-exe")
        with self.assertRaisesRegex(ValueError, "PE header"):
            self.stage()
        self.assertFalse(self.assets.exists())

    def test_staged_candidate_never_merges_or_replaces(self):
        self.stage()
        before = (self.assets / candidate.MANIFEST).read_bytes()
        with self.assertRaises(FileExistsError):
            self.stage()
        self.assertEqual((self.assets / candidate.MANIFEST).read_bytes(), before)

    def test_verifier_rejects_extra_files_and_digest_disagreement(self):
        self.stage()
        extra = self.assets / "latest.json"
        extra.write_text("synthetic", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "extra candidate assets"):
            candidate.verify(TAG, COMMIT, self.assets)
        extra.unlink()
        (self.assets / INSTALLER).write_bytes(b"MZmodified-fixture")
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            candidate.verify(TAG, COMMIT, self.assets)

    def test_verifier_rejects_commit_or_channel_conflict(self):
        self.stage()
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            candidate.verify(TAG, "b" * 40, self.assets)
        manifest = self.assets / candidate.MANIFEST
        original = json.loads(manifest.read_text(encoding="utf-8"))
        original["updater_artifacts"] = True
        manifest.write_text(json.dumps(original), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            candidate.verify(TAG, COMMIT, self.assets)
        original["updater_artifacts"] = 0  # JSON number is not an explicit boolean false
        manifest.write_text(json.dumps(original), encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            candidate.verify(TAG, COMMIT, self.assets)

    def test_overlay_cannot_enable_updater_assets_or_override_identity(self):
        for invalid in ({"bundle": {"createUpdaterArtifacts": True}}, {"bundle": {"createUpdaterArtifacts": 0}}, {"bundle": {"createUpdaterArtifacts": False}, "identifier": "fixture"}):
            with self.subTest(overlay=invalid), patch.object(candidate.stable, "read_json", return_value=invalid):
                with self.assertRaisesRegex(ValueError, "disable updater"):
                    candidate.require_manual_overlay(Path("fixture"))
        with patch.object(candidate.stable, "read_json", return_value={"bundle": {"createUpdaterArtifacts": False}}):
            candidate.require_manual_overlay(Path("fixture"))


if __name__ == "__main__":
    unittest.main()

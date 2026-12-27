"""Synthetic packaging-contract tests. Never download, sign or run an installer."""
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

import check_candidate_assets as candidate

TAG = "v2.5.0-beta.1"
COMMIT = "a" * 40
INSTALLER = "FlowMix_2.5.0-beta.1_x64-setup.exe"


def pe_bytes(marker, x64=True, imports=("kernel32.dll",)):
    p = bytearray(1024)
    p[:2] = b"MZ"
    struct.pack_into("<I", p, 60, 64)
    p[64:68] = b"PE\0\0"
    struct.pack_into("<H", p, 68, 0x8664 if x64 else 0x14C)
    struct.pack_into("<H", p, 70, 1)
    struct.pack_into("<H", p, 84, 240)
    struct.pack_into("<H", p, 88, 0x20B if x64 else 0x10B)
    struct.pack_into("<I", p, 88+108, 16)
    struct.pack_into("<II", p, 88+120, 0x1000, 20*(len(imports)+1))
    struct.pack_into("<8sIIII", p, 88+240, b".idata", 512, 0x1000, 512, 512)
    name_pos = 768
    for i, dll in enumerate(imports):
        name = dll.encode("ascii") + b"\0"
        struct.pack_into("<IIIII", p, 512+i*20, 1, 0, 0, 0x1000+name_pos-512, 1)
        p[name_pos:name_pos+len(name)] = name
        name_pos += len(name)
    return bytes(p) + marker


class CandidateAssetTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="candidate-fixture-", dir=Path(__file__).resolve().parent)
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.source = self.root / "nsis"
        self.assets = self.root / "assets"
        self.source.mkdir()
        (self.source / INSTALLER).write_bytes(pe_bytes(b"installer", x64=False))
        self.app = self.root / "flowmix.exe"
        self.cli = self.root / candidate.CLI_NAME
        self.app.write_bytes(pe_bytes(b"app" + candidate.TAURI_RAW_MARKER))
        self.cli.write_bytes(pe_bytes(b"cli"))
        (self.root / "src-tauri").mkdir()
        (self.root / "tools").mkdir()
        (self.root / "tools" / "tauri.candidate.conf.json").write_text(json.dumps(candidate.OVERLAY), encoding="utf-8")
        self.sidecar = candidate.stage_cli(self.root, self.cli)
        self.script = self.root / "installer.nsi"
        self.write_script()

    def write_script(self, *, extra_copy=False, omit_delete=False, source=None, main=None):
        copy = f'  File /a "/oname=flowmixctl.exe" "{source or self.sidecar}"\n'
        self.script.write_text(f'!define VERSION "{TAG[1:]}"\n!define MAINBINARYSRCPATH "{main or self.app}"\n'
                               'Section Install\n  SetOutPath $INSTDIR\n  File "${MAINBINARYSRCPATH}"\n'
                               + copy + (copy if extra_copy else "") + 'SectionEnd\nSection Uninstall\n'
                               + ('' if omit_delete else '  Delete "$INSTDIR\\flowmixctl.exe"\n')
                               + 'SectionEnd\n', encoding="utf-8")

    def stage(self, version=TAG[1:]):
        candidate.stage(TAG, COMMIT, self.source, self.assets, self.app, version, self.cli, self.root, self.script)

    def test_exact_manual_asset_set_source_and_cli_receipt(self):
        self.stage()
        doc = candidate.verify(TAG, COMMIT, self.assets)
        self.assertEqual(doc["source_commit"], COMMIT)
        self.assertFalse(doc["updater_artifacts"])
        self.assertEqual(doc["features"], candidate.FEATURES)
        self.assertNotIn("platforms", doc)
        self.assertEqual({p.name for p in self.assets.iterdir()}, {INSTALLER, candidate.MANIFEST, candidate.CHECKSUMS})
        self.assertEqual(doc["installer"]["sha256"], candidate.stable.digest(self.source / INSTALLER))
        self.assertEqual(doc["application"]["compiled_sha256"], candidate.stable.digest(self.app))
        expected = self.app.read_bytes().replace(candidate.TAURI_RAW_MARKER, candidate.TAURI_NSIS_MARKER)
        self.assertEqual(doc["application"]["sha256"], hashlib.sha256(expected).hexdigest())
        self.assertEqual(doc["application"]["bytes"], self.app.stat().st_size)
        self.assertEqual(doc["application"]["expected_nsis_marker_patch"], "UNK->NSS")
        self.assertEqual(doc["cli"], {"file": "flowmixctl.exe", "sha256": candidate.stable.digest(self.cli),
                                        "bytes": self.cli.stat().st_size, "bundled": True})
        self.assertEqual(doc["nsis_recipe_sha256"], candidate.stable.digest(self.script))

    def test_bundle_marker_unique_immutability_and_no_other_changes(self):
        before = self.app.read_bytes()
        raw, expected, size = candidate.expected_nsis_app(self.app)
        patched = before.replace(candidate.TAURI_RAW_MARKER, candidate.TAURI_NSIS_MARKER, 1)
        self.assertEqual(raw, hashlib.sha256(before).hexdigest())
        self.assertEqual(expected, hashlib.sha256(patched).hexdigest())
        self.assertEqual(size, len(before))
        self.assertEqual(sum(a != b for a, b in zip(before, patched)), 3)
        self.assertEqual(self.app.read_bytes(), before)
        for marker in (b"missing", candidate.TAURI_RAW_MARKER * 2, candidate.TAURI_NSIS_MARKER):
            with self.subTest(marker=marker):
                self.app.write_bytes(pe_bytes(marker))
                with self.assertRaisesRegex(ValueError, "exactly one"):
                    self.stage()
                self.assertFalse(self.assets.exists())

    def test_candidate_only_tag_and_exact_commit(self):
        for tag in ("v2.5.0", "2.5.0-beta.1", "v2.5.0-preview.1", "v2.5.0-beta.0"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                candidate.identity(tag, COMMIT)
        for commit in ("a" * 39, "b" * 41, "A" * 40, "g" * 40):
            with self.subTest(commit=commit), self.assertRaisesRegex(ValueError, "source commit"):
                candidate.identity(TAG, commit)
        self.assertEqual(candidate.identity(TAG, COMMIT), (TAG[1:], INSTALLER))

    def test_stage_rejects_updater_file_or_extra_artifact(self):
        for extra in ("latest.json", INSTALLER + ".sig", "extra.zip", "SHA256SUMS.txt", "flowmixctl.exe"):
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
            self.stage("2.5.0")
        self.assertFalse(self.assets.exists())
        self.app.write_bytes(b"MZsynthetic-not-an-exe")
        with self.assertRaisesRegex(ValueError, "PE header"):
            self.stage()
        self.assertFalse(self.assets.exists())

    def test_cli_must_be_x64_and_exact_generated_copy(self):
        with self.assertRaisesRegex(ValueError, "already exists"):
            candidate.stage_cli(self.root, self.cli)
        self.cli.write_bytes(pe_bytes(b"wrong-architecture", x64=False))
        with self.assertRaisesRegex(ValueError, "x64"):
            self.stage()
        self.cli.write_bytes(pe_bytes(b"cli"))
        self.sidecar.write_bytes(pe_bytes(b"different-sidecar"))
        with self.assertRaisesRegex(ValueError, "sidecar differs"):
            self.stage()
        self.assertFalse(self.assets.exists())

    def test_cli_import_gate_rejects_redist_delay_and_invalid_table(self):
        for dll in ("VCRUNTIME140.dll", "MSVCP140.dll", "concrt140.dll", "ucrtbased.dll"):
            self.cli.write_bytes(pe_bytes(b"cli", imports=("kernel32.dll", dll)))
            with self.subTest(dll=dll), self.assertRaisesRegex(ValueError, "Redistributable"):
                candidate.require_cli_no_redistributable(self.cli)
        data = bytearray(pe_bytes(b"cli"))
        struct.pack_into("<II", data, 88+112+13*8, 0x1000, 20)
        self.cli.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "delay imports"):
            candidate.require_cli_no_redistributable(self.cli)
        data = bytearray(pe_bytes(b"cli"))
        struct.pack_into("<II", data, 88+120, 0x2000, 40)
        self.cli.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "import RVA"):
            candidate.require_cli_no_redistributable(self.cli)
        self.cli.write_bytes(pe_bytes(b"cli", imports=("api-ms-win-crt-runtime-l1-1-0.dll", "kernel32.dll")))
        self.assertIn("kernel32.dll", candidate.require_cli_no_redistributable(self.cli))

    def test_nsis_requires_exact_cli_inclusion_uninstall_and_app(self):
        self.write_script(extra_copy=True)
        with self.assertRaisesRegex(ValueError, "CLI inclusion"):
            self.stage()
        self.write_script(omit_delete=True)
        with self.assertRaisesRegex(ValueError, "uninstall path"):
            self.stage()
        wrong = self.root / "renamed.exe"
        wrong.write_bytes(self.cli.read_bytes())
        self.write_script(source=wrong)
        with self.assertRaisesRegex(ValueError, "outside approved"):
            self.stage()
        self.write_script(main=wrong)
        with self.assertRaisesRegex(ValueError, "main executable source"):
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
        (self.assets / INSTALLER).write_bytes(pe_bytes(b"modified", x64=False))
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            candidate.verify(TAG, COMMIT, self.assets)

    def test_verifier_rejects_commit_channel_features_and_cli_conflict(self):
        self.stage()
        with self.assertRaisesRegex(ValueError, "receipt differs"):
            candidate.verify(TAG, "b" * 40, self.assets)
        manifest = self.assets / candidate.MANIFEST
        original = json.loads(manifest.read_text(encoding="utf-8"))
        for key, value in (("updater_artifacts", True), ("updater_artifacts", 0), ("features", [])):
            bad = dict(original, **{key: value})
            manifest.write_text(json.dumps(bad), encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "receipt differs"):
                candidate.verify(TAG, COMMIT, self.assets)
        for key, value in (("expected_nsis_marker_patch", "ANY"), ("compiled_sha256", original["application"]["sha256"]), ("bytes", True)):
            bad = dict(original, application=dict(original["application"], **{key: value}))
            manifest.write_text(json.dumps(bad), encoding="utf-8")
            with self.assertRaises(ValueError):
                candidate.verify(TAG, COMMIT, self.assets)
        for key, value in (("bundled", False), ("bundled", 1), ("file", "other.exe"), ("bytes", True)):
            bad = dict(original, cli=dict(original["cli"], **{key: value}))
            manifest.write_text(json.dumps(bad), encoding="utf-8")
            with self.assertRaises(ValueError):
                candidate.verify(TAG, COMMIT, self.assets)

    def test_overlay_cannot_enable_updater_assets_or_override_identity_or_sidecar(self):
        for invalid in ({"bundle": {"createUpdaterArtifacts": True}}, {"bundle": {"createUpdaterArtifacts": 0, "externalBin": [candidate.CLI_SIDECAR]}}, {"bundle": {"createUpdaterArtifacts": False}}, {"bundle": {"createUpdaterArtifacts": False, "externalBin": ["other"]}}, dict(candidate.OVERLAY, identifier="fixture")):
            with self.subTest(overlay=invalid), patch.object(candidate.stable, "read_json", return_value=invalid):
                with self.assertRaisesRegex(ValueError, "disable updater"):
                    candidate.require_manual_overlay(Path("fixture"))
        with patch.object(candidate.stable, "read_json", return_value=candidate.OVERLAY):
            candidate.require_manual_overlay(Path("fixture"))


if __name__ == "__main__":
    unittest.main()

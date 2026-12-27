"""Hermetic channel and trust-policy regressions; no real keys, files, downloads or installs."""
import base64
import hashlib
import unittest
from pathlib import Path
from unittest.mock import patch

import check_release as gate


class SourceChannelContractTests(unittest.TestCase):
    def verify(self, version="2.4.0", *, candidate=False, js_change=None, toml_change=None, overlays=None):
        record = b"synthetic public record"
        updater = {
            "endpoints": [f"{gate.RELEASES}/latest/download/latest.json"],
            "pubkey": base64.b64encode(record).decode("ascii"),
            "requireSignedVersion": True,
        }
        js = {
            "tauri.conf.json": {"version": version, "plugins": {"updater": updater}},
            "package.json": {"version": version},
            "package-lock.json": {"version": version, "packages": {"": {"version": version}}},
        }
        cargo = {
            "Cargo.toml": f'[package]\nname = "flowmix"\nversion = "{version}"\n',
            "Cargo.lock": f'[[package]]\nname = "flowmix"\nversion = "{version}"\n',
        }
        overlays = overlays or {}
        js.update(overlays)
        if js_change:
            js_change(js)
        if toml_change:
            toml_change(cargo)
        with (
            patch.object(gate, "KEY_SHA", hashlib.sha256(record).hexdigest()),
            patch.object(gate, "read_json", side_effect=lambda p: js[p.name]),
            patch.object(Path, "read_text", lambda p, **kw: cargo[p.name]),
            patch.object(Path, "is_file", lambda p: p.name in overlays),
        ):
            self.assertEqual(gate.inputs(Path("fixture"), version, candidate=candidate), record)

    def test_exact_stable_and_candidate_channels(self):
        self.verify("2.4.0")
        self.verify("2.4.0-beta.3", candidate=True)
        for malformed in ("02.4.0", "2.04.0", "2.4.00", "2.4.0+build", "2.4.0-beta.3", "2.4.0-rc.1"):
            with self.subTest(version=malformed), self.assertRaisesRegex(ValueError, "stable release version"):
                self.verify(malformed)

    def test_stable_release_asset_gate_rejects_all_prerelease_tags_before_inputs(self):
        for suffix in ("alpha.1", "beta.3", "rc.1"):
            with (
                self.subTest(suffix=suffix),
                patch("sys.argv", ["check_release.py", f"v2.4.0-{suffix}", "--stage-from", "fixture", "--assets", "unused", "--minisign-zip", "unused.zip"]),
                patch.object(gate, "inputs") as validate,
                patch.object(gate, "digest") as digest,
            ):
                with self.assertRaisesRegex(ValueError, "stable release tag"):
                    gate.main()
                validate.assert_not_called()
                digest.assert_not_called()

    def test_version_disagreement_fails_each_source(self):
        for file in ("tauri.conf.json", "package.json", "package-lock.json"):
            with self.subTest(file=file), self.assertRaisesRegex(ValueError, "expected exactly"):
                self.verify(js_change=lambda j: j[file].update(version="2.3.0"))
        with self.assertRaisesRegex(ValueError, "packages"):
            self.verify(js_change=lambda j: j["package-lock.json"]["packages"][""].update(version="2.3.0"))
        for file in ("Cargo.toml", "Cargo.lock"):
            with self.subTest(file=file), self.assertRaisesRegex(ValueError, "expected exactly"):
                self.verify(toml_change=lambda c: c.update({file: c[file].replace("2.4.0", "2.3.0")}))
        with self.assertRaisesRegex(ValueError, "Cargo.lock"):
            self.verify(toml_change=lambda c: c.update({"Cargo.lock": c["Cargo.lock"] * 2}))

    def test_current_source_channel_rejects_updater_policy_drift(self):
        def change_updater(js, key, value):
            js["tauri.conf.json"]["plugins"]["updater"][key] = value
        for field, value, message in (
            ("endpoints", ["https://example.invalid/fixture"], "wrong updater endpoint"),
            ("pubkey", base64.b64encode(b"wrong synthetic record").decode("ascii"), "public key differs"),
            ("requireSignedVersion", False, "requireSignedVersion"),
        ):
            for version, candidate in (("2.4.0", False), ("2.4.0-beta.3", True)):
                with self.subTest(field=field, version=version), self.assertRaisesRegex(ValueError, message):
                    self.verify(version, candidate=candidate, js_change=lambda j: change_updater(j, field, value))

    def test_release_and_windows_overlays_cannot_change_channel_or_updater(self):
        for overlay in ("tauri.windows.conf.json", "tauri.release.conf.json"):
            self.verify(overlays={overlay: {"bundle": {"createUpdaterArtifacts": True}}})
            for override in ({"version": "2.4.0"}, {"plugins": {"updater": {"requireSignedVersion": True}}}):
                with self.subTest(overlay=overlay, override=override), self.assertRaisesRegex(ValueError, "must not override"):
                    self.verify(overlays={overlay: override})

    def test_duplicated_metadata_keys_are_not_accepted(self):
        with patch.object(Path, "read_text", return_value='{"version":"2.4.0","version":"2.4.1"}'):
            with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
                gate.read_json(Path("fixture.json"))


if __name__ == "__main__":
    unittest.main()

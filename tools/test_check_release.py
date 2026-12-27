"""Offline release-input regression tests with synthetic metadata; no files or keys."""
import base64
import hashlib
import unittest
from pathlib import Path
from unittest.mock import patch

import check_release


MISSING = object()


class SignedVersionTests(unittest.TestCase):
    def validate(self, version, flag=MISSING, *, candidate=False):
        # Exercise the actual source validation entry point. No project configuration,
        # signing key, network, or installer is accessed by these tests.
        public_record = b"synthetic public record"
        updater = {
            "endpoints": [f"{check_release.RELEASES}/latest/download/latest.json"],
            "pubkey": base64.b64encode(public_record).decode("ascii"),
        }
        if flag is not MISSING:
            updater["requireSignedVersion"] = flag
        json_files = {
            "tauri.conf.json": {"version": version, "plugins": {"updater": updater}},
            "package.json": {"version": version},
            "package-lock.json": {"version": version, "packages": {"": {"version": version}}},
        }
        toml_files = {
            "Cargo.toml": f'[package]\nname = "flowmix"\nversion = "{version}"\n',
            "Cargo.lock": f'[[package]]\nname = "flowmix"\nversion = "{version}"\n',
        }
        with (
            patch.object(check_release, "read_json", side_effect=lambda path: json_files[path.name]),
            patch.object(Path, "read_text", lambda path, **kwargs: toml_files[path.name]),
            patch.object(Path, "is_file", return_value=False),
            patch.object(check_release, "KEY_SHA", hashlib.sha256(public_record).hexdigest()),
        ):
            self.assertEqual(check_release.inputs(Path("fixture"), version, candidate=candidate), public_record)

    def test_existing_releases_without_flag(self):
        for version in ("2.2.0", "2.3.0"):
            with self.subTest(version=version):
                self.validate(version)

    def test_current_dev_version_with_flag(self):
        self.validate("2.3.0", True)

    def test_future_releases_require_explicit_json_true(self):
        for version in ("2.4.0", "2.4.1", "2.5.0", "2.10.0", "3.0.0"):
            self.validate(version, True)
            for flag in (MISSING, False, None, 1, "true"):
                with self.subTest(version=version, flag=flag):
                    with self.assertRaisesRegex(ValueError, "requireSignedVersion"):
                        self.validate(version, flag)


    def test_internal_candidates_require_explicit_true_at_2_4(self):
        for version in ("2.4.0-alpha.1", "2.4.0-beta.1", "2.4.0-rc.12", "3.0.0-beta.2"):
            self.validate(version, True, candidate=True)
            for flag in (MISSING, False, None, 1, "true"):
                with self.subTest(version=version, flag=flag):
                    with self.assertRaisesRegex(ValueError, "requireSignedVersion"):
                        self.validate(version, flag, candidate=True)

    def test_prerelease_rejected_by_default_stable_validation(self):
        with self.assertRaisesRegex(ValueError, "stable release version"):
            self.validate("2.4.0-beta.1", True)

    def test_internal_candidate_names_are_strict(self):
        invalid = ("2.4.0", "02.4.0-beta.1", "2.04.0-beta.1", "2.4.00-beta.1",
                   "2.4.0-beta.0", "2.4.0-beta.01", "2.4.0-beta", "2.4.0-beta.1+foo",
                   "2.4.0-preview.1", "2.4.0-beta.x")
        for version in invalid:
            with self.subTest(version=version):
                with self.assertRaisesRegex(ValueError, "candidate version"):
                    check_release.version_core(version, candidate=True)

    def test_cli_candidate_path_never_handles_release_assets(self):
        for flag in ("--assets", "--stage-from", "--minisign-zip"):
            with self.subTest(flag=flag):
                with (patch("sys.argv", ["check_release.py", "v2.4.0-beta.1", "--candidate", flag, "unused"]),
                      patch.object(check_release, "inputs") as validate):
                    with self.assertRaisesRegex(ValueError, "source-only"):
                        check_release.main()
                    validate.assert_not_called()

    def test_cli_candidate_requires_explicit_mode_and_v_prefix(self):
        for args in (["v2.4.0-beta.1"], ["2.4.0-beta.1", "--candidate"],
                     ["v2.4.0", "--candidate"]):
            with self.subTest(args=args):
                with (patch("sys.argv", ["check_release.py", *args]),
                      patch.object(check_release, "inputs") as validate):
                    with self.assertRaises(ValueError):
                        check_release.main()
                    validate.assert_not_called()

    def test_cli_candidate_source_validation_only(self):
        with (patch("sys.argv", ["check_release.py", "v2.4.0-beta.1", "--candidate", "--root", "fixture"]),
              patch.object(check_release, "inputs") as validate,
              patch.object(check_release, "digest") as digest,
              patch("builtins.print")):
            check_release.main()
            validate.assert_called_once_with(Path("fixture"), "2.4.0-beta.1", candidate=True)
            digest.assert_not_called()


if __name__ == "__main__":
    unittest.main()

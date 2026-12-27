"""Stage and validate a manual prerelease package, never a stable updater release."""
import argparse
import json
import re
import shutil
import sys
from pathlib import Path

import check_release as stable

SCHEMA = "flowmix.manual-prerelease.v1"
MANIFEST = "CANDIDATE.json"
CHECKSUMS = "CANDIDATE-SHA256SUMS.txt"


def identity(tag, commit):
    stable.require(tag.startswith("v"), "candidate tag must start with v")
    version = tag[1:]
    stable.version_core(version, candidate=True)
    stable.require(re.fullmatch(r"[0-9a-f]{40}", commit), "expected exact lowercase 40-hex source commit")
    return version, f"FlowMix_{version}_x64-setup.exe"


def require_manual_overlay(root):
    overlay = stable.read_json(root / "tools" / "tauri.candidate.conf.json")
    stable.require(overlay == {"bundle": {"createUpdaterArtifacts": False}} and
                   overlay["bundle"]["createUpdaterArtifacts"] is False,
                   "candidate overlay must disable updater artifacts and do nothing else")


def files_exact(directory, allowed):
    stable.require(directory.is_dir() and not directory.is_symlink(), "invalid candidate directory")
    files = list(directory.iterdir())
    stable.require(all(p.is_file() and not p.is_symlink() for p in files) and
                   {p.name for p in files} == set(allowed), "wrong or extra candidate assets; updater assets forbidden")


def pe_header(path):
    stable.require(path.is_file() and not path.is_symlink(), "missing candidate executable")
    with path.open("rb") as f:
        stable.require(f.read(2) == b"MZ", "candidate executable has no Windows PE header")


def receipt(tag, commit, installer, app_sha):
    stable.require(re.fullmatch(r"[0-9a-f]{64}", app_sha), "invalid app executable digest")
    return {
        "schema": SCHEMA,
        "tag": tag,
        "source_commit": commit,
        "distribution": "manual-prerelease-only",
        "updater_artifacts": False,
        "installer": {"file": installer.name, "sha256": stable.digest(installer), "bytes": installer.stat().st_size},
        "application": {"file_version": tag[1:], "sha256": app_sha},
    }


def stage(tag, commit, source, output, app_exe, app_version):
    version, name = identity(tag, commit)
    stable.require(app_version == version, "application version does not match candidate tag")
    files_exact(source, {name})
    pe_header(source / name)
    pe_header(app_exe)
    app_sha = stable.digest(app_exe)
    output.mkdir()  # new directory only, never merge/overwrite assets
    installer = output / name
    shutil.copyfile(source / name, installer)
    doc = receipt(tag, commit, installer, app_sha)
    (output / MANIFEST).write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    (output / CHECKSUMS).write_text(f"{doc['installer']['sha256']}  {name}\n", encoding="ascii")


def verify(tag, commit, assets):
    _, name = identity(tag, commit)
    files_exact(assets, {name, MANIFEST, CHECKSUMS})
    installer = assets / name
    pe_header(installer)
    doc = stable.read_json(assets / MANIFEST)
    expected = receipt(tag, commit, installer, doc["application"]["sha256"])
    stable.require(doc == expected and doc["updater_artifacts"] is False and
                   type(doc["installer"]["bytes"]) is int,
                   "candidate receipt differs from expected tag, commit or assets")
    stable.require((assets / CHECKSUMS).read_text(encoding="ascii").splitlines() ==
                   [f"{expected['installer']['sha256']}  {name}"], "candidate installer checksum mismatch")
    return expected


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("tag")
    p.add_argument("--commit", required=True, help="exact reviewed checkout commit")
    p.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    p.add_argument("--assets", type=Path, required=True)
    p.add_argument("--stage-from", type=Path, help="fresh NSIS bundle directory, without updater files")
    p.add_argument("--app-exe", type=Path, help="actual bundled application executable")
    p.add_argument("--app-version", help="application FileVersion/ProductVersion verified by caller")
    a = p.parse_args()
    version, name = identity(a.tag, a.commit)
    stable.require(bool(a.stage_from) == bool(a.app_exe) == bool(a.app_version),
                   "staging requires stage-from, app-exe and verified app-version together")
    stable.inputs(a.root, version, candidate=True)
    require_manual_overlay(a.root)
    if a.stage_from:
        stage(a.tag, a.commit, a.stage_from, a.assets, a.app_exe, a.app_version)
    verify(a.tag, a.commit, a.assets)
    print(f"{a.tag}: manual prerelease only, {name}, exact candidate receipt and checksum OK")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError) as exc:
        sys.exit(f"Candidate validation failed: {exc}")

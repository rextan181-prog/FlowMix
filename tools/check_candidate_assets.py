"""Stage/verify manual candidate assets; never a stable updater release."""
import argparse
import hashlib
import json
import re
import shutil
import struct
import sys
from pathlib import Path

import check_release as stable

SCHEMA = "flowmix.manual-prerelease.v3"
MANIFEST = "CANDIDATE.json"
CHECKSUMS = "CANDIDATE-SHA256SUMS.txt"
FEATURES = ["tauri/custom-protocol", "recovery-v2-native", "local-control-v1", "midi-surface-v2"]
CLI_NAME = "flowmixctl.exe"
# Locked tauri-utils 2.11.1 platform.rs documents build-time bundle type patching.
# NSIS packaging temporarily changes this unique marker then restores the raw executable.
TAURI_RAW_MARKER = b"__TAURI_BUNDLE_TYPE_VAR_UNK"
TAURI_NSIS_MARKER = b"__TAURI_BUNDLE_TYPE_VAR_NSS"
CLI_SIDECAR = "binaries/flowmixctl"
CLI_TRIPLE_FILE = "flowmixctl-x86_64-pc-windows-msvc.exe"
OVERLAY = {"bundle": {"createUpdaterArtifacts": False, "externalBin": [CLI_SIDECAR]}}


def identity(tag, commit):
    stable.require(tag.startswith("v"), "candidate tag must start with v")
    version = tag[1:]
    stable.version_core(version, candidate=True)
    stable.require(re.fullmatch(r"[0-9a-f]{40}", commit), "expected exact lowercase 40-hex source commit")
    return version, f"FlowMix_{version}_x64-setup.exe"


def require_manual_overlay(root):
    overlay = stable.read_json(root / "tools" / "tauri.candidate.conf.json")
    stable.require(overlay == OVERLAY and overlay["bundle"]["createUpdaterArtifacts"] is False,
                   "candidate overlay must disable updater artifacts and include only the CLI sidecar")


def files_exact(directory, allowed):
    stable.require(directory.is_dir() and not directory.is_symlink() and not directory.is_junction(),
                   "invalid candidate directory")
    files = list(directory.iterdir())
    stable.require(all(f.is_file() and not f.is_symlink() for f in files) and
                   {f.name for f in files} == set(allowed), "wrong or extra candidate assets; updater assets forbidden")


def pe_header(path, *, x64=False):
    stable.require(path.is_file() and not path.is_symlink(), "missing candidate executable")
    with path.open("rb") as f:
        dos = f.read(64)
        stable.require(len(dos) == 64 and dos[:2] == b"MZ", "candidate executable has no Windows PE header")
        offset = struct.unpack_from("<I", dos, 60)[0]
        stable.require(64 <= offset <= path.stat().st_size - 26, "invalid PE header offset")
        f.seek(offset)
        pe = f.read(26)
    stable.require(pe[:4] == b"PE\0\0", "invalid Windows PE signature")
    if x64:
        stable.require(struct.unpack_from("<H", pe, 4)[0] == 0x8664 and
                       struct.unpack_from("<H", pe, 24)[0] == 0x20B,
                       "candidate app/CLI must be x64 PE32+")


def require_cli_no_redistributable(path):
    """Reject VC++ Redistributable DLL imports in the installed CLI.
    OS-provided Windows/API-set imports are allowed. Fail closed on malformed
    import tables or delay imports, which this standalone locked CLI does not use.
    """
    pe_header(path, x64=True)
    data = path.read_bytes()
    pe = struct.unpack_from("<I", data, 60)[0]
    sections = struct.unpack_from("<H", data, pe + 6)[0]
    opt_size = struct.unpack_from("<H", data, pe + 20)[0]
    opt = pe + 24
    sec = opt + opt_size
    stable.require(opt_size >= 240 and 0 < sections <= 96 and sec + sections * 40 <= len(data),
                   "invalid CLI PE optional header/sections")
    n_dirs = struct.unpack_from("<I", data, opt + 108)[0]
    stable.require(n_dirs >= 14, "missing CLI PE data directories")
    imp_rva, imp_size = struct.unpack_from("<II", data, opt + 120)
    delay_rva, delay_size = struct.unpack_from("<II", data, opt + 112 + 13 * 8)
    stable.require(delay_rva == 0 and delay_size == 0, "CLI delay imports are unsupported")
    table = []
    for i in range(sections):
        _, virtual_size, rva, raw_size, file_offset = struct.unpack_from("<8sIIII", data, sec + i * 40)
        stable.require(file_offset + raw_size <= len(data), "invalid CLI PE section range")
        table.append((rva, min(virtual_size or raw_size, raw_size), file_offset))

    def resolve(rva, count):
        matches = [file_offset + rva - start for start, size, file_offset in table
                   if start <= rva and rva + count <= start + size]
        stable.require(len(matches) == 1, "invalid or overlapping CLI import RVA")
        return matches[0]

    stable.require(imp_rva and 20 <= imp_size <= 20 * 1024, "invalid CLI import directory")
    start = resolve(imp_rva, imp_size)
    dlls = []
    terminated = False
    for pos in range(start, start + imp_size - 19, 20):
        entry = struct.unpack_from("<IIIII", data, pos)
        if not any(entry):
            terminated = True
            break
        name_pos = resolve(entry[3], 1)
        end = data.find(b"\0", name_pos, min(name_pos + 256, len(data)))
        stable.require(end > name_pos, "invalid CLI import name")
        resolve(entry[3], end - name_pos + 1)
        name = data[name_pos:end].decode("ascii").lower()
        stable.require(re.fullmatch(r"[a-z0-9._-]+\.dll", name), "invalid CLI import DLL name")
        dlls.append(name)
        stable.require(not re.match(r"^(?:vcruntime|msvcp|msvcr|concrt|vcomp|ucrtbased)", name),
                       f"CLI requires unbundled VC++ Redistributable DLL: {name}")
    stable.require(terminated and dlls, "unterminated/empty CLI import directory")
    return dlls


def cli_sidecar(root):
    return root / "src-tauri" / "binaries" / CLI_TRIPLE_FILE


def stage_cli(root, cli):
    require_manual_overlay(root)
    stable.require(cli.name == CLI_NAME, "expected built flowmixctl.exe")
    require_cli_no_redistributable(cli)
    dest = cli_sidecar(root)
    parent = dest.parent
    parent.mkdir(exist_ok=True)
    stable.require(parent.is_dir() and not parent.is_symlink() and not parent.is_junction(),
                   "invalid generated CLI sidecar directory")
    stable.require(not dest.exists() and not dest.is_symlink(), "CLI sidecar already exists; use fresh staging")
    with cli.open("rb") as source, dest.open("xb") as output:
        shutil.copyfileobj(source, output)
    stable.require(stable.digest(cli) == stable.digest(dest), "CLI sidecar copy differs from built executable")
    return dest


def nsis_contract(root, script, app, cli, version):
    """Verify the generated recipe's exact main/sidecar inclusion and uninstall path.
    This is recipe evidence, NOT extraction/installation or payload attestation.
    """
    side = cli_sidecar(root)
    require_cli_no_redistributable(side)
    expected = stable.digest(cli)
    stable.require(stable.digest(side) == expected, "CLI sidecar differs from built executable")
    text = script.read_text(encoding="utf-8-sig")
    versions = re.findall(r'^!define VERSION\s+"([^"\r\n]+)"\s*$', text, re.M)
    stable.require(versions == [version], "NSIS recipe version differs")
    definitions = re.findall(r'^!define MAINBINARYSRCPATH\s+"([^"\r\n]+)"\s*$', text, re.M)
    stable.require(len(definitions) == 1 and Path(definitions[0]).resolve(strict=True) == app.resolve(strict=True),
                   "NSIS main executable source differs")
    stable.require(len(re.findall(r'^\s*File\s+"\$\{MAINBINARYSRCPATH\}"\s*$', text, re.M)) == 1,
                   "NSIS main executable inclusion missing/ambiguous")
    # The locked Tauri template emits one File /a "/oname=..." statement under this section.
    copies = re.findall(r'^\s*File\s+/a\s+"/oname=flowmixctl\.exe"\s+"([^"\r\n]+)"\s*$', text, re.M)
    stable.require(len(copies) == 1, "NSIS CLI inclusion missing/ambiguous")
    source = Path(copies[0]).resolve(strict=True)
    stable.require(source in {side.resolve(strict=True), cli.resolve(strict=True)},
                   "NSIS CLI source outside approved build/sidecar")
    stable.require(stable.digest(source) == expected, "NSIS CLI source hash differs")
    stable.require(len(re.findall(r'^\s*Delete\s+"\$INSTDIR\\flowmixctl\.exe"\s*$', text, re.M)) == 1,
                   "NSIS CLI uninstall path missing/ambiguous")
    return stable.digest(script)


def expected_nsis_app(app):
    """Predict the installed NSIS application digest from the locked bundler's
    single documented metadata replacement; never write or patch the executable.
    Missing/duplicated marker is an unsupported bundler state, not a bypass.
    Actual installer execution and digest comparison remain mandatory.
    """
    raw = app.read_bytes()
    stable.require(raw.count(TAURI_RAW_MARKER) == 1, "expected exactly one raw Tauri bundle type marker")
    patched = raw.replace(TAURI_RAW_MARKER, TAURI_NSIS_MARKER, 1)
    return hashlib.sha256(raw).hexdigest(), hashlib.sha256(patched).hexdigest(), len(raw)


def receipt(tag, commit, installer, app_sha, compiled_sha, app_bytes, cli_sha, cli_bytes, nsis_sha):
    for value in (app_sha, compiled_sha, cli_sha, nsis_sha):
        stable.require(isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value), "invalid candidate digest")
    stable.require(type(app_bytes) is int and app_bytes > 0 and app_sha != compiled_sha, "invalid application size or NSIS patched digest")
    stable.require(type(cli_bytes) is int and cli_bytes > 0, "invalid CLI size")
    return {
        "schema": SCHEMA,
        "tag": tag,
        "source_commit": commit,
        "distribution": "manual-prerelease-only",
        "updater_artifacts": False,
        "features": FEATURES,
        "installer": {"file": installer.name, "sha256": stable.digest(installer), "bytes": installer.stat().st_size},
        "application": {"file": "flowmix.exe", "file_version": tag[1:], "sha256": app_sha,
                        "compiled_sha256": compiled_sha, "bytes": app_bytes,
                        "expected_nsis_marker_patch": "UNK->NSS"},
        "cli": {"file": CLI_NAME, "sha256": cli_sha, "bytes": cli_bytes, "bundled": True},
        "nsis_recipe_sha256": nsis_sha,
    }


def stage(tag, commit, source, output, app_exe, app_version, cli_exe, root, nsis_script):
    version, name = identity(tag, commit)
    stable.require(app_version == version, "application version does not match candidate tag")
    files_exact(source, {name})
    pe_header(source / name)
    pe_header(app_exe, x64=True)
    stable.require(cli_exe.name == CLI_NAME, "expected built flowmixctl.exe")
    require_cli_no_redistributable(cli_exe)
    script_sha = nsis_contract(root, nsis_script, app_exe, cli_exe, version)
    compiled_sha, app_sha, app_bytes = expected_nsis_app(app_exe)
    cli_sha = stable.digest(cli_exe)
    output.mkdir()  # fresh directory only
    installer = output / name
    shutil.copyfile(source / name, installer)
    doc = receipt(tag, commit, installer, app_sha, compiled_sha, app_bytes, cli_sha, cli_exe.stat().st_size, script_sha)
    (output / MANIFEST).write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    (output / CHECKSUMS).write_text(f"{doc['installer']['sha256']}  {name}\n", encoding="ascii")


def verify(tag, commit, assets):
    _, name = identity(tag, commit)
    files_exact(assets, {name, MANIFEST, CHECKSUMS})
    installer = assets / name
    pe_header(installer)
    doc = stable.read_json(assets / MANIFEST)
    stable.require(isinstance(doc, dict) and isinstance(doc.get("application"), dict) and
                   isinstance(doc.get("cli"), dict), "candidate receipt differs from expected tag, commit or assets")
    app, cli = doc["application"], doc["cli"]
    expected = receipt(tag, commit, installer, app.get("sha256"), app.get("compiled_sha256"), app.get("bytes"), cli.get("sha256"),
                       cli.get("bytes"), doc.get("nsis_recipe_sha256"))
    stable.require(doc == expected and doc["updater_artifacts"] is False and
                   cli["bundled"] is True and type(doc["installer"]["bytes"]) is int,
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
    p.add_argument("--app-exe", type=Path, help="raw compiled application executable (before/after temporary NSIS marker patch)")
    p.add_argument("--app-version", help="application FileVersion/ProductVersion verified by caller")
    p.add_argument("--cli-exe", type=Path, help="exact built CLI executable")
    p.add_argument("--nsis-script", type=Path, help="generated Tauri NSIS installer recipe")
    a = p.parse_args()
    version, name = identity(a.tag, a.commit)
    flags = [bool(x) for x in (a.stage_from, a.app_exe, a.app_version, a.cli_exe, a.nsis_script)]
    stable.require(all(flags) or not any(flags), "staging requires stage-from, app-exe, app-version, cli-exe and nsis-script")
    stable.inputs(a.root, version, candidate=True)
    require_manual_overlay(a.root)
    if a.stage_from:
        stage(a.tag, a.commit, a.stage_from, a.assets, a.app_exe, a.app_version, a.cli_exe, a.root, a.nsis_script)
    verify(a.tag, a.commit, a.assets)
    print(f"{a.tag}: manual prerelease only, {name}, exact candidate receipt and checksum OK")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError) as exc:
        sys.exit(f"Candidate validation failed: {exc}")

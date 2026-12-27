"""Check stable release inputs/assets or internal candidate source inputs (Windows, Python 3.11+)."""
import argparse
import base64
import hashlib
import json
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from datetime import datetime, timezone
from pathlib import Path

RELEASES = "https://github.com/rextan181-prog/FlowMix/releases"
PLATFORM = "windows-x86_64"
# SHA-256 of the entire decoded public record in src-tauri/tauri.conf.json at v2.2.0
# (fde1b9b43c74034af41fe7779f3aded2a7de02a1). Never load a key from the user profile.
KEY_SHA = "97461c8228a3debaa51e1fc89460c796e6247cbd945473275fa1f1d49f24af07"
# Official jedisct1/minisign 2.0.1 win64 release asset digest (not a package-manager shim).
ZIP_SHA = "c96dba875b7b8ad9c0e5f1341182ee1854f03f8b0315dfd7faa39a9770297bf9"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read_json(path):
    def unique(pairs):
        obj = dict(pairs)
        require(len(obj) == len(pairs), f"duplicate JSON key in {path.name}")
        return obj
    return json.loads(path.read_text(encoding="utf-8-sig"), object_pairs_hook=unique)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


# Internal prerelease names are deliberately narrower than arbitrary SemVer.
# The path cannot stage updater assets or publish Latest.
VERSION_CORE = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"
STABLE_VERSION = re.compile(VERSION_CORE)
CANDIDATE_VERSION = re.compile(rf"({VERSION_CORE})-(?:alpha|beta|rc)\.[1-9][0-9]*")


def version_core(version, *, candidate=False):
    if candidate:
        match = CANDIDATE_VERSION.fullmatch(version)
        require(match, "not an internal alpha/beta/rc candidate version")
        core = match.group(1)
    else:
        require(STABLE_VERSION.fullmatch(version), "not a stable release version")
        core = version
    return tuple(map(int, core.split(".")))


def inputs(root, version, *, candidate=False):
    core = version_core(version, candidate=candidate)
    tauri = root / "src-tauri"
    cfg = read_json(tauri / "tauri.conf.json")
    updater = cfg["plugins"]["updater"]
    for name in ("tauri.windows.conf.json", "tauri.release.conf.json"):
        if (tauri / name).is_file():
            overlay = read_json(tauri / name)
            require("version" not in overlay and "updater" not in overlay.get("plugins", {}),
                    f"{name} must not override release version or updater configuration")
    cargo = tomllib.loads((tauri / "Cargo.toml").read_text(encoding="utf-8"))["package"]
    crates = tomllib.loads((tauri / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    local = [c["version"] for c in crates if c["name"] == cargo["name"] and "source" not in c]
    npm = read_json(root / "package-lock.json")
    for label, versions in {
        "tauri.conf.json": [cfg["version"]], "Cargo.toml": [cargo["version"]], "Cargo.lock": local,
        "package.json": [read_json(root / "package.json")["version"]],
        "package-lock.json": [npm["version"]], "package-lock.json packages['']": [npm["packages"][""]["version"]],
    }.items():
        require(versions == [version], f"{label}: expected exactly {version}, got {versions}")
    require(updater["endpoints"] == [f"{RELEASES}/latest/download/latest.json"], "wrong updater endpoint")
    # The released 2.2/2.3 source trees predate this mandatory config flag.
    # New releases must require version metadata authenticated by the updater signature.
    if core >= (2, 4, 0):
        require(updater.get("requireSignedVersion") is True, "updater requireSignedVersion must be true from v2.4.0")
    key = base64.b64decode(updater["pubkey"], validate=True)
    require(hashlib.sha256(key).hexdigest() == KEY_SHA, "updater public key differs from v2.2.0")
    return key


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("tag")
    p.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1], help="release source tree")
    p.add_argument("--candidate", action="store_true", help="internal alpha/beta/rc source-only validation; never handles release assets")
    p.add_argument("--assets", type=Path, help="directory with the four final release files")
    p.add_argument("--stage-from", type=Path, help="NSIS bundle to collect into a NEW --assets directory")
    p.add_argument("--minisign-zip", type=Path, help="official minisign-2.0.1-win64.zip, hash-pinned")
    a = p.parse_args()
    version = a.tag[1:]
    if a.candidate:
        require(a.tag.startswith("v") and CANDIDATE_VERSION.fullmatch(version),
                "not an internal alpha/beta/rc candidate tag")
        require(not (a.assets or a.stage_from or a.minisign_zip),
                "internal candidate: source-only; release asset arguments are forbidden")
        inputs(a.root, version, candidate=True)
        print(f"{a.tag}: INTERNAL candidate source versions, updater endpoint, signed-version policy and v2.2.0 public key OK; not release assets")
        return
    require(a.tag.startswith("v") and STABLE_VERSION.fullmatch(version), "not a stable release tag")
    key = inputs(a.root, version)
    require(bool(a.assets) == bool(a.minisign_zip) and (not a.stage_from or a.assets),
            "--assets and --minisign-zip must be used together")
    if not a.assets:
        print(f"{a.tag}: source versions, updater endpoint, signed-version policy and v2.2.0 public key OK")
        return
    name = f"FlowMix_{version}_x64-setup.exe"
    sig_name = name + ".sig"
    exe, sig, manifest, sums = [a.assets / n for n in (name, sig_name, "latest.json", "SHA256SUMS.txt")]
    url = f"{RELEASES}/download/{a.tag}/{name}"
    if a.stage_from:
        candidates = {f.name for f in a.stage_from.iterdir() if f.suffix.lower() in {".exe", ".sig"}}
        require(candidates == {name, sig_name}, f"unexpected installer/signature names: {sorted(candidates)}")
        a.assets.mkdir()  # never mix fresh output with stale assets
        for f in (exe, sig):
            shutil.copyfile(a.stage_from / f.name, f)
        notes = a.root / "docs" / "releases" / f"{version}.md"
        doc = {"version": version, "notes": notes.read_text(encoding="utf-8-sig") if notes.is_file() else f"{RELEASES}/tag/{a.tag}",
               "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
               "platforms": {PLATFORM: {"signature": sig.read_text(encoding="ascii").strip(), "url": url}}}
        manifest.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        sums.write_text(f"{digest(exe)}  {name}\n", encoding="ascii")

    files = list(a.assets.iterdir())
    require(all(f.is_file() and not f.is_symlink() for f in files) and
            {f.name for f in files} == {name, sig_name, manifest.name, sums.name}, "wrong or extra staged assets")
    doc = read_json(manifest)
    require(doc["version"] == version and set(doc["platforms"]) == {PLATFORM}, "wrong version/platform in latest.json")
    require(isinstance(doc["notes"], str) and datetime.fromisoformat(doc["pub_date"]).tzinfo is not None, "invalid notes/pub_date")
    platform = doc["platforms"][PLATFORM]
    require(platform["url"] == url, "wrong final installer URL")
    signature = sig.read_text(encoding="ascii").strip()
    require(platform["signature"] == signature, "latest.json signature differs from .sig")
    require(sums.read_text(encoding="ascii").splitlines() == [f"{digest(exe)}  {name}"], "SHA256SUMS mismatch")
    require(digest(a.minisign_zip) == ZIP_SHA, "unrecognized minisign archive")
    with tempfile.TemporaryDirectory(dir=a.assets.resolve().parent) as scratch:
        tmp = Path(scratch)
        cli, pub, detached = tmp / "minisign.exe", tmp / "verify.pub", tmp / "update.minisig"
        with zipfile.ZipFile(a.minisign_zip) as archive:
            cli.write_bytes(archive.read("minisign-win64/x86_64/minisign.exe"))
        pub.write_bytes(key)
        record = base64.b64decode(signature, validate=True)
        detached.write_bytes(record)
        subprocess.run([str(cli), "-V", "-m", str(exe.resolve()), "-p", str(pub), "-x", str(detached)], check=True)
        # Native verification authenticates the trusted comment as well as the installer.
        fields = record.decode("utf-8").splitlines()[2].removeprefix("trusted comment: ").split("\t")
        require([v for v in fields if v.startswith("file:")] == [f"file:{name}"] and
                [v for v in fields if v.startswith("version:")] == [f"version:{version}"], "signed file/version mismatch")
    print(f"{a.tag}: final assets, SHA-256, manifest and Tauri signature OK")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError, IndexError, subprocess.SubprocessError, zipfile.BadZipFile) as exc:
        sys.exit(f"Release validation failed: {exc}")

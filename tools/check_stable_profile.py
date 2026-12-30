"""Stable 2.5 source/bundle evidence gate. Pre-acceptance only; never tags or publishes.
The existing stable updater validator still verifies the actual four signed bytes.
This separate receipt is not a public release asset, cannot authorize publication,
and must be attested and matched after real isolated installation.
"""
import argparse
import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

import check_release as stable
import check_candidate_assets as candidate
import check_nsis_rendered_guards as rendered_guards

SCHEMA = "flowmix.stable-preacceptance.v1"
PLANNED_TAG = "v2.5.0"
STAGE_BRANCH = "review/flowmix-2.5.0-stable-stage"
REVIEWED_BASE = "3297dfe4a9d388a737b30ffd504b05c91cd1cce2"
RECEIPT = "STABLE_BUILD_RECEIPT.json"
FEATURES = tuple(candidate.FEATURES)
RELEASE_OVERLAY = {"bundle": {"createUpdaterArtifacts": True, "externalBin": [candidate.CLI_SIDECAR]}}
AUTH_STATUSES = {"NotSigned", "Valid"}  # bad/unavailable Windows signature readback blocks staging


def identity(tag, commit=None):
    stable.require(tag == PLANNED_TAG, "only the proposed stable v2.5.0 profile is supported here")
    version = tag[1:]
    stable.version_core(version)
    if commit is not None:
        stable.require(re.fullmatch(r"[0-9a-f]{40}", commit) is not None, "expected exact lowercase 40-hex source commit")
    return version, f"FlowMix_{version}_x64-setup.exe"


def required_files(tag):
    _, name = identity(tag)
    return (name, name + ".sig", "latest.json", "SHA256SUMS.txt")


def require_release_overlay(root):
    o = stable.read_json(root / "src-tauri" / "tauri.release.conf.json")
    stable.require(o == RELEASE_OVERLAY and o["bundle"]["createUpdaterArtifacts"] is True,
                   "stable overlay must enable updater artifacts and include exactly the approved CLI sidecar")


def require_source(root, tag):
    version, _ = identity(tag)
    stable.inputs(root, version)
    require_release_overlay(root)
    # Preserve the independently reviewed manual beta boundary. This does not activate that workflow.
    candidate.require_manual_overlay(root)


def stage_cli(root, cli, tag=PLANNED_TAG):
    # The manual candidate stage entry point is not widened to accept stable output.
    require_source(root, tag)
    stable.require(cli.name == candidate.CLI_NAME, "expected built flowmixctl.exe")
    candidate.require_cli_no_redistributable(cli)
    dest = candidate.cli_sidecar(root)
    parent = dest.parent
    parent.mkdir(exist_ok=True)
    stable.require(parent.is_dir() and not parent.is_symlink() and not parent.is_junction(),
                   "invalid generated CLI sidecar directory")
    stable.require(not dest.exists() and not dest.is_symlink(), "CLI sidecar already exists; use fresh staging")
    with cli.open("rb") as source, dest.open("xb") as output:
        shutil.copyfileobj(source, output)
    stable.require(stable.digest(cli) == stable.digest(dest), "CLI sidecar copy differs from built executable")
    return dest


def verify_release_assets(root, tag, assets, minisign_zip):
    # Do NOT replace or bypass the official stable signature/manifest/SHA check. It requires the
    # hash-pinned official verifier and validates the signed file and version against the pinned key.
    candidate.files_exact(assets, required_files(tag))
    subprocess.run([sys.executable, "-B", str(root / "tools" / "check_release.py"), tag, "--root", str(root),
                    "--assets", str(assets), "--minisign-zip", str(minisign_zip)], check=True)


def valid_hash(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def file_record(path):
    stable.require(path.is_file() and not path.is_symlink(), "missing regular file")
    return {"sha256": stable.digest(path), "bytes": path.stat().st_size}


def inspect_embedding(report_path, app):
    # This report must itself come from verify_fusion_embed.cjs on the exact built binary,
    # after its full byte-level resource and Cargo fingerprint checks. Preserve the report in
    # the signed-stage evidence artifact. Here check its identity; it is not native execution.
    report = stable.read_json(report_path)
    stable.require(report.get("sha256") == stable.digest(app) and
                   type(report.get("bytes")) is int and report["bytes"] == app.stat().st_size,
                   "embedding report does not match built application")
    flags = report.get("features")
    stable.require(isinstance(flags, list) and all(isinstance(x, str) for x in flags) and
                   len(flags) == len(FEATURES[1:]) and set(flags) == set(FEATURES[1:]),
                   "host feature set differs from reviewed candidate profile")
    tauri = report.get("tauri")
    stable.require(isinstance(tauri, list) and "custom-protocol" in tauri and "compression" in tauri,
                   "missing exact embedded Tauri profile")
    stable.require(report.get("frontendDist") == "../dist", "wrong embedded frontend directory")
    resources = report.get("resources")
    stable.require(isinstance(resources, list) and bool(resources), "missing verified UI resources")
    routes = set()
    for r in resources:
        stable.require(isinstance(r, dict) and isinstance(r.get("route"), str) and r["route"].startswith("/")
                       and r["route"] not in routes and valid_hash(r.get("sha256"))
                       and type(r.get("length")) is int and r["length"] > 0,
                       "malformed embedded resource evidence")
        routes.add(r["route"])
    stable.require("/index.html" in routes, "missing embedded index")
    return {"sha256": stable.digest(report_path), "resources": len(resources)}


def make_receipt(root, tag, commit, branch, assets, minisign_zip, app, cli, nsis_script, embedding_report,
                 app_file_version, app_product_version, setup_file_version, setup_product_version,
                 app_authenticode, setup_authenticode, output):
    version, name = identity(tag, commit)
    stable.require(branch == STAGE_BRANCH, "wrong or missing approved staging branch")
    require_source(root, tag)
    stable.require([app_file_version, app_product_version, setup_file_version, setup_product_version] == [version] * 4,
                   "actual Windows FileVersion/ProductVersion differ from stable tag")
    stable.require(app_authenticode in AUTH_STATUSES and setup_authenticode in AUTH_STATUSES,
                   "Windows Authenticode readback is neither NotSigned nor Valid")
    stable.require(app.name == "flowmix.exe" and cli.name == candidate.CLI_NAME,
                   "wrong built app/CLI executable names")
    verify_release_assets(root, tag, assets, minisign_zip)
    candidate.pe_header(assets / name)
    candidate.pe_header(app, x64=True)
    candidate.require_cli_no_redistributable(cli)
    recipe_hash = candidate.nsis_contract(root, nsis_script, app, cli, version)
    # The exact staged recipe must also retain the reviewed fail-closed installer guards.
    rendered_guards.check(nsis_script.read_text(encoding="utf-8-sig"))
    stable.require(stable.digest(nsis_script) == recipe_hash, "NSIS recipe changed during validation")
    compiled_sha, installed_sha, app_bytes = candidate.expected_nsis_app(app)
    embed = inspect_embedding(embedding_report, app)
    doc = {
        "schema": SCHEMA, "tag": tag, "source_commit": commit, "staging_branch": branch, "reviewed_beta_base": REVIEWED_BASE,
        "distribution": "signed-staging-only", "updater_signature_verified": True,
        "updater_key_record_sha256": stable.KEY_SHA, "features": list(FEATURES),
        "native_acceptance": False, "publication_authorized": False,
        "public_assets": {n: file_record(assets / n) for n in required_files(tag)},
        "application": {"file": "flowmix.exe", "file_version": version, "product_version": version,
                        "compiled_sha256": compiled_sha, "expected_installed_sha256": installed_sha,
                        "bytes": app_bytes, "expected_nsis_marker_patch": "UNK->NSS",
                        "authenticode_status": app_authenticode},
        "installer": {"file": name, "file_version": version, "product_version": version,
                      "authenticode_status": setup_authenticode},
        "cli": {"file": candidate.CLI_NAME, "bundled": True, **file_record(cli)},
        "nsis_recipe_sha256": recipe_hash, "embedding_report": embed,
    }
    # Keep evidence outside the public directory: the existing four-asset gate remains exact.
    stable.require(output.name == RECEIPT and output.parent.resolve() != assets.resolve()
                   and assets.resolve() not in output.resolve().parents and not output.exists()
                   and not output.is_symlink() and output.parent.is_dir() and not output.parent.is_symlink()
                   and not output.parent.is_junction(),
                   "receipt must be new separate evidence, not a public asset")
    with output.open("x", encoding="utf-8") as f:
        f.write(json.dumps(doc, ensure_ascii=False, indent=2) + "\n")
    return doc


def verify_receipt(root, tag, commit, branch, assets, minisign_zip, receipt_path, embedding_report):
    version, name = identity(tag, commit)
    stable.require(branch == STAGE_BRANCH, "wrong or missing approved staging branch")
    require_source(root, tag)
    verify_release_assets(root, tag, assets, minisign_zip)
    doc = stable.read_json(receipt_path)
    exact_keys = {"schema","tag","source_commit","staging_branch","reviewed_beta_base","distribution","updater_signature_verified",
                  "updater_key_record_sha256","features","native_acceptance","publication_authorized",
                  "public_assets","application","installer","cli","nsis_recipe_sha256","embedding_report"}
    stable.require(set(doc) == exact_keys and doc["schema"] == SCHEMA and doc["tag"] == tag
                   and doc["source_commit"] == commit and doc["staging_branch"] == branch and doc["reviewed_beta_base"] == REVIEWED_BASE
                   and doc["distribution"] == "signed-staging-only" and
                   doc["updater_signature_verified"] is True and doc["updater_key_record_sha256"] == stable.KEY_SHA
                   and doc["features"] == list(FEATURES) and doc["native_acceptance"] is False
                   and doc["publication_authorized"] is False, "receipt identity, channel or approval mismatch")
    stable.require(isinstance(doc["public_assets"], dict) and all(isinstance(v, dict) and type(v.get("bytes")) is int and valid_hash(v.get("sha256")) for v in doc["public_assets"].values()) and doc["public_assets"] == {n: file_record(assets / n) for n in required_files(tag)},
                   "receipt asset bytes/hash mismatch")
    app, cli, inst = doc["application"], doc["cli"], doc["installer"]
    stable.require(set(app) == {"file","file_version","product_version","compiled_sha256","expected_installed_sha256","bytes","expected_nsis_marker_patch","authenticode_status"}
                   and app["file"] == "flowmix.exe" and app["file_version"] == app["product_version"] == version
                   and valid_hash(app["compiled_sha256"]) and valid_hash(app["expected_installed_sha256"])
                   and app["compiled_sha256"] != app["expected_installed_sha256"] and type(app["bytes"]) is int and app["bytes"] > 0
                   and app["expected_nsis_marker_patch"] == "UNK->NSS" and app["authenticode_status"] in AUTH_STATUSES,
                   "application receipt mismatch")
    stable.require(set(cli) == {"file","bundled","sha256","bytes"} and cli["file"] == candidate.CLI_NAME
                   and cli["bundled"] is True and valid_hash(cli["sha256"]) and type(cli["bytes"]) is int and cli["bytes"] > 0,
                   "CLI receipt mismatch")
    stable.require(set(inst) == {"file","file_version","product_version","authenticode_status"}
                   and inst["file"] == name and inst["file_version"] == inst["product_version"] == version
                   and inst["authenticode_status"] in AUTH_STATUSES and valid_hash(doc["nsis_recipe_sha256"]),
                   "installer/recipe receipt mismatch")
    report = stable.read_json(embedding_report)
    stable.require(doc["embedding_report"] == {"sha256": stable.digest(embedding_report),
                   "resources": len(report["resources"])} and
                   report["sha256"] == app["compiled_sha256"] and report["bytes"] == app["bytes"] and
                   set(report["features"]) == set(FEATURES[1:]) and len(report["features"]) == len(FEATURES[1:]),
                   "embedding report/receipt mismatch")
    return doc


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    p.add_argument("--tag", default=PLANNED_TAG)
    sub = p.add_subparsers(dest="mode", required=True)
    sub.add_parser("source")
    q = sub.add_parser("stage-cli")
    q.add_argument("--cli-exe", type=Path, required=True)
    for mode in ("receipt","verify"):
        q = sub.add_parser(mode)
        q.add_argument("--commit", required=True)
        q.add_argument("--branch", required=True)
        for flag in ("assets","minisign-zip","embedding-report","receipt"):
            q.add_argument("--"+flag, type=Path, required=True)
        if mode == "receipt":
            for flag in ("app-exe","cli-exe","nsis-script"):
                q.add_argument("--"+flag, type=Path, required=True)
            for flag in ("app-file-version","app-product-version","setup-file-version","setup-product-version","app-authenticode","setup-authenticode"):
                q.add_argument("--"+flag, required=True)
    a = p.parse_args()
    if a.mode == "source":
        require_source(a.root, a.tag)
        print("Stable source/profile verified; no build, no signature, no release.")
    elif a.mode == "stage-cli":
        print(stage_cli(a.root, a.cli_exe, a.tag))
    elif a.mode == "receipt":
        make_receipt(a.root, a.tag, a.commit, a.branch, a.assets, a.minisign_zip, a.app_exe, a.cli_exe, a.nsis_script,
                     a.embedding_report, a.app_file_version, a.app_product_version, a.setup_file_version,
                     a.setup_product_version, a.app_authenticode, a.setup_authenticode, a.receipt)
        print("Signed staged bytes and build receipt verified; native acceptance and publication are NOT proven.")
    else:
        verify_receipt(a.root, a.tag, a.commit, a.branch, a.assets, a.minisign_zip, a.receipt, a.embedding_report)
        print("Staged receipt matches signed assets; verify external provenance and real isolated acceptance separately.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, TypeError, KeyError, IndexError, subprocess.SubprocessError) as exc:
        sys.exit(f"Stable pre-acceptance validation failed: {exc}")

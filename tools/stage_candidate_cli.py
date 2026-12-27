"""Prepare only the exact x64 CLI sidecar for a manual candidate build."""
import argparse
from pathlib import Path
import check_candidate_assets as candidate

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
p.add_argument("--cli-exe", type=Path, required=True)
a = p.parse_args()
try:
    dest = candidate.stage_cli(a.root, a.cli_exe)
    print(f"CLI sidecar: {dest.name}, SHA-256 {candidate.stable.digest(dest)}")
except (OSError, ValueError, TypeError, KeyError) as exc:
    p.exit(1, f"CLI sidecar staging failed: {exc}\n")

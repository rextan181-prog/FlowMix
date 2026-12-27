"""Read-only contract for the manual no-release workflow."""
from pathlib import Path
import unittest
import check_candidate_assets as candidate

ROOT = Path(__file__).resolve().parents[1]

class CandidateWorkflowContractTests(unittest.TestCase):
    def test_explicit_feature_checks_and_cli_packaging(self):
        workflow = (ROOT / '.github/workflows/candidate.yml').read_text(encoding='utf-8')
        feature_text = ','.join(candidate.FEATURES)
        self.assertIn(f'cargo clippy --release --all-targets --locked --features {feature_text}', workflow)
        self.assertIn(f'cargo test --release --locked --features {feature_text}', workflow)
        build_text = ','.join(candidate.FEATURES[1:])
        self.assertIn(f'--no-sign --bundles nsis --config tools/tauri.candidate.conf.json --features {build_text}', workflow)
        self.assertIn('RUSTFLAGS: "-C target-feature=+crt-static"', workflow)
        self.assertLess(workflow.index('RUSTFLAGS: "-C target-feature=+crt-static"'), workflow.index('tools/stage_candidate_cli.py'))
        self.assertLess(workflow.index('tools/stage_candidate_cli.py'), workflow.index('build -- --ci --no-sign'))
        self.assertIn('tools/verify_fusion_embed.cjs src-tauri/target/release', workflow)
        self.assertIn('--cli-exe local-control/target/release/flowmixctl.exe --nsis-script src-tauri/target/release/nsis/x64/installer.nsi', workflow)
        candidate.require_manual_overlay(ROOT)

    def test_cli_token_gate_delegates_the_exact_native_test_without_weakening_identity(self):
        workflow = (ROOT / '.github/workflows/candidate.yml').read_text(encoding='utf-8')
        helper = (ROOT / 'tools/test_candidate_cli_windows.ps1').read_text(encoding='utf-8')
        pipe = (ROOT / 'local-control/src/pipe.rs').read_text(encoding='utf-8')
        self.assertIn('./tools/test_candidate_cli_windows.ps1', workflow)
        self.assertIn('timeout-minutes: 10', workflow)
        self.assertIn('-Wait -PassThru', helper)
        self.assertIn("RUNNER_ENVIRONMENT -ceq 'github-hosted'", helper)
        self.assertIn("pipe::tests::local_native_roundtrip_with_fake_dispatch_only", helper)
        self.assertIn("pipe::tests::local_control_identity_respects_actual_elevation", helper)
        self.assertIn("--skip $roundtrip --nocapture", helper)
        self.assertIn("'--exact',$test.name,'--nocapture'", helper)
        self.assertIn("elevated client and server rejected", helper)
        self.assertIn("ordinary identity verified", helper)
        self.assertIn("New-LocalUser", helper)
        self.assertIn("Remove-LocalUser -SID $created.SID", helper)
        self.assertNotIn("ExecutionPolicy Bypass", helper)
        self.assertNotIn("#[ignore", pipe)
        self.assertIn('if elevation != 0 {', pipe)
        self.assertIn('own().expect("requires ordinary Windows user")', pipe)

    def test_manual_workflow_never_publishes_or_writes_repository(self):
        workflow = (ROOT / '.github/workflows/candidate.yml').read_text(encoding='utf-8')
        self.assertIn('workflow_dispatch:', workflow)
        self.assertIn('contents: read', workflow)
        self.assertIn('persist-credentials: false', workflow)
        self.assertNotIn('contents: write', workflow)
        self.assertNotIn('secrets.', workflow)
        for forbidden in ('gh release', 'git push', 'git tag', 'latest.json', 'create-release@', 'action-gh-release@'):
            self.assertNotIn(forbidden, workflow)
        self.assertIn('actions/attest-build-provenance@', workflow)
        self.assertIn('actions/upload-artifact@', workflow)
        self.assertEqual(workflow.count('/CANDIDATE.json'), 2)
        self.assertEqual(workflow.count('/CANDIDATE-SHA256SUMS.txt'), 2)

if __name__ == '__main__':
    unittest.main()

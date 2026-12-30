# FlowMix Windows installer template

Review-only fail-closed installer change based on the exact Tauri bundler 2.11.0 template (Tauri CLI 2.13.0, upstream source commit `9379ff12ec0d87b969bb3e845acc5e34f19f5b31`, original SHA-256 `c9de2fe1eb581c8a0b23efb1d9eae010a1b8f5b559db19c93de1abd802b6a551`). The official crate template and dual Apache-2.0/MIT licenses were checked and the license texts are included here.

https://github.com/tauri-apps/tauri/blob/9379ff12ec0d87b969bb3e845acc5e34f19f5b31/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi

The narrowly scoped modification rejects inaccessible destinations and failed extraction before recording installation success. The separate unsigned hosted CI is for validation only and will not produce a public release or updater assets. Native Windows acceptance and verified payload/rollback are still required.

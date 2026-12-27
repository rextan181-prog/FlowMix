# Build just this mock integration harness using an existing, trusted local debug dependency
# cache for the same Rust toolchain. Never runs the FlowMix application or opens a MIDI port.
param([Parameter(Mandatory=$true)][string]$CacheRoot)
$ErrorActionPreference='Stop'
$root=(Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$labTarget=(Resolve-Path (Join-Path $root 'src-tauri/midi-surface-lab/target/debug/build/flowmix-midi-surface-lab')).Path
$cache=(Resolve-Path $CacheRoot).Path
$out=Join-Path $root 'src-tauri/midi-surface-lab/target/harness'
[IO.Directory]::CreateDirectory($out)|Out-Null
$flags=@('--edition=2021','--test',(Join-Path $PSScriptRoot 'host.rs'),'-o',(Join-Path $out 'offline-adapter-check.exe'),'-C','debuginfo=0')
$names=@('windows','windows-core','windows-collections','windows-future','windows-implement','windows-interface','windows-link','windows-numerics','windows-result','windows-strings','windows-threading','windows-targets','windows_x86_64_msvc','parking_lot','parking_lot_core','lock_api','scopeguard','smallvec','cfg-if','serde','serde_core','serde_derive','proc-macro2','quote','syn','unicode-ident','bitflags','libc','rustversion')
foreach($n in $names){
 foreach($p in (Get-ChildItem -Path (Join-Path $cache "$n/*/out") -Directory -ErrorAction SilentlyContinue)){$flags+=@('-L',('dependency='+$p.FullName))}
}
foreach($n in @('windows','parking_lot','serde')){
 $lib=Get-ChildItem -Path (Join-Path $cache "$n/*/out/lib$n-*.rlib") -File | Sort-Object -Descending Length | Select-Object -First 1
 if(!$lib){throw "Missing warmed dependency: $n"}
 $flags+=@('--extern',($n+'='+$lib.FullName))
}
$lab=Get-ChildItem -Path (Join-Path $labTarget '*/out/libflowmix_midi_surface_lab-*.rlib') -File | Sort-Object LastWriteTimeUtc -Descending|Select-Object -First 1
if(!$lab){throw 'Run the offline lab tests first'}
$flags+=@('--extern',('midi_surface='+$lab.FullName))
# Response file avoids Windows command-length limits; one argument per line.
$argfile=Join-Path $out 'rustc-args.txt'
[IO.File]::WriteAllLines($argfile,[string[]]$flags,(New-Object System.Text.UTF8Encoding($false)))
& rustc "@$argfile"
if($LASTEXITCODE){throw 'Isolated adapter did not compile against the cached dependencies'}
& (Join-Path $out 'offline-adapter-check.exe') --test-threads=1
if($LASTEXITCODE){throw 'Isolated adapter tests failed'}

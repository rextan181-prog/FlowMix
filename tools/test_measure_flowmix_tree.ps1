# Run read-only fixtures against just the collector's process-tree projection.
$ErrorActionPreference='Stop'
$tokens=$null; $errors=$null
$path=Join-Path $PSScriptRoot 'Measure-FlowMixTree.ps1'
$ast=[Management.Automation.Language.Parser]::ParseFile($path,[ref]$tokens,[ref]$errors)
if ($errors.Count) { throw 'collector failed to parse' }
$fn=$ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Native-Snapshot'},$true)
if ($null -eq $fn) { throw 'snapshot parser is missing' }
. ([scriptblock]::Create($fn.Extent.Text))
function Row([string]$name,[int]$id,[int]$parent,[int]$born) {
    [pscustomobject]@{Name=$name;ProcessId=$id;ParentProcessId=$parent;CreationDate=[datetime]'2026-01-01' + [timespan]::FromSeconds($born);PrivatePageCount=1MB;ThreadCount=1;KernelModeTime=1000000;UserModeTime=2000000}
}
$rows=@((Row 'msedgewebview2.exe' 3 2 3);(Row 'flowmix.exe' 1 0 1);(Row 'msedgewebview2.exe' 2 1 2);(Row 'msedgewebview2.exe' 8 99 10);(Row 'msedgewebview2.exe' 9 2 1);(Row 'other.exe' 10 1 4))
$born=$rows[1].CreationDate
$n=Native-Snapshot $rows 1 $born
if ($n.Count -ne 3 -or $n.Threads -ne 3 -or $n.PrivateMiB -ne 3 -or [math]::Abs($n.CpuSeconds-0.9) -gt 0.00001) { throw 'incorrect tree/counters' }
Write-Output 'PASS: reversed parent order; unrelated, old PID child and non-WebView excluded; byte and CPU conversion.'
if ($null -ne (Native-Snapshot $rows 1 $born.AddMinutes(1))) { throw 'recycled root accepted' }
if ($null -ne (Native-Snapshot $rows 15 $born)) { throw 'missing root accepted' }
Write-Output 'PASS: missing/reused root produces no measurement.'
$old=$n.Signature; $rows[0].CreationDate=$born.AddMinutes(1); $n=Native-Snapshot $rows 1 $born
if ($old -eq $n.Signature) { throw 'child reuse was not detected' }
Write-Output 'PASS: child PID reuse invalidates CPU comparison.'
$rows[0].PrivatePageCount=$null
$threw=$false; try { $null=Native-Snapshot $rows 1 $born } catch { $threw=$true }
if (!$threw) {throw 'missing counters accepted as zero'}
Write-Output 'PASS: missing counters are not treated as zeros.'

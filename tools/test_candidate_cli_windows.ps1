# Windows candidate CLI test gate. On a hosted CI administrator token, verify
# elevation rejection and run the real named-pipe test as a temporary ordinary
# account; never weaken the product's identity check. GuestTestExecutable is
# only for an explicitly disposable Windows Sandbox test fixture.
[CmdletBinding()]
param([string]$GuestTestExecutable)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Windows CLI fixture requires Windows' }
$roundtrip = 'pipe::tests::local_native_roundtrip_with_fake_dispatch_only'
$identityTest = 'pipe::tests::local_control_identity_respects_actual_elevation'
$principal = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
$elevated = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$hosted = $env:GITHUB_ACTIONS -ceq 'true' -and $env:RUNNER_ENVIRONMENT -ceq 'github-hosted' -and $env:RUNNER_OS -ceq 'Windows' -and $env:RUNNER_TEMP
$guest = $GuestTestExecutable -and $env:USERNAME -ceq 'WDAGUtilityAccount' -and
    (Test-Path -LiteralPath 'C:\FlowMix-QA-Input') -and !(Test-Path -LiteralPath 'D:\FlowMix\Code')
if ($GuestTestExecutable -and !$guest) { throw 'Prebuilt fixture mode is restricted to disposable Sandbox' }
if ($elevated -and !$hosted -and !$guest) { throw 'Elevated tests require a disposable GitHub-hosted Windows runner or explicit Sandbox fixture' }

function Invoke-VerifiedTest([string]$Exe,[string]$Name,[string]$Message) {
    $out = & $Exe --exact $Name --nocapture 2>&1
    $code = $LASTEXITCODE
    $out | Write-Host
    $joined = $out -join "`n"
    if ($code -ne 0 -or $joined -notmatch ([regex]::Escape("test $Name ...")) -or
        ($joined -notmatch 'test result: ok\. 1 passed; 0 failed' ) -or ($Message -and !$joined.Contains($Message))) {
        throw "Exact test did not pass: $Name"
    }
}

function Invoke-OrdinaryUserTests([string]$TestExe) {
    if (!$elevated -or (!$hosted -and !$guest)) { throw 'Unsafe ordinary-user fixture setup' }
    $item = Get-Item -LiteralPath $TestExe
    if ($item.PSIsContainer -or $item.Extension -cne '.exe' -or
        $item.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid test executable' }
    $hash = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash
    $nonce = [guid]::NewGuid().ToString('N')
    $name = 'fmci-' + $nonce.Substring(0,12)
    $parent = (Resolve-Path -LiteralPath $env:PUBLIC).Path
    $directory = Join-Path $parent ('FlowMix-CI-' + $nonce)
    $outdir = if ($hosted) { $env:RUNNER_TEMP } else { $env:TEMP }
    $created = $null
    $copy = Join-Path $directory 'flowmix-cli-pipe-tests.exe'
    $logs = @()
    try {
        if ((Test-Path -LiteralPath $directory) -or (Get-LocalUser -Name $name -ErrorAction SilentlyContinue)) {
            throw 'Temporary account or directory collision'
        }
        $password = ConvertTo-SecureString (([guid]::NewGuid().ToString())+'aA1!') -AsPlainText -Force
        $created = New-LocalUser -Name $name -Password $password -Description 'Disposable FlowMix named-pipe test account'
        $admins = Get-LocalGroup -SID 'S-1-5-32-544'
        if (@(Get-LocalGroupMember -Group $admins.Name | Where-Object { $_.SID -eq $created.SID }).Count) {
            throw 'Temporary account unexpectedly belongs to Administrators'
        }

        New-Item -ItemType Directory -Path $directory | Out-Null
        $resolved = (Resolve-Path -LiteralPath $directory).Path
        if ($resolved -cne $directory -or !$resolved.StartsWith($parent + '\', [StringComparison]::OrdinalIgnoreCase)) {
            throw 'Temporary test directory escaped Public'
        }
        # Only the three named identities can access this generated, test-only directory.
        $acl = Get-Acl -LiteralPath $directory
        $acl.SetAccessRuleProtection($true,$false)
        foreach ($entry in @(
            @{ sid = [Security.Principal.SecurityIdentifier]::new('S-1-5-18'); rights = 'FullControl' },
            @{ sid = [Security.Principal.SecurityIdentifier]::new('S-1-5-32-544'); rights = 'FullControl' },
            @{ sid = $created.SID; rights = 'ReadAndExecute' }
        )) {
            $rule = [Security.AccessControl.FileSystemAccessRule]::new(
                $entry.sid, [Security.AccessControl.FileSystemRights]$entry.rights,
                [Security.AccessControl.InheritanceFlags]'ContainerInherit,ObjectInherit',
                [Security.AccessControl.PropagationFlags]::None, [Security.AccessControl.AccessControlType]::Allow)
            $acl.AddAccessRule($rule)
        }
        Set-Acl -LiteralPath $directory -AclObject $acl
        Copy-Item -LiteralPath $item.FullName -Destination $copy
        if ((Get-FileHash -LiteralPath $copy).Hash -cne $hash) { throw 'Test executable copy digest mismatch' }
        $credential = [Management.Automation.PSCredential]::new("$env:COMPUTERNAME\$name",$password)
        # This starts only inside an ephemeral hosted runner or disposable Sandbox.
        if ((Get-Service seclogon).Status -ne 'Running') { Start-Service seclogon }
        foreach ($test in @(
            @{ name=$identityTest; message='FlowMix CLI identity test: ordinary identity verified' },
            @{ name=$roundtrip; message='' }
        )) {
            $stdout = Join-Path $outdir ('flowmix-ci-' + $nonce + '-' + $logs.Count + '.out')
            $stderr = $stdout + '.err'
            $logs += @($stdout,$stderr)
            $process = Start-Process -FilePath $copy -ArgumentList @('--exact',$test.name,'--nocapture') `
                -Credential $credential -LoadUserProfile -WindowStyle Hidden -RedirectStandardOutput $stdout `
                -RedirectStandardError $stderr -Wait -PassThru
            $output = Get-Content -LiteralPath $stdout -Raw
            $output | Write-Host
            if ($process.ExitCode -ne 0 -or !$output.Contains("test $($test.name) ...") -or $output -notmatch 'test result: ok\. 1 passed; 0 failed' -or
                ($test.message -and !$output.Contains($test.message))) {
                if (Test-Path -LiteralPath $stderr) { Get-Content -LiteralPath $stderr | Write-Host }
                throw "Ordinary-user test failed or was not executed: $($test.name)"
            }
        }
        if ((Get-FileHash -LiteralPath $copy).Hash -cne $hash) { throw 'Test executable changed' }
        Write-Host 'PASS: elevated rejection checked separately; genuine same-user named-pipe roundtrip ran as a verified ordinary account'
    } finally {
        # Only our exact generated file, directory, account and logs; no recursive removal.
        if (Test-Path -LiteralPath $copy) { Remove-Item -LiteralPath $copy }
        if (Test-Path -LiteralPath $directory) {
            if ((Resolve-Path -LiteralPath $directory).Path -cne $directory) { throw 'Cleanup path mismatch' }
            Remove-Item -LiteralPath $directory
        }
        if ($created) {
            $actual = Get-LocalUser -Name $name -ErrorAction SilentlyContinue
            if ($actual -and $actual.SID -eq $created.SID) { Remove-LocalUser -SID $created.SID }
            elseif ($actual) { throw 'Cleanup account SID mismatch' }
        }
        foreach ($log in $logs) { if (Test-Path -LiteralPath $log) { Remove-Item -LiteralPath $log } }
    }
}

if ($guest) {
    if (!$elevated) { throw 'Guest fixture must exercise the elevated rejection path' }
    Invoke-VerifiedTest $GuestTestExecutable $identityTest 'FlowMix CLI identity test: elevated client and server rejected'
    Invoke-OrdinaryUserTests $GuestTestExecutable
    exit 0
}

$manifest = Join-Path (Split-Path -Parent $PSScriptRoot) 'local-control\Cargo.toml'
$argsBase = @('test','--manifest-path',$manifest,'--release','--locked')
if (!$elevated) {
    & cargo @argsBase
    if ($LASTEXITCODE -ne 0) { throw 'Ordinary CLI test suite failed' }
    exit 0
}

# The one real transport test is delegated, never omitted from CI. Every other
# test (including actual elevated client/server rejection) runs in this token.
$out = & cargo @argsBase -- --skip $roundtrip --nocapture 2>&1
$code = $LASTEXITCODE
$out | Write-Host
if ($code -ne 0 -or !(($out -join "`n").Contains('FlowMix CLI identity test: elevated client and server rejected'))) {
    throw 'Elevated CLI test suite or elevation rejection proof failed'
}
$lines = & cargo @argsBase --no-run --message-format json
if ($LASTEXITCODE -ne 0) { throw 'CLI test executable discovery failed' }
$executables = @()
foreach ($line in $lines) {
    $artifact = $line | ConvertFrom-Json
    if ($artifact.reason -eq 'compiler-artifact' -and $artifact.profile.test -eq $true -and
        $artifact.target.kind -contains 'lib' -and $artifact.target.name -eq 'flowmix_local_control' -and $artifact.executable) {
        $executables += $artifact.executable
    }
}
if ($executables.Count -ne 1) { throw 'Expected exactly one Cargo CLI library test executable' }
Invoke-OrdinaryUserTests $executables[0]

param([Parameter(Mandatory=$true)][string]$ExpectedCommit)
$ErrorActionPreference='Stop'
# Discarded GitHub-hosted review VM only. No product build/install or user-system changes.
if($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:GITHUB_REPOSITORY -cne 'rextan181-prog/FlowMix' -or $env:GITHUB_REF -cne 'refs/heads/review/flowmix-nsis-failclosed-ci' -or $env:GITHUB_EVENT_NAME -cne 'push' -or $ExpectedCommit -cne $env:GITHUB_SHA -or $ExpectedCommit -cnotmatch '^[a-f0-9]{40}$'){throw 'Refuse outside exact hosted review job'}
if(!([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'Hosted runner cannot create isolated limited account'}
function Require([bool]$Condition,[string]$Code){if(!$Condition){throw $Code}}
function SamePath([string]$A,[string]$B){
 if([string]::IsNullOrWhiteSpace($A) -or [string]::IsNullOrWhiteSpace($B) -or $A -notmatch '^[A-Za-z]:[\\/]' -or $B -notmatch '^[A-Za-z]:[\\/]'){return $false}
 try{return [string]::Equals([IO.Path]::GetFullPath($A).TrimEnd([char]92),[IO.Path]::GetFullPath($B).TrimEnd([char]92),[StringComparison]::OrdinalIgnoreCase)}catch{return $false}
}
$summaryPath=Join-Path $env:RUNNER_TEMP 'flowmix-nsis-profile-probe-receipt.json'
Require (!(Test-Path -LiteralPath $summaryPath)) 'STALE_HOST_RECEIPT'
$summary=[ordered]@{schema='flowmix.nsis-profile-probe.v1';commit=$ExpectedCommit;status='BLOCKED';scope='Disposable Windows Server profile launch diagnosis only; no installer executed';baselinePassed=$false;managedPassed=$false;trials=@()}
$pw=$null
try{
 $actual=(git rev-parse HEAD).Trim()
 Require ($LASTEXITCODE -eq 0 -and $actual -ceq $ExpectedCommit) 'CHECKOUT_MISMATCH'
 $os=Get-CimInstance Win32_OperatingSystem|Select-Object Caption,Version,BuildNumber
 $summary.os=$os;Require ($os.Caption -like '*Windows Server 2022*') 'UNEXPECTED_HOST_OS'
 $summary.hostRuntime=[Runtime.InteropServices.RuntimeInformation]::FrameworkDescription
 $nonce=[Guid]::NewGuid().ToString('N');$username='FMCI'+$nonce.Substring(0,12)
 $root=Join-Path $env:RUNNER_TEMP ('FlowMixProfileProbe-'+$nonce);Require (!(Test-Path -LiteralPath $root) -and $root -notmatch '["\r\n]') 'FIXTURE_ROOT_NOT_FRESH'
 Require (!(Get-LocalUser -Name $username -ErrorAction SilentlyContinue)) 'ACCOUNT_NOT_FRESH'
 $pw=ConvertTo-SecureString (([Guid]::NewGuid().ToString('N'))+'Aa1!') -AsPlainText -Force
 $created=New-LocalUser -Name $username -Password $pw -Description 'Disposable hosted FlowMix profile diagnosis'
 $users=Get-LocalGroup -SID 'S-1-5-32-545';$admins=Get-LocalGroup -SID 'S-1-5-32-544'
 if(!(Get-LocalGroupMember -Group $users.Name|Where-Object {$_.SID.Value -ceq $created.SID.Value})){Add-LocalGroupMember -Group $users.Name -Member $created.Name}
 Require (!(Get-LocalGroupMember -Group $admins.Name|Where-Object {$_.SID.Value -ceq $created.SID.Value})) 'ACCOUNT_NOT_LIMITED'
 New-Item -ItemType Directory -Path $root|Out-Null
 function SetFixtureAcl([string]$Path,[string]$Rights){
  $acl=Get-Acl -LiteralPath $Path;$acl.SetAccessRuleProtection($true,$false)
  foreach($entry in @($acl.Access)){[void]$acl.RemoveAccessRuleAll($entry)}
  foreach($pair in @(@('S-1-5-18','FullControl'),@('S-1-5-32-544','FullControl'),@($created.SID.Value,$Rights))){
   $rule=[Security.AccessControl.FileSystemAccessRule]::new([Security.Principal.SecurityIdentifier]::new($pair[0]),[Security.AccessControl.FileSystemRights]$pair[1],'ContainerInherit,ObjectInherit','None','Allow');$acl.AddAccessRule($rule)
  };Set-Acl -LiteralPath $Path -AclObject $acl
 }
 SetFixtureAcl $root 'ReadAndExecute';$out=Join-Path $root 'out'
 New-Item -ItemType Directory -Path $out|Out-Null;SetFixtureAcl $out 'Modify'
 $script=Join-Path $root 'ci-nsis-profile-probe-user.ps1';Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'ci-nsis-profile-probe-user.ps1') -Destination $script
 @{schema='flowmix.nsis-profile-probe.v1';commit=$ExpectedCommit;sid=$created.SID.Value;nonce=$nonce}|ConvertTo-Json|Set-Content -LiteralPath (Join-Path $root 'marker.json') -Encoding UTF8
 $credential=[Management.Automation.PSCredential]::new("$env:COMPUTERNAME\$username",$pw)
 $psExe=Join-Path $env:windir 'System32\WindowsPowerShell\v1.0\powershell.exe'
 $runnerProfile=[Environment]::GetFolderPath([Environment+SpecialFolder]::UserProfile)
 Require (SamePath $runnerProfile $runnerProfile) 'RUNNER_PROFILE_UNAVAILABLE'
 function Invoke-Probe([string]$Trial) {
  $result=[ordered]@{trial=$Trial;status='BLOCKED';eligible=$false;passed=$false;childExit=$null;checks=$null}
  $child=$null;$stage='LAUNCH'
  try{
   # All arguments are fixed/fixture-generated. The password stays a SecureString.
   $trialArgs="-NoProfile -NonInteractive -File `"$script`" -Trial $Trial -Root `"$root`" -ExpectedSid $($created.SID.Value) -ExpectedCommit $ExpectedCommit"
   if($Trial -like 'managed*'){
    $start=[Diagnostics.ProcessStartInfo]::new($psExe,$trialArgs)
    $start.WorkingDirectory=$root;$start.Domain=$env:COMPUTERNAME;$start.UserName=$username
    $start.Password=$pw;$start.LoadUserProfile=$true;$start.UseShellExecute=$false
    $start.WindowStyle=[Diagnostics.ProcessWindowStyle]::Hidden
    # Deliberately never access or modify Environment / EnvironmentVariables.
    # .NET then passes a null environment block to CreateProcessWithLogonW.
    $child=[Diagnostics.Process]::Start($start)
   }else{
    $child=Start-Process -FilePath $psExe -ArgumentList $trialArgs -WorkingDirectory $root -Credential $credential -LoadUserProfile -PassThru -WindowStyle Hidden
   }
   $stage='WAIT';Require ($null -ne $child) 'NO_CHILD'
   if(!$child.WaitForExit(60000)){$child.Kill();$child.WaitForExit();throw 'PROBE_TIMEOUT'}
   $result.childExit=$child.ExitCode
   $stage='ATTEST'
   $receipt=Join-Path $out "$Trial.json";Require (Test-Path -LiteralPath $receipt -PathType Leaf) 'NO_CHILD_RECEIPT'
   $data=Get-Content -Raw -LiteralPath $receipt|ConvertFrom-Json
   $profiles=@(Get-CimInstance Win32_UserProfile -Filter "SID='$($created.SID.Value)'")
   $profile=if($profiles.Count -eq 1){$profiles[0].LocalPath}else{$null}
   $c=[ordered]@{
    identity=($data.schema -ceq 'flowmix.nsis-profile-probe.v1' -and $data.nonce -ceq $nonce -and $data.sid -ceq $created.SID.Value -and $data.commit -ceq $ExpectedCommit -and $data.trial -ceq $Trial)
    cimProfile=($profiles.Count -eq 1 -and $profiles[0].SID -ceq $created.SID.Value -and (SamePath $profile $data.profilePath))
    notRunner=($profile -and !(SamePath $profile $runnerProfile))
    localTarget=$false;roamingTarget=$false;localDefault=$false;roamingDefault=$false;localExists=$false;roamingExists=$false
   }
   if($c.identity -and $c.cimProfile -and $c.notRunner){
    $l=Join-Path $profile 'AppData\Local';$r=Join-Path $profile 'AppData\Roaming'
    $c.localTarget=SamePath $data.localTarget $l;$c.roamingTarget=SamePath $data.roamingTarget $r
    $c.localDefault=SamePath $data.local $l;$c.roamingDefault=SamePath $data.roaming $r
    $c.localExists=Test-Path -LiteralPath $l -PathType Container;$c.roamingExists=Test-Path -LiteralPath $r -PathType Container
   }
   # The outer receipt never includes path, username, password, SID, or environment contents.
   $result.checks=$c;$result.childChecks=$data.checks;$result.childStage=$data.stage;$result.childStatus=$data.status;$result.childErrorCode=$data.errorCode
   $result.eligible=($result.childExit -eq 0 -and $c.identity -and $c.cimProfile -and $c.notRunner -and $c.localTarget -and $c.roamingTarget -and $data.checks.initialPlainChains -eq $true -and $data.status -ceq 'PASS')
   $result.passed=($result.eligible -and $data.status -ceq 'PASS' -and $data.checks.finalPlainChains -eq $true -and $c.localDefault -and $c.roamingDefault -and $c.localExists -and $c.roamingExists)
   if($result.passed){$result.status='PASS'}
  }catch{
   $result.errorStage=$stage;$result.errorType=$_.Exception.GetType().Name
   if($_.Exception.Message -cmatch '^[A-Z_]{1,60}$'){$result.errorCode=$_.Exception.Message}
   if($_.Exception -is [ComponentModel.Win32Exception]){$result.nativeError=$_.Exception.NativeErrorCode}
  }finally{if($null -ne $child){$child.Dispose()}}
  return $result
 }
 # The baseline runs on the fresh account first. Both read target/default values before any
 # known-folder initialization of their own; the managed trial may observe profile warmup.
 # The baseline is the only result that can enable the unchanged installer job.
 $baseline=Invoke-Probe 'baseline';$summary.trials+=@($baseline)
 $managed=Invoke-Probe 'managed';$summary.trials+=@($managed)
 $summary.baselinePassed=$baseline.passed;$summary.managedPassed=$managed.passed
 if(!$summary.baselinePassed -and $summary.managedPassed){
  $repeat=Invoke-Probe 'baseline-repeat';$summary.trials+=@($repeat)
  # A warmed account does not retroactively pass the baseline fresh profile gate.
 }
 if($summary.baselinePassed){$summary.status='BASELINE_PASS'}elseif($summary.managedPassed){$summary.status='MANAGED_ONLY_PASS'}
}catch{
 $summary.errorType=$_.Exception.GetType().Name
 if($_.Exception.Message -cmatch '^[A-Z_]{1,60}$'){$summary.errorCode=$_.Exception.Message}
}finally{
 if($null -ne $pw){$pw.Dispose()}
 $summary|ConvertTo-Json -Depth 10|Set-Content -LiteralPath $summaryPath -Encoding utf8
}
"baseline_passed=$($summary.baselinePassed.ToString().ToLowerInvariant())" >> $env:GITHUB_OUTPUT
# A blocked diagnosis deliberately fails the job and never enables the candidate.
Write-Host "Profile diagnosis: $($summary.status); no installer was run."
if(!$summary.baselinePassed){throw 'Baseline profile preflight not proved; candidate disabled. Review diagnostic receipt.'}

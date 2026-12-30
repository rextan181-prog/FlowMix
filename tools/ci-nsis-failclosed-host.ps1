param([Parameter(Mandatory=$true)][string]$CandidateAssets,[Parameter(Mandatory=$true)][string]$Recipe,[Parameter(Mandatory=$true)][string]$ExpectedCommit)
$ErrorActionPreference='Stop'
# DO NOT execute on user's machine/self-hosted runner. Hosted VM discarded by Actions.
if($env:GITHUB_ACTIONS -cne 'true' -or $env:RUNNER_ENVIRONMENT -cne 'github-hosted' -or $env:GITHUB_REPOSITORY -cne 'rextan181-prog/FlowMix' -or $env:GITHUB_REF -cne 'refs/heads/review/flowmix-nsis-failclosed-ci' -or $ExpectedCommit -cne $env:GITHUB_SHA -or $ExpectedCommit -cnotmatch '^[a-f0-9]{40}$'){throw 'Refuse outside exact hosted review job'}
if(!([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'Hosted runner cannot create isolated limited account; gate blocked'}
function Require([bool]$Condition,[string]$Message){if(!$Condition){throw $Message}}
function Sha([string]$Path){(Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()}
function SamePath([string]$A,[string]$B){
 if([string]::IsNullOrWhiteSpace($A) -or [string]::IsNullOrWhiteSpace($B) -or $A -notmatch '^[A-Za-z]:[\\/]' -or $B -notmatch '^[A-Za-z]:[\\/]'){return $false}
 try{return [string]::Equals([IO.Path]::GetFullPath($A).TrimEnd([char]92),[IO.Path]::GetFullPath($B).TrimEnd([char]92),[StringComparison]::OrdinalIgnoreCase)}catch{return $false}
}
$summaryPath=Join-Path $env:RUNNER_TEMP 'flowmix-nsis-failclosed-receipt.json'
Require (!(Test-Path -LiteralPath $summaryPath)) 'stale receipt'
$pw=$null
$summary=[ordered]@{schema='flowmix.nsis-ci.v1';commit=$ExpectedCommit;status='BLOCKED';scope='GitHub-hosted Windows Server, standard disposable account; no Win10/11 desktop or audio acceptance';steps=@()}
try{
 $candidate=Get-Content -Raw -LiteralPath (Join-Path $CandidateAssets 'CANDIDATE.json')|ConvertFrom-Json
 Require ($candidate.source_commit -ceq $ExpectedCommit -and $candidate.tag -ceq 'v2.5.0-beta.1' -and $candidate.installer.file -ceq 'FlowMix_2.5.0-beta.1_x64-setup.exe' -and !$candidate.updater_artifacts -and $candidate.cli.bundled) 'unexpected candidate receipt'
 Require ((Sha (Join-Path $CandidateAssets $candidate.installer.file)) -ceq $candidate.installer.sha256 -and (Sha $Recipe) -ceq $candidate.nsis_recipe_sha256) 'installer or recipe hash mismatch'
 $summary.installerSha=$candidate.installer.sha256;$summary.recipeSha=$candidate.nsis_recipe_sha256
 $summary.os=(Get-CimInstance Win32_OperatingSystem|Select-Object Caption,Version,BuildNumber)
 # WebView absence is a separate native scenario. Do not remove existing runtime or fake it.
 $webRoot=Join-Path ${env:ProgramFiles(x86)} 'Microsoft\EdgeWebView\Application'
 Require (@(Get-ChildItem -LiteralPath $webRoot -Directory -ErrorAction SilentlyContinue|Where-Object {Test-Path -LiteralPath (Join-Path $_.FullName 'msedgewebview2.exe')}).Count -gt 0) 'system WebView runtime missing; different scenario, gate blocked'
 $manufacturerMatch=[regex]::Matches((Get-Content -LiteralPath $Recipe -Raw),'(?m)^!define MANUFACTURER\s+"([^"\r\n]+)"\s*$')
 Require ($manufacturerMatch.Count -eq 1 -and $manufacturerMatch[0].Groups[1].Value -cmatch '^[A-Za-z0-9._ -]{1,60}$') 'unsupported manufacturer registry name'
 $nonce=[Guid]::NewGuid().ToString('N');$username='FMCI'+$nonce.Substring(0,12)
 $root=Join-Path $env:RUNNER_TEMP ('FlowMixNsisCI-'+$nonce);Require (!(Test-Path -LiteralPath $root)) 'fixture root not fresh'
 Require (!(Get-LocalUser -Name $username -ErrorAction SilentlyContinue)) 'fixture account not fresh'
 $pw=ConvertTo-SecureString (([Guid]::NewGuid().ToString('N'))+'Aa1!') -AsPlainText -Force
 $created=New-LocalUser -Name $username -Password $pw -Description 'Disposable hosted FlowMix installer fixture'
 $users=Get-LocalGroup -SID 'S-1-5-32-545';$admins=Get-LocalGroup -SID 'S-1-5-32-544'
 if(!(Get-LocalGroupMember -Group $users.Name|Where-Object {$_.SID.Value -ceq $created.SID.Value})){Add-LocalGroupMember -Group $users.Name -Member $created.Name}
 Require (!(Get-LocalGroupMember -Group $admins.Name|Where-Object {$_.SID.Value -ceq $created.SID.Value})) 'fixture is not limited'
 New-Item -ItemType Directory -Path $root|Out-Null
 # Restrict only these three NEW directories, never runner/system/user ACLs.
 function SetFixtureAcl([string]$Path,[string]$Rights){
  $acl=Get-Acl -LiteralPath $Path;$acl.SetAccessRuleProtection($true,$false)
  foreach($entry in @($acl.Access)){[void]$acl.RemoveAccessRuleAll($entry)}
  foreach($pair in @(@('S-1-5-18','FullControl'),@('S-1-5-32-544','FullControl'),@($created.SID.Value,$Rights))){
   $rule=[Security.AccessControl.FileSystemAccessRule]::new([Security.Principal.SecurityIdentifier]::new($pair[0]),[Security.AccessControl.FileSystemRights]$pair[1],'ContainerInherit,ObjectInherit','None','Allow');$acl.AddAccessRule($rule)
  };Set-Acl -LiteralPath $Path -AclObject $acl
 }
 SetFixtureAcl $root 'ReadAndExecute';$out=Join-Path $root 'out';$target=Join-Path $root 'denied'
 New-Item -ItemType Directory -Path $out,$target|Out-Null;SetFixtureAcl $out 'Modify';SetFixtureAcl $target 'ReadAndExecute'
 foreach($n in 'CANDIDATE.json','FlowMix_2.5.0-beta.1_x64-setup.exe'){Copy-Item -LiteralPath (Join-Path $CandidateAssets $n) -Destination (Join-Path $root $n)}
 $script=Join-Path $root 'ci-nsis-failclosed-user.ps1';Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'ci-nsis-failclosed-user.ps1') -Destination $script
 $stable=Join-Path $root 'FlowMix_2.3.0_x64-setup.exe'
 Invoke-WebRequest -Uri 'https://github.com/rextan181-prog/FlowMix/releases/download/v2.3.0/FlowMix_2.3.0_x64-setup.exe' -OutFile $stable
 Require ((Sha $stable) -ceq '7e6d637cfb756d470663404cf0181e54b941b73b3756e7f6d3a7a4a97b43216d') 'stable baseline hash mismatch'
 @{schema='flowmix.nsis-ci.v1';sid=$created.SID.Value;commit=$ExpectedCommit;nonce=$nonce;manufacturer=$manufacturerMatch[0].Groups[1].Value}|ConvertTo-Json|Set-Content -LiteralPath (Join-Path $root 'marker.json') -Encoding UTF8
 $psExe=Join-Path $env:windir 'System32\WindowsPowerShell\v1.0\powershell.exe'
 $initial=$null
 $verifiedProfile=$null
 $runnerProfile=[Environment]::GetFolderPath([Environment+SpecialFolder]::UserProfile)
 Require (SamePath $runnerProfile $runnerProfile) 'runner profile unavailable for isolation comparison'
 foreach($mode in 'profile','stable','denied','upgrade'){
  $args="-NoProfile -NonInteractive -File `"$script`" -Mode $mode -Root `"$root`" -ExpectedSid $($created.SID.Value) -ExpectedCommit $ExpectedCommit"
  if($mode -ne 'profile'){
   Require (SamePath $verifiedProfile $verifiedProfile) 'independent preflight was not complete'
   $args+=" -ExpectedProfile `"$verifiedProfile`""
  }
  # Match the proven short probe: OS-generated user environment, never the runner's.
  $start=[Diagnostics.ProcessStartInfo]::new($psExe,$args)
  $start.WorkingDirectory=$root;$start.Domain=$env:COMPUTERNAME;$start.UserName=$username
  $start.Password=$pw;$start.LoadUserProfile=$true;$start.UseShellExecute=$false
  $start.WindowStyle=[Diagnostics.ProcessWindowStyle]::Hidden
  # Do not access Environment / EnvironmentVariables: keep the environment block null.
  $child=[Diagnostics.Process]::Start($start)
  try {
   Require ($null -ne $child) 'missing standard-user child process'
   # The child RunInstaller already waits for its install process tree. A bounded
   # host wait is only for the child; timeouts fail closed, never attest payload.
   $timeout=if($mode -eq 'profile'){60000}else{120000}
   if(!$child.WaitForExit($timeout)){
    try{$child.Kill($true);[void]$child.WaitForExit(5000)}catch{}
    throw "standard user phase timeout: $mode"
   }
   $childExit=$child.ExitCode
  }finally{if($null -ne $child){$child.Dispose()}}
  $receipt=Join-Path $out "$mode.json";Require (Test-Path -LiteralPath $receipt -PathType Leaf) "missing child receipt: $mode"
  $data=Get-Content -Raw -LiteralPath $receipt|ConvertFrom-Json
  # Independently observe payload files under the actual isolated account's profile, not the installer exit alone.
  $profiles=@(Get-CimInstance Win32_UserProfile -Filter "SID='$($created.SID.Value)'")
  $profile=if($profiles.Count -eq 1){$profiles[0].LocalPath}else{$null}
  Require ($profile -and $profiles[0].SID -ceq $created.SID.Value) 'no unique independently observed fixture profile'
  $checks=[ordered]@{sid=($data.sid -ceq $created.SID.Value);commit=($data.commit -ceq $ExpectedCommit);mode=($data.mode -ceq $mode);profile=(SamePath $data.profilePath $profile);local=(SamePath $data.localAppData (Join-Path $profile 'AppData\Local'));roaming=(SamePath $data.roamingAppData (Join-Path $profile 'AppData\Roaming'));notRunnerProfile=(!(SamePath $profile $runnerProfile));childPreflight=($data.profilePreflight.registeredMatches -and $data.profilePreflight.localMatches -and $data.profilePreflight.roamingMatches)}
  $summary.profileDiagnostics=[ordered]@{mode=$mode;checks=$checks;child=$data.profilePreflight;childExit=$childExit;childStatus=$data.status;childError=$data.error}
  Require ($checks.sid -and $checks.commit -and $checks.mode -and $checks.profile -and $checks.local -and $checks.roaming -and $checks.notRunnerProfile -and $checks.childPreflight) 'receipt identity/profile mismatch (see profileDiagnostics)'
  if($mode -eq 'profile'){
   Require ($childExit -eq 0 -and $data.status -ceq 'PASS') 'standard user profile preflight failed'
   $verifiedProfile=$profile
   $summary.profilePreflight='PASS'
   continue
  }
  Require (SamePath $profile $verifiedProfile) 'fixture profile changed after independent preflight'
  $actualDir=Join-Path $profile 'AppData\Local\FlowMix';$actualApp=Join-Path $actualDir 'flowmix.exe';$actualCli=Join-Path $actualDir 'flowmixctl.exe';$actualSentinel=Join-Path $profile 'AppData\Roaming\com.flowmix.desktop\FlowMix-CI-Install-Sentinel.txt'
  $independent=[ordered]@{appSha=if(Test-Path -LiteralPath $actualApp){Sha $actualApp}else{$null};cliSha=if(Test-Path -LiteralPath $actualCli){Sha $actualCli}else{$null};sentinelSha=if(Test-Path -LiteralPath $actualSentinel){Sha $actualSentinel}else{$null};uninstallerExists=(Test-Path -LiteralPath (Join-Path $actualDir 'uninstall.exe') -PathType Leaf);protectedEntries=@(Get-ChildItem -LiteralPath $target -Force).Count}
  $summary.steps+=@([ordered]@{mode=$mode;childExit=$childExit;installerExit=$data.installerExit;status=$data.status;before=$data.before;after=$data.after;independent=$independent;error=$data.error})
  Require ($childExit -eq 0 -and $data.status -ceq 'PASS') "standard user phase failed: $mode"
  Require ($independent.appSha -ceq $data.after.appSha -and $independent.cliSha -ceq $data.after.cliSha -and $independent.sentinelSha -ceq $data.after.sentinelSha -and $independent.uninstallerExists -and $independent.protectedEntries -eq 0) 'independent payload mismatch'
  if($mode -eq 'stable'){$initial=$independent}
  if($mode -eq 'denied'){Require ($data.installerExit -eq 2 -and ($initial|ConvertTo-Json -Compress) -ceq ($independent|ConvertTo-Json -Compress)) 'independent denied phase changed baseline'}
  if($mode -eq 'upgrade'){Require ($data.installerExit -eq 0 -and $independent.appSha -ceq $candidate.application.sha256 -and $independent.cliSha -ceq $candidate.cli.sha256 -and $independent.sentinelSha -ceq $initial.sentinelSha) 'independent upgrade incorrect'}
 }
 $summary.status='PASS'
}catch{$summary.error=$_.Exception.Message}
finally{if($null -ne $pw){$pw.Dispose()};$summary|ConvertTo-Json -Depth 10|Set-Content -LiteralPath $summaryPath -Encoding utf8}
if($summary.status -ne 'PASS'){throw 'NSIS limited account gate blocked/failed; see receipt'}

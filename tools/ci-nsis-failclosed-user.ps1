param([Parameter(Mandatory=$true)][ValidateSet('profile','stable','denied','upgrade')][string]$Mode,
      [Parameter(Mandatory=$true)][string]$Root,[Parameter(Mandatory=$true)][string]$ExpectedSid,
      [Parameter(Mandatory=$true)][string]$ExpectedCommit,[string]$ExpectedProfile)
$ErrorActionPreference='Stop'
$identity=[Security.Principal.WindowsIdentity]::GetCurrent()
if($identity.User.Value -cne $ExpectedSid -or ([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)){throw 'Not exact limited CI account'}
$marker=Get-Content -Raw -LiteralPath (Join-Path $Root 'marker.json') | ConvertFrom-Json
if($marker.sid -cne $ExpectedSid -or $marker.commit -cne $ExpectedCommit -or $marker.schema -cne 'flowmix.nsis-ci.v1'){throw 'Not exact CI test input'}
$receiptPath=Join-Path $Root "out\$Mode.json"
if(Test-Path -LiteralPath $receiptPath){throw 'Receipt must be fresh'}
function Require([bool]$Condition,[string]$Message){if(!$Condition){throw $Message}}
function Sha([string]$Path){(Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()}
$r=Get-Content -Raw -LiteralPath (Join-Path $Root 'CANDIDATE.json')|ConvertFrom-Json
$beta=Join-Path $Root 'FlowMix_2.5.0-beta.1_x64-setup.exe';$stable=Join-Path $Root 'FlowMix_2.3.0_x64-setup.exe'
$regPath="HKCU:\Software\$($marker.manufacturer)\FlowMix"
$unPath='HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\FlowMix'
function Snapshot {
 $product=Get-Item -LiteralPath $regPath -ErrorAction SilentlyContinue
 $entry=Get-Item -LiteralPath $unPath -ErrorAction SilentlyContinue
 [ordered]@{
   defaultLocation=if($product){$product.GetValue('')}else{$null}
   displayVersion=if($entry){$entry.GetValue('DisplayVersion')}else{$null}
   installLocation=if($entry){$entry.GetValue('InstallLocation')}else{$null}
   uninstallString=if($entry){$entry.GetValue('UninstallString')}else{$null}
   mainBinary=if($entry){$entry.GetValue('MainBinaryName')}else{$null}
   appSha=if(Test-Path -LiteralPath $app){Sha $app}else{$null}
   appVersion=if(Test-Path -LiteralPath $app){(Get-Item -LiteralPath $app).VersionInfo.FileVersion}else{$null}
   cliSha=if(Test-Path -LiteralPath $cli){Sha $cli}else{$null}
   uninstallerExists=(Test-Path -LiteralPath $un -PathType Leaf)
   sentinelSha=if(Test-Path -LiteralPath $sentinel){Sha $sentinel}else{$null}
 }
}
function RunInstaller([string]$Exe,[string]$Arguments){
 # Wait includes the process tree; the host separately verifies actual payload and receipt.
 $p=Start-Process -FilePath $Exe -ArgumentList $Arguments -Wait -PassThru
 [int]$p.ExitCode
}
$d=[ordered]@{mode=$Mode;status='FAILED';commit=$ExpectedCommit;sid=$identity.User.Value;localAppData=$null;roamingAppData=$null;profilePath=$null;profilePreflight=$null}
function SamePath([string]$A,[string]$B){
 if([string]::IsNullOrWhiteSpace($A) -or [string]::IsNullOrWhiteSpace($B) -or $A -notmatch '^[A-Za-z]:[\\/]' -or $B -notmatch '^[A-Za-z]:[\\/]'){return $false}
 try{return [string]::Equals([IO.Path]::GetFullPath($A).TrimEnd([char]92),[IO.Path]::GetFullPath($B).TrimEnd([char]92),[StringComparison]::OrdinalIgnoreCase)}catch{return $false}
}
function AssertPlainDirectoryChain([string]$Path,[bool]$AllowMissing=$false){
 # The fixture's registered path must be a rooted drive directory, not a UNC, relative path or ADS.
 Require ($Path -match '^[A-Za-z]:[\\/]' -and $Path.Substring(2) -notmatch ':') 'fixture directory is not a rooted drive path'
 $dir=[IO.DirectoryInfo]::new([IO.Path]::GetFullPath($Path))
 $chain=[Collections.Generic.List[string]]::new()
 while($null -ne $dir){$chain.Insert(0,$dir.FullName);$dir=$dir.Parent}
 $parent=$null
 foreach($entry in $chain){
  try{$item=Get-Item -LiteralPath $entry -Force -ErrorAction Stop}
  catch [System.Management.Automation.ItemNotFoundException] {
   # Only accept a proven absent child of the previously verified plain directory.
   # Listing the parent also detects dangling links that Get-Item may not resolve.
   if(!$AllowMissing -or $null -eq $parent){throw 'fixture directory chain missing'}
   $name=[IO.Path]::GetFileName($entry.TrimEnd([char]92))
   $matches=@(Get-ChildItem -LiteralPath $parent -Force -ErrorAction Stop|Where-Object {[string]::Equals($_.Name,$name,[StringComparison]::OrdinalIgnoreCase)})
   Require ($matches.Count -eq 0) 'fixture directory name exists but cannot be resolved'
   return
  }
  Require ($item -is [IO.DirectoryInfo] -and $item.PSIsContainer -and !($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and (SamePath $item.FullName $entry)) 'fixture directory chain includes a non-plain directory'
  $parent=$entry
 }
}
try{
 # Alternate credentials can inherit the launching process environment. Before any installer,
 # validate the actual limited SID's registered profile against the Windows known folders.
 $key='HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\'+$ExpectedSid
 $registered=[Environment]::ExpandEnvironmentVariables((Get-ItemProperty -LiteralPath $key -Name ProfileImagePath).ProfileImagePath)
 Require (![string]::IsNullOrWhiteSpace($registered)) 'limited SID registered profile missing'
 $profile=[Environment]::GetFolderPath([Environment+SpecialFolder]::UserProfile)
 $originalLocal=$env:LOCALAPPDATA;$originalRoaming=$env:APPDATA;$originalProfile=$env:USERPROFILE
 $d.profilePath=$profile
 Require (SamePath $profile $registered) 'limited SID registered profile mismatch'
 if($Mode -ne 'profile'){Require (SamePath $profile $ExpectedProfile) 'limited SID profile differs from independent host preflight'}
 # Alternate-credential process may inherit the runner's USERPROFILE. Reconcile only the
 # independently authenticated fixture profile before asking the OS for known folders.
 $env:USERPROFILE=$profile
 $expectedLocal=Join-Path $registered 'AppData\Local';$expectedRoaming=Join-Path $registered 'AppData\Roaming'
 $initialLocal=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
 $initialRoaming=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData)
 $localTarget=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData,[Environment+SpecialFolderOption]::DoNotVerify)
 $roamingTarget=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData,[Environment+SpecialFolderOption]::DoNotVerify)
 $d.profilePreflight=[ordered]@{registeredMatches=$true;localMatches=$false;roamingMatches=$false;inheritedLocalMatches=(SamePath $originalLocal $expectedLocal);inheritedRoamingMatches=(SamePath $originalRoaming $expectedRoaming);inheritedProfileMatches=(SamePath $originalProfile $profile);initialLocalEmpty=[string]::IsNullOrWhiteSpace($initialLocal);initialRoamingEmpty=[string]::IsNullOrWhiteSpace($initialRoaming);unverifiedLocalMatches=(SamePath $localTarget $expectedLocal);unverifiedRoamingMatches=(SamePath $roamingTarget $expectedRoaming);initialLocalMatches=(SamePath $initialLocal $expectedLocal);initialRoamingMatches=(SamePath $initialRoaming $expectedRoaming)}
 # Never accept redirected/other-user folders, even if a default lookup fails.
 Require ($d.profilePreflight.unverifiedLocalMatches -and $d.profilePreflight.unverifiedRoamingMatches) 'known folder target differs from registered fixture profile'
 Require (($d.profilePreflight.initialLocalEmpty -or $d.profilePreflight.initialLocalMatches) -and ($d.profilePreflight.initialRoamingEmpty -or $d.profilePreflight.initialRoamingMatches)) 'default known folder target mismatch'
 # The profile root and all its ancestors must already exist and be plain directories.
 # Only beneath this authenticated profile may fresh AppData directories be absent.
 $d.profilePreflight.plainProfileChain=$false;$d.profilePreflight.plainInitialKnownFolderChains=$false
 AssertPlainDirectoryChain $profile
 $d.profilePreflight.plainProfileChain=$true
 AssertPlainDirectoryChain $expectedLocal $true;AssertPlainDirectoryChain $expectedRoaming $true
 $d.profilePreflight.plainInitialKnownFolderChains=$true
 # Only a missing already validated local/roaming directory may be created by the OS.
 $createdLocal=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData,[Environment+SpecialFolderOption]::Create)
 $d.profilePreflight.createdLocalMatches=(SamePath $createdLocal $expectedLocal)
 Require $d.profilePreflight.createdLocalMatches 'local known-folder initialization failed'
 AssertPlainDirectoryChain $createdLocal;AssertPlainDirectoryChain $expectedRoaming $true
 $createdRoaming=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData,[Environment+SpecialFolderOption]::Create)
 $d.profilePreflight.createdRoamingMatches=(SamePath $createdRoaming $expectedRoaming)
 Require $d.profilePreflight.createdRoamingMatches 'roaming known-folder initialization failed'
 # Read back the default OS result (no creation or DoNotVerify) and attest plain chains again.
 $local=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
 $roaming=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData)
 $d.localAppData=$local;$d.roamingAppData=$roaming
 $d.profilePreflight.localMatches=(SamePath $local $expectedLocal);$d.profilePreflight.roamingMatches=(SamePath $roaming $expectedRoaming)
 Require ($d.profilePreflight.localMatches -and $d.profilePreflight.roamingMatches) 'limited SID profile default known-folder readback failed'
 AssertPlainDirectoryChain $local;AssertPlainDirectoryChain $roaming
 $d.profilePreflight.plainFinalKnownFolderChains=$true
 $env:LOCALAPPDATA=$local;$env:APPDATA=$roaming
 $appDir=Join-Path $local 'FlowMix';$app=Join-Path $appDir 'flowmix.exe';$cli=Join-Path $appDir 'flowmixctl.exe';$un=Join-Path $appDir 'uninstall.exe'
 $probeDir=Join-Path $roaming 'com.flowmix.desktop';$sentinel=Join-Path $probeDir 'FlowMix-CI-Install-Sentinel.txt'

 Require ($r.source_commit -ceq $ExpectedCommit -and $r.tag -ceq 'v2.5.0-beta.1' -and !$r.updater_artifacts -and $r.cli.bundled) 'wrong candidate receipt'
 Require ((Sha $beta) -ceq $r.installer.sha256) 'candidate hash mismatch'
 Require ((Sha $stable) -ceq '7e6d637cfb756d470663404cf0181e54b941b73b3756e7f6d3a7a4a97b43216d') 'stable installer hash mismatch'
 Require (@(Get-Process flowmix -ErrorAction SilentlyContinue).Count -eq 0) 'unexpected live FlowMix app'
 if($Mode -eq 'profile'){
  # Only attest the profile; the independent host must accept this before stable setup.
  $d.status='PASS';$d|ConvertTo-Json -Depth 6|Set-Content -LiteralPath $receiptPath -Encoding UTF8
  exit 0
 }
 if($Mode -eq 'stable'){
  Require (!(Test-Path -LiteralPath $app) -and !(Test-Path -LiteralPath $cli) -and !(Test-Path -LiteralPath $sentinel)) 'fixture not fresh'
  $d.installerExit=RunInstaller $stable '/S'
  Require ($d.installerExit -eq 0) 'stable installer failed'
  New-Item -ItemType Directory -Path $probeDir -Force|Out-Null
  $marker.nonce|Set-Content -LiteralPath $sentinel -Encoding ASCII
  $d.after=Snapshot
  Require ($d.after.appVersion -ceq '2.3.0' -and $d.after.cliSha -eq $null -and $d.after.uninstallerExists) 'stable actual payload incorrect'
  Require ($d.after.displayVersion -ceq '2.3.0' -and $d.after.defaultLocation -ceq $appDir -and $d.after.installLocation.Trim('"') -ceq $appDir) 'stable actual registration incorrect'
 }elseif($Mode -eq 'denied'){
  $d.before=Snapshot
  Require ($d.before.appVersion -ceq '2.3.0' -and $d.before.sentinelSha -and !$d.before.cliSha) 'pre-denial stable missing'
  $target=Join-Path $Root 'denied';Require (@(Get-ChildItem -LiteralPath $target -Force).Count -eq 0) 'protected destination not empty'
  $testPath=Join-Path $target 'test-write.tmp';$denied=$false
  try {$handle=[IO.File]::Open($testPath,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None);$handle.Dispose()}
  catch {$errorObject=$_.Exception;while($errorObject.InnerException){$errorObject=$errorObject.InnerException};if($errorObject -is [UnauthorizedAccessException] -or $errorObject.HResult -eq -2147024891){$denied=$true}else{throw}}
  Require ($denied -and !(Test-Path -LiteralPath (Join-Path $target 'test-write.tmp'))) 'protected write did not fail as expected'
  $d.installerExit=RunInstaller $beta "/S /D=$target"
  $d.after=Snapshot
  $d.protectedEntries=@(Get-ChildItem -LiteralPath $target -Force).Count
  Require ($d.installerExit -eq 2) 'guarded installer must return explicit failure 2'
  Require ($d.protectedEntries -eq 0) 'protected path changed'
  Require (($d.before|ConvertTo-Json -Compress) -ceq ($d.after|ConvertTo-Json -Compress)) 'payload, registry, or sentinel changed after denial'
 }else{
  $d.before=Snapshot
  Require ($d.before.appVersion -ceq '2.3.0' -and !$d.before.cliSha -and $d.before.sentinelSha) 'pre-upgrade stable missing'
  $d.installerExit=RunInstaller $beta '/S'
  Require ($d.installerExit -eq 0) 'normal candidate install failed'
  $d.after=Snapshot
  Require ($d.after.appVersion -ceq '2.5.0-beta.1' -and $d.after.appSha -ceq $r.application.sha256 -and $d.after.cliSha -ceq $r.cli.sha256 -and $d.after.uninstallerExists) 'actual exact app/CLI/uninstaller incorrect'
  Require ($d.after.sentinelSha -ceq $d.before.sentinelSha -and $d.after.displayVersion -ceq '2.5.0-beta.1' -and $d.after.defaultLocation -ceq $appDir -and $d.after.installLocation.Trim('"') -ceq $appDir) 'upgrade registration or sentinel incorrect'
 }
 $d.status='PASS';$d|ConvertTo-Json -Depth 6|Set-Content -LiteralPath $receiptPath -Encoding UTF8
 exit 0
}catch{
 $d.error=$_.Exception.Message;$d|ConvertTo-Json -Depth 6|Set-Content -LiteralPath $receiptPath -Encoding UTF8
 exit 1
}

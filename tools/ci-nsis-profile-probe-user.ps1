param([Parameter(Mandatory=$true)][ValidateSet('baseline','managed','baseline-repeat')][string]$Trial,
 [Parameter(Mandatory=$true)][string]$Root,[Parameter(Mandatory=$true)][string]$ExpectedSid,
 [Parameter(Mandatory=$true)][string]$ExpectedCommit)
$ErrorActionPreference='Stop'
function Require([bool]$Condition,[string]$Code){if(!$Condition){throw $Code}}
function SamePath([string]$A,[string]$B){
 if([string]::IsNullOrWhiteSpace($A) -or [string]::IsNullOrWhiteSpace($B) -or $A -notmatch '^[A-Za-z]:[\\/]' -or $B -notmatch '^[A-Za-z]:[\\/]'){return $false}
 try{return [string]::Equals([IO.Path]::GetFullPath($A).TrimEnd([char]92),[IO.Path]::GetFullPath($B).TrimEnd([char]92),[StringComparison]::OrdinalIgnoreCase)}catch{return $false}
}
function AssertPlainDirectoryChain([string]$Path,[bool]$AllowMissing=$false){
 Require ($Path -match '^[A-Za-z]:[\\/]' -and $Path.Substring(2) -notmatch ':') 'NOT_ROOTED_PATH'
 $dir=[IO.DirectoryInfo]::new([IO.Path]::GetFullPath($Path));$chain=[Collections.Generic.List[string]]::new()
 while($null -ne $dir){$chain.Insert(0,$dir.FullName);$dir=$dir.Parent}
 $parent=$null
 foreach($entry in $chain){
  try{$item=Get-Item -LiteralPath $entry -Force -ErrorAction Stop}
  catch [System.Management.Automation.ItemNotFoundException] {
   Require ($AllowMissing -and $null -ne $parent) 'CHAIN_MISSING'
   $name=[IO.Path]::GetFileName($entry.TrimEnd([char]92))
   $matches=@(Get-ChildItem -LiteralPath $parent -Force -ErrorAction Stop|Where-Object {[string]::Equals($_.Name,$name,[StringComparison]::OrdinalIgnoreCase)})
   Require ($matches.Count -eq 0) 'UNRESOLVED_NAME'
   return
  }
  Require ($item -is [IO.DirectoryInfo] -and $item.PSIsContainer -and !($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -and (SamePath $item.FullName $entry)) 'NON_PLAIN_CHAIN'
  $parent=$entry
 }
}
$identity=[Security.Principal.WindowsIdentity]::GetCurrent()
# Guard before any state change. Receipt directory is a new, ACL-isolated fixture.
Require ($identity.User.Value -ceq $ExpectedSid -and !([Security.Principal.WindowsPrincipal]$identity).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) 'NOT_EXACT_STANDARD_SID'
$marker=Get-Content -Raw -LiteralPath (Join-Path $Root 'marker.json')|ConvertFrom-Json
Require ($marker.schema -ceq 'flowmix.nsis-profile-probe.v1' -and $marker.sid -ceq $ExpectedSid -and $marker.commit -ceq $ExpectedCommit -and $ExpectedCommit -cmatch '^[a-f0-9]{40}$' -and $marker.nonce -cmatch '^[a-f0-9]{32}$' -and (Split-Path -Leaf $Root) -ceq ('FlowMixProfileProbe-'+$marker.nonce)) 'NOT_EXACT_FIXTURE'
$receipt=Join-Path $Root "out\$Trial.json";Require (!(Test-Path -LiteralPath $receipt)) 'STALE_PROBE_RECEIPT'
$d=[ordered]@{schema='flowmix.nsis-profile-probe.v1';nonce=$marker.nonce;sid=$identity.User.Value;commit=$ExpectedCommit;trial=$Trial;status='BLOCKED';profilePath=$null;local=$null;roaming=$null;localTarget=$null;roamingTarget=$null;checks=[ordered]@{};stage='PROFILE'}
try{
 $registered=[Environment]::ExpandEnvironmentVariables((Get-ItemProperty -LiteralPath "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$ExpectedSid" -Name ProfileImagePath).ProfileImagePath)
 $profile=[Environment]::GetFolderPath([Environment+SpecialFolder]::UserProfile)
 $d.profilePath=$profile
 Require (SamePath $profile $registered) 'REGISTERED_PROFILE_MISMATCH'
 AssertPlainDirectoryChain $profile
 $el=Join-Path $registered 'AppData\Local';$er=Join-Path $registered 'AppData\Roaming'
 $d.checks.profileMatchesRegistry=$true
 $d.checks.inheritedProfileMatches=(SamePath $env:USERPROFILE $profile)
 $d.checks.inheritedLocalMatches=(SamePath $env:LOCALAPPDATA $el)
 $d.checks.inheritedRoamingMatches=(SamePath $env:APPDATA $er)
 $d.checks.userHiveLoaded=(Test-Path -LiteralPath "Registry::HKEY_USERS\$ExpectedSid")
 # Diagnostic presence flags only; no registry writes or expansion of guessed locations.
 $shell=Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders' -ErrorAction SilentlyContinue
 $d.checks.shellLocalPresent= ![string]::IsNullOrWhiteSpace($shell.'Local AppData')
 $d.checks.shellRoamingPresent= ![string]::IsNullOrWhiteSpace($shell.AppData)
 $d.stage='INITIAL_KNOWN_FOLDERS'
 $d.local=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
 $d.roaming=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData)
 $d.localTarget=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData,[Environment+SpecialFolderOption]::DoNotVerify)
 $d.roamingTarget=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData,[Environment+SpecialFolderOption]::DoNotVerify)
 $d.checks.initialLocalEmpty=[string]::IsNullOrWhiteSpace($d.local);$d.checks.initialRoamingEmpty=[string]::IsNullOrWhiteSpace($d.roaming)
 $d.checks.localTargetEmpty=[string]::IsNullOrWhiteSpace($d.localTarget);$d.checks.roamingTargetEmpty=[string]::IsNullOrWhiteSpace($d.roamingTarget)
 $d.checks.localTargetMatches=(SamePath $d.localTarget $el);$d.checks.roamingTargetMatches=(SamePath $d.roamingTarget $er)
 Require ($d.checks.localTargetMatches -and $d.checks.roamingTargetMatches) 'INVALID_KNOWN_FOLDER_TARGET'
 Require (($d.checks.initialLocalEmpty -or (SamePath $d.local $el)) -and ($d.checks.initialRoamingEmpty -or (SamePath $d.roaming $er))) 'DEFAULT_TARGET_MISMATCH'
 AssertPlainDirectoryChain $el $true;AssertPlainDirectoryChain $er $true
 $d.checks.initialPlainChains=$true
 $d.stage='DEFAULT_READBACK'
 if($Trial -in 'baseline','managed' -and ($d.checks.initialLocalEmpty -or $d.checks.initialRoamingEmpty)){
  # Only OS creation for targets independently matched to this exact disposable profile.
  $d.stage='OS_CREATE'
  $l=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData,[Environment+SpecialFolderOption]::Create)
  Require (SamePath $l $el) 'LOCAL_CREATE_MISMATCH';AssertPlainDirectoryChain $l;AssertPlainDirectoryChain $er $true
  $r=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData,[Environment+SpecialFolderOption]::Create)
  Require (SamePath $r $er) 'ROAMING_CREATE_MISMATCH';AssertPlainDirectoryChain $r
  $d.local=[Environment]::GetFolderPath([Environment+SpecialFolder]::LocalApplicationData)
  $d.roaming=[Environment]::GetFolderPath([Environment+SpecialFolder]::ApplicationData)
  $d.stage='DEFAULT_READBACK'
 }
 $d.checks.localMatches=(SamePath $d.local $el);$d.checks.roamingMatches=(SamePath $d.roaming $er)
 if($d.checks.localMatches -and $d.checks.roamingMatches){
  AssertPlainDirectoryChain $d.local;AssertPlainDirectoryChain $d.roaming
  $d.checks.finalPlainChains=$true;$d.status='PASS'
 }
}catch{$d.errorCode=$_.Exception.GetType().Name; if($_.Exception.Message -cmatch '^[A-Z_]{1,60}$'){$d.errorCode=$_.Exception.Message}}
$d|ConvertTo-Json -Depth 6|Set-Content -LiteralPath $receipt -Encoding UTF8
if($d.status -eq 'PASS'){exit 0}
exit 1

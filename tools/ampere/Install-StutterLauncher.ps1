param([Parameter(Mandatory=$true)][string]$InstallRoot)
$ErrorActionPreference = 'Stop'
$root=(Resolve-Path -LiteralPath $InstallRoot).Path
$bin=Join-Path $root 'bin'
$launch=Join-Path $bin 'launch.ps1'
$profile=Join-Path $bin 'ampere-profile.ps1'
if(Get-Process larp -ErrorAction SilentlyContinue){throw 'Close LARP normally before installing.'}
$old=[IO.File]::ReadAllText($launch)
$oldModes="'reference','memory-aware','reflex-overlap','dred-control','residency-control','copy-control','descriptor-control'"
$newModes="'reference','memory-aware','smooth','stream-budget','async-compute','reflex-overlap','world-retention','texture-cache','shadow-cache','dred-control','residency-control','copy-control','descriptor-control'"
$oldDefault='[string]$AmpereProfile = ''memory-aware'''
$newDefault='[string]$AmpereProfile = ''smooth'''
$anchor='. (Join-Path $PSScriptRoot ''ampere-profile.ps1'') -Profile $AmpereProfile'
$addition=@'
. (Join-Path $PSScriptRoot 'ampere-profile.ps1') -Profile $AmpereProfile
# Respect an explicit options.ini value. The original Series S pool is
# 3977 MiB; on Series X this is still a conservative explicit cap.
if ($opt['stream_budget'] -eq 'default' -and $AmpereProfile -in @('smooth','stream-budget')) {
    $opt['stream_budget'] = '3977'
}
'@
foreach($pair in @(@($oldModes,$newModes),@($oldDefault,$newDefault),@($anchor,$addition))){
 if([regex]::Matches($old,[regex]::Escape($pair[0])).Count -ne 1){throw 'Unrecognized installed launcher; no changes made.'}
 $old=$old.Replace($pair[0],$pair[1])
}
$source=Join-Path $PSScriptRoot 'ampere-profile.ps1'
foreach($s in @($old,[IO.File]::ReadAllText($source))){
 $tokens=$null;$errors=$null
 [System.Management.Automation.Language.Parser]::ParseInput($s,[ref]$tokens,[ref]$errors)|Out-Null
 if($errors.Count){throw ($errors|Out-String)}
}
$backup=Join-Path $root ('rollback-stutter-launch-'+(Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
New-Item -ItemType Directory -Path $backup|Out-Null
Copy-Item -LiteralPath $launch,$profile -Destination $backup
try {
 Copy-Item -LiteralPath $source -Destination $profile -Force
 [IO.File]::WriteAllText($launch,$old,[Text.UTF8Encoding]::new($true))
} catch {
 Copy-Item -LiteralPath (Join-Path $backup 'launch.ps1') -Destination $launch -Force
 Copy-Item -LiteralPath (Join-Path $backup 'ampere-profile.ps1') -Destination $profile -Force
 throw
}
"Stutter-focused profile installed; previous launcher: $backup"

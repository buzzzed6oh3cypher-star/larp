param([Parameter(Mandatory=$true)][string]$InstallRoot)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath $InstallRoot).Path
$bin=Join-Path $root 'bin'
$launch=Join-Path $bin 'launch.ps1'
$profile=Join-Path $bin 'ampere-profile.ps1'
if(Get-Process larp -ErrorAction SilentlyContinue){throw 'Close LARP before updating.'}
$s=[IO.File]::ReadAllText($launch)
$oldModes="'reference','memory-aware','smooth','stream-budget','async-compute','reflex-overlap','world-retention','texture-cache','shadow-cache','dred-control','residency-control','copy-control','descriptor-control'"
$newModes="'reference','memory-aware','smooth','stream-budget','async-compute','reflex-overlap','world-retention','texture-cache','shadow-cache','dred-control','residency-control','copy-control','descriptor-control','cpu-balanced','cpu-control','cpu-wide-2','cpu-wide-3','cpu-profile'"
$oldDefault='[string]$AmpereProfile = ''smooth'''
$newDefault='[string]$AmpereProfile = ''cpu-balanced'''
$oldBudget="@('smooth','stream-budget')"
$newBudget="@('smooth','stream-budget','cpu-balanced','cpu-control','cpu-wide-2','cpu-wide-3','cpu-profile')"
foreach($pair in @(@($oldModes,$newModes),@($oldDefault,$newDefault),@($oldBudget,$newBudget))){
 if([regex]::Matches($s,[regex]::Escape($pair[0])).Count -ne 1){throw 'Unrecognized launcher; no changes made.'}
 $s=$s.Replace($pair[0],$pair[1])
}
$source=Join-Path $PSScriptRoot 'ampere-profile.ps1'
foreach($content in @($s,[IO.File]::ReadAllText($source))){
 $tokens=$null;$errs=$null
 [System.Management.Automation.Language.Parser]::ParseInput($content,[ref]$tokens,[ref]$errs)|Out-Null
 if($errs.Count){throw ($errs|Out-String)}
}
$backup=Join-Path $root ('rollback-cpu-launch-'+(Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
New-Item -ItemType Directory -Path $backup|Out-Null
Copy-Item -LiteralPath $launch,$profile -Destination $backup
try{
 Copy-Item -LiteralPath $source -Destination $profile -Force
 [IO.File]::WriteAllText($launch,$s,[Text.UTF8Encoding]::new($true))
}catch{
 Copy-Item -LiteralPath (Join-Path $backup 'launch.ps1') -Destination $launch -Force
 Copy-Item -LiteralPath (Join-Path $backup 'ampere-profile.ps1') -Destination $profile -Force
 throw
}
"CPU-balanced profile installed. Previous launcher: $backup"

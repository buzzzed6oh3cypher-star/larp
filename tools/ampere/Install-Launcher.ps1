param([Parameter(Mandatory=$true)][string]$InstallRoot)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $InstallRoot).Path
$bin = Join-Path $root 'bin'
$launch = Join-Path $bin 'launch.ps1'
$profile = Join-Path $bin 'ampere-profile.ps1'
if (!(Test-Path -LiteralPath (Join-Path $bin 'larp.exe'))) {
    throw 'Not a LARP installation.'
}
if (Get-Process larp -ErrorAction SilentlyContinue) {
    throw 'Close LARP normally before updating launch files.'
}
$source = Join-Path $PSScriptRoot 'ampere-profile.ps1'
if (!(Test-Path -LiteralPath $source)) { throw 'Missing profile script.' }
$src = [IO.File]::ReadAllText($launch)
$original = 'param([switch]$Intro, [switch]$SeriesS)'
$replacement = @'
param(
    [switch]$Intro,
    [switch]$SeriesS,
    [ValidateSet('reference','memory-aware','reflex-overlap','dred-control','residency-control','copy-control','descriptor-control')]
    [string]$AmpereProfile = 'memory-aware'
)
'@
$anchor = '$env:LARP_D3D12_DRED = ''1'''
$invocation = '. (Join-Path $PSScriptRoot ''ampere-profile.ps1'') -Profile $AmpereProfile'
if ($src.Contains($invocation)) {
    if ((Get-FileHash -LiteralPath $profile).Hash -ne (Get-FileHash -LiteralPath $source).Hash) {
        throw 'Existing profile differs; inspect before replacing.'
    }
    'Ampere launch configuration already installed.'
    return
}
if ([regex]::Matches($src,[regex]::Escape($original)).Count -ne 1) {
    throw 'Unrecognized launcher parameter layout; no change made.'
}
if ([regex]::Matches($src,[regex]::Escape($anchor)).Count -ne 1) {
    throw 'Expected diagnostic environment anchor missing; no change made.'
}
if (Test-Path -LiteralPath $profile) { throw 'Profile already exists; inspect before replacing.' }
$updated = $src.Replace($original,$replacement).Replace($anchor,$invocation)
foreach ($text in @($updated,[IO.File]::ReadAllText($source))) {
    $tokens=$null;$errors=$null
    [System.Management.Automation.Language.Parser]::ParseInput($text,[ref]$tokens,[ref]$errors) | Out-Null
    if ($errors.Count) { throw ($errors | Out-String) }
}
$backup = Join-Path $root ('rollback-ampere-launch-' + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
New-Item -ItemType Directory -Path $backup | Out-Null
Copy-Item -LiteralPath $launch -Destination (Join-Path $backup 'launch.ps1')
Copy-Item -LiteralPath $source -Destination $profile
try {
    [IO.File]::WriteAllText($launch,$updated,[Text.UTF8Encoding]::new($true))
} catch {
    Copy-Item -LiteralPath (Join-Path $backup 'launch.ps1') -Destination $launch -Force
    Remove-Item -LiteralPath $profile -ErrorAction SilentlyContinue
    throw
}
"Installed memory-aware Ampere profile. Original launcher: $backup"

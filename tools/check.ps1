#requires -Version 5.1
[CmdletBinding(DefaultParameterSetName='Local')]
param(
    [Parameter(Mandatory,ParameterSetName='Stage')][string]$Directory,
    [Parameter(Mandatory,ParameterSetName='Stage')][string]$ExpectedVersion,
    [Parameter(Mandatory,ParameterSetName='Stage')][string]$ExpectedManifestSHA256
)
function Get-PortableFileDigest([string]$Path) {
    $handle=[IO.File]::OpenRead($Path)
    try {
        $sha=[Security.Cryptography.SHA256]::Create()
        try { return [BitConverter]::ToString($sha.ComputeHash($handle)).Replace('-','') }
        finally { $sha.Dispose() }
    } finally { $handle.Dispose() }
}
$ErrorActionPreference = 'Stop'
$expected = @('ccb-desktop.exe','ccb-archive-host.exe','ccb-archive-cli.exe','DESKTOP.md','check.ps1','THIRD-PARTY.txt')
$staged=$PSCmdlet.ParameterSetName -eq 'Stage'
if (!$staged) { $Directory=$PSScriptRoot }
$root=Get-Item -LiteralPath $Directory -Force
if (!$root.PSIsContainer -or ($root.Attributes -band 0x406)) { throw 'Unsafe directory' }
$all = @(Get-ChildItem -LiteralPath $Directory -Force)
if ($all.Count -ne ($expected.Count + 1)) {throw 'Unexpected contents. Extract the original package to an empty folder, keep personal files separate.'}
foreach ($entry in $all) {
    if ($entry.PSIsContainer -or ($entry.Attributes -band 0x406) -or ($entry.Name -cnotin ($expected + 'manifest.json'))) {throw 'Unexpected file or link in the application directory.'}
    $extra=@(Get-Item -LiteralPath $entry.FullName -Stream * -ErrorAction Stop |
        Where-Object {$_.Stream -cne ':$DATA' -and ($staged -or $_.Stream -cne 'Zone.Identifier')})
    if ($extra.Count) { throw 'Unexpected data stream' }
}
if ($staged -and (Get-PortableFileDigest (Join-Path $Directory 'manifest.json')) -cne $ExpectedManifestSHA256) { throw 'Manifest digest mismatch' }
$manifest = Get-Content -LiteralPath (Join-Path $Directory 'manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if ($manifest.scope -cne 'local-development' -or $manifest.version -cnotmatch '^CCB-win64-dev-[0-9]{8}-[0-9]{6}$' -or ($staged -and $manifest.version -cne $ExpectedVersion)) {throw 'Unexpected package version or scope'}
if ($manifest.files.Count -ne $expected.Count) { throw 'Invalid file count' }
foreach ($name in $expected) {
    $record = @($manifest.files | Where-Object { $_.name -ceq $name })
    if ($record.Count -ne 1) { throw "Manifest missing $name" }
    $item = Get-Item -LiteralPath (Join-Path $Directory $name)
    if ($item.Length -ne $record[0].size -or (Get-PortableFileDigest $item.FullName) -cne $record[0].sha256) { throw "Mismatch in $name" }
}
if ($staged) { return }
$paths=@('HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\*','HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\*','HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\*')
$wv=Get-ItemProperty -Path $paths -ErrorAction SilentlyContinue | Where-Object {$_.name -like '*WebView2*'} | Select-Object -First 1 -ExpandProperty pv
[pscustomobject]@{
    Package=$manifest.version
    VerifiedFiles=$expected.Count
    Win64=[Environment]::Is64BitOperatingSystem
    Architecture=$env:PROCESSOR_ARCHITECTURE
    WebView2=if($wv){$wv}else{'Unknown - verify runtime before opening the desktop'}
    FFmpeg='Optional, user selects trusted encoder in the capture window'
    Account='No accounts checked'
}

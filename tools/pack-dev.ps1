#requires -Version 7.0
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$release=Join-Path $root 'target\portable\release'
$version='CCB-win64-dev-'+(Get-Date -Format 'yyyyMMdd-HHmmss')
$target=Join-Path $root 'dist'
$zip=Join-Path $target ($version+'.zip')
$trustedCopy=Join-Path $target ($version+'.verify.ps1')
$extract=Join-Path $root ('target\独立 解压核验-'+$version)
foreach ($path in @($zip,($zip+'.sha256'),$trustedCopy,$extract,(Join-Path $target $version))) {
    if (Test-Path -LiteralPath $path) {throw 'Version already exists. Preserve earlier artifacts.'}
}
function Get-BytesDigest([byte[]]$Bytes) {
    $sha=[Security.Cryptography.SHA256]::Create()
    try { return [BitConverter]::ToString($sha.ComputeHash($Bytes)).Replace('-','') }
    finally { $sha.Dispose() }
}
$dir=(New-Item -ItemType Directory -Path (Join-Path $target $version)).FullName
& (Join-Path $PSScriptRoot 'notices.ps1') -OutFile (Join-Path $root 'target\THIRD-PARTY.txt') | Out-Host
$files=foreach($f in @('ccb-archive-cli.exe','ccb-archive-host.exe','ccb-desktop.exe','DESKTOP.md','check.ps1','THIRD-PARTY.txt')){
    $base=switch($f){
        'DESKTOP.md' {$root}
        'check.ps1' {$PSScriptRoot}
        'THIRD-PARTY.txt' {Join-Path $root 'target'}
        default {$release}
    }
    $src=Join-Path $base $f
    $inputFile=Get-Item -LiteralPath $src -Force
    if ($inputFile.PSIsContainer -or ($inputFile.Attributes -band 0x406) -or $inputFile.Length -le 0 -or $inputFile.Length -gt 64MB) { throw "Unsafe input $f" }
    $bytes=[IO.File]::ReadAllBytes($src)
    if ([Text.Encoding]::ASCII.GetString($bytes,0,[Math]::Min(16,$bytes.Length)).StartsWith('SQLite format 3')) {throw "Database in $f"}
    foreach($s in @([Text.Encoding]::ASCII.GetString($bytes),[Text.Encoding]::Unicode.GetString($bytes),[Text.Encoding]::Unicode.GetString($bytes,1,$bytes.Length-1))){
        if ($s -match '(?i)[a-z]:[\\/]Users[\\/]' -or $s -match '(?i)sk-(?:ant-|proj-)?[a-zA-Z0-9_-]{30,}|-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----|CCB_TEST_CUT|testsrc2=size=320|color=c=purple:size=64x64') {throw "Private or QA path in $f"}
    }
    [IO.File]::WriteAllBytes((Join-Path $dir $f),$bytes)
    [pscustomobject]@{name=$f;sha256=(Get-BytesDigest $bytes);size=$bytes.Length}
}
$json=[pscustomobject]@{version=$version;scope='local-development';files=$files} | ConvertTo-Json -Depth 4
$payload=[Text.Encoding]::UTF8.GetBytes($json)
[IO.File]::WriteAllBytes((Join-Path $dir 'manifest.json'),$payload)
& (Join-Path $PSScriptRoot 'check.ps1') -Directory $dir -ExpectedVersion $version -ExpectedManifestSHA256 (Get-BytesDigest $payload)
# Never add directory contents recursively. Include only the six inputs and their manifest.
$archive=[IO.Compression.ZipFile]::Open($zip,[IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($name in ($files.name+'manifest.json')) {
        $null=[IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive,(Join-Path $dir $name),$name,[IO.Compression.CompressionLevel]::Optimal)
    }
} finally { $archive.Dispose() }
$hash=(Get-FileHash -LiteralPath $zip).Hash
$hash | Set-Content -LiteralPath ($zip+'.sha256') -Encoding ascii
# Verify the unopened ZIP before starting any copy of the program.
$verifier=Join-Path $PSScriptRoot 'verify-package.ps1'
$pin=@{Archive=$zip;ExpectedSHA256=$hash;ExpectedVersion=$version}
& $verifier @pin -InstalledDirectory $dir | Out-Host
[IO.File]::Copy($verifier,$trustedCopy,$false)
$null=New-Item -ItemType Directory -Path $extract
[IO.Compression.ZipFile]::ExtractToDirectory($zip,$extract)
& $verifier @pin -InstalledDirectory $extract | Out-Host
& (Join-Path $extract 'check.ps1')
& (Join-Path $PSScriptRoot 'smoke.ps1') -BinDir $extract
& (Join-Path $PSScriptRoot 'check-permissions.ps1') -BinDir $extract
& (Join-Path $PSScriptRoot 'native-check.ps1') -BinDir $extract
if((Get-FileHash -LiteralPath $zip).Hash -cne $hash){throw 'Sealed ZIP changed during checks'}
& $verifier @pin -InstalledDirectory $extract | Out-Host
& $verifier @pin -InstalledDirectory $dir | Out-Host
Write-Output "$hash $zip"

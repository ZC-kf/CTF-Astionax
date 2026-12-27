#requires -Version 5.1
# Verify from a trusted copy of this script. Never execute or extract packaged files.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Archive,
    [Parameter(Mandatory)][ValidatePattern('^[a-fA-F0-9]{64}$')][string]$ExpectedSHA256,
    [ValidatePattern('^CCB-win64-dev-[0-9]{8}-[0-9]{6}$')][string]$ExpectedVersion,
    [ValidateNotNullOrEmpty()][string]$InstalledDirectory
)
$ErrorActionPreference = 'Stop'
function Get-PortableFileDigest([string]$Path) {
    $handle=[IO.File]::OpenRead($Path)
    try {
        $sha=[Security.Cryptography.SHA256]::Create()
        try { return [BitConverter]::ToString($sha.ComputeHash($handle)).Replace('-','') }
        finally { $sha.Dispose() }
    } finally { $handle.Dispose() }
}
Add-Type -AssemblyName System.IO.Compression
$files = @('ccb-archive-cli.exe','ccb-archive-host.exe','ccb-desktop.exe','DESKTOP.md','check.ps1','THIRD-PARTY.txt')
$source = Get-Item -LiteralPath $Archive -Force
if ($source.PSIsContainer -or ($source.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Select a regular package file.' }
$stream = [IO.File]::Open($source.FullName,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
try {
    if ($stream.Length -gt 128MB) { throw 'Archive exceeds the workstation package limit.' }
    $outer=[Security.Cryptography.SHA256]::Create()
    try {
        $hash=[BitConverter]::ToString($outer.ComputeHash($stream)).Replace('-','')
    } finally {$outer.Dispose()}
    if ($hash -ne $ExpectedSHA256) { throw 'Archive SHA-256 mismatch.' }
    $stream.Position=0
    $zip=[IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Read,$true)
    try {
        if ($zip.Entries.Count -ne $files.Count + 1) { throw 'Unexpected number of archive entries.' }
        $seen=@{}
        foreach($entry in $zip.Entries) {
            $name=$entry.FullName
            if ($name -cnotin ($files + 'manifest.json') -or $seen.ContainsKey($name)) { throw 'Unexpected, nested or duplicate archive entry.' }
            $kind=($entry.ExternalAttributes -shr 16) -band 0xf000
            if (($kind -ne 0 -and $kind -ne 0x8000) -or ($entry.ExternalAttributes -band 0x416)) { throw 'Hidden, system, directory or link entry.' }
            if ($entry.Length -le 0 -or $entry.Length -gt 64MB) { throw 'Invalid archive entry size.' }
            $seen[$name]=$entry
        }
        if (!$seen.ContainsKey('manifest.json')) { throw 'Missing package manifest.' }
        $results=@{}
        foreach($name in ($files+'manifest.json')) {
            $entry=$seen[$name]
            if (!$entry) {throw 'Missing required entry.'}
            $isManifest=$name -ceq 'manifest.json'
            if ($isManifest -and $entry.Length -gt 64KB) { throw 'Manifest exceeds size limit.' }
            $inputStream=$entry.Open()
            $algo=[Security.Cryptography.SHA256]::Create()
            $manifestBytes=[IO.MemoryStream]::new()
            try {
                $buf=New-Object byte[] 65536
                $count=0L
                while(($n=$inputStream.Read($buf,0,$buf.Length)) -gt 0){
                    $count+=$n
                    if ($count -gt $entry.Length) {throw 'Entry exceeds declared length.'}
                    $null=$algo.TransformBlock($buf,0,$n,$buf,0)
                    if ($isManifest) { $manifestBytes.Write($buf,0,$n) }
                }
                if ($count -ne $entry.Length) {throw 'Entry shorter than declared length.'}
                $null=$algo.TransformFinalBlock($buf,0,0)
                $results[$name]=[BitConverter]::ToString($algo.Hash).Replace('-','')
                if ($isManifest) {
                    $raw=[Text.UTF8Encoding]::new($false,$true).GetString($manifestBytes.ToArray())
                    # The publisher writes a finite ASCII schema. Validate before parsing so
                    # duplicate names, string-valued sizes and unlisted fields cannot disappear.
                    $entryPattern='\{\s*"name"\s*:\s*"[A-Za-z0-9._-]+"\s*,\s*"sha256"\s*:\s*"[A-F0-9]{64}"\s*,\s*"size"\s*:\s*[1-9][0-9]{0,7}\s*\}'
                    $schema='\A\s*\{\s*"version"\s*:\s*"CCB-win64-dev-[0-9]{8}-[0-9]{6}"\s*,\s*"scope"\s*:\s*"local-development"\s*,\s*"files"\s*:\s*\[\s*'+$entryPattern+'(?:\s*,\s*'+$entryPattern+'){5}\s*\]\s*\}\s*\z'
                    if ($raw -cnotmatch $schema) {throw 'Invalid manifest schema.'}
                    $manifest=$raw | ConvertFrom-Json
                }
            } finally {
                $manifestBytes.Dispose()
                $algo.Dispose()
                $inputStream.Dispose()
            }
        }
        if ($manifest.scope -cne 'local-development' -or $manifest.version -cnotmatch '^CCB-win64-dev-[0-9]{8}-[0-9]{6}$' -or $manifest.files.Count -ne $files.Count) {throw 'Unrecognized development manifest.'}
        foreach ($name in $files) {
            $item=@($manifest.files | Where-Object {$_.name -ceq $name})
            if ($item.Count -ne 1 -or $item[0].size -ne $seen[$name].Length -or $item[0].sha256 -cne $results[$name]) {throw "Manifest mismatch in $name"}
        }
        if (($ExpectedVersion -and $ExpectedVersion -cne $manifest.version) -or
            ($source.BaseName -match '^CCB-win64-dev-[0-9]{8}-[0-9]{6}$' -and $source.BaseName -cne $manifest.version)) {
            throw 'Version mismatch.'
        }
        $verified=0
        if ($InstalledDirectory) {
            $root=Get-Item -LiteralPath $InstalledDirectory -Force
            if (!$root.PSIsContainer -or $root.PSProvider.Name -ne 'FileSystem' -or
                    ($root.Attributes -band 0x406)) {throw 'Unsafe installation directory.'}
            $entries=@(Get-ChildItem -LiteralPath $root.FullName -Force)
            if ($entries.Count -ne $seen.Count) {throw 'Unexpected installation contents.'}
            foreach ($item in $entries) {
                $file=$item.Name
                if ($item.PSIsContainer -or ($item.Attributes -band 0x406) -or
                    $file -cnotin ($files+'manifest.json')) {throw 'Unsafe installation entry.'}
                if ($item.Length -ne $seen[$file].Length) {throw "Installation size mismatch: $file"}
                $named=@(Get-Item -LiteralPath $item.FullName -Stream * -Force -ErrorAction Stop |
                    Where-Object {$_.Stream -cne ':$DATA' -and $_.Stream -cne 'Zone.Identifier'})
                if ($named.Count) {throw "Unexpected data stream: $file"}
                $actual=Get-PortableFileDigest $item.FullName
                if ($actual -cne $results[$file]) {throw "Installation hash mismatch: $file"}
                $verified++
            }
        }
        [pscustomobject]@{
            Package=$manifest.version
            SHA256=$hash
            VerifiedFiles=$files.Count
            InstalledFiles=$verified
            Scope=$manifest.scope
            Extracted=$false
            Executed=$false
        }
    } finally { $zip.Dispose() }
} finally { $stream.Dispose() }

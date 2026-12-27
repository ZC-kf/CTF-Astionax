#requires -Version 7.0
param([Parameter(Mandatory)][string]$OutFile)
$ErrorActionPreference='Stop'
$root=(Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
Push-Location -LiteralPath $root
try {
    $licDir=Join-Path $PSScriptRoot 'licenses'
    $sources=Get-Content -LiteralPath (Join-Path $licDir 'sources.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    $manifest=cargo metadata --format-version 1 --locked --offline --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json
    if($LASTEXITCODE){throw 'cargo metadata failed'}
    $packages=@(
        foreach($pkg in $manifest.packages) {
            if (!$pkg.source){continue}
            [pscustomobject]@{name='cargo/'+$pkg.name;version=$pkg.version;license=$pkg.license;folder=(Split-Path -Path $pkg.manifest_path)}
        }
        $npm=Get-Content -Raw -LiteralPath ui\package-lock.json | ConvertFrom-Json -AsHashtable
        foreach($key in $npm.packages.Keys) {
            $pkg=$npm.packages[$key]
            if (!$key -or $pkg.dev){continue}
            [pscustomobject]@{name='npm/'+$key.Substring(13);version=$pkg.version;license=$pkg.license;folder=(Join-Path $root ('ui/'+$key))}
        }
    )
    $b=[Text.StringBuilder]::new()
    $null=$b.AppendLine('Third-party inventory / Windows development build')
    $null=$b.AppendLine('Includes Cargo build-time dependencies and npm runtime packages. Declarations and available texts are collected from local packages and pinned upstream files. SHA-256 references identify source files, before whitespace trimming. This inventory is not a distribution clearance.')
    $texts=@{}
    $missing=@()
    $filled=0
    foreach($row in ($packages|Sort-Object name,version)){
        $refs=@()
        foreach($file in (Get-ChildItem -LiteralPath $row.folder -File | Where-Object {$_.Name -match '^(LICENSE|LICENCE|COPYING|NOTICE)([._-].*)?$' -and $_.Length -lt 200000})){
            $txt=[IO.File]::ReadAllText($file.FullName).Trim()
            $sha=(Get-FileHash -LiteralPath $file.FullName).Hash
            if (!$texts.ContainsKey($sha)){$texts[$sha]=$txt}
            $refs+=$sha
        }
        $origins=@()
        if(!$refs.Count -and $row.name.StartsWith('cargo/')){
            $crate=$row.name.Substring(6)
            $vcs=Get-Content -LiteralPath (Join-Path $row.folder '.cargo_vcs_info.json') -Raw | ConvertFrom-Json
            $record=@($sources | Where-Object {$_.commit -ceq $vcs.git.sha1 -and $_.crates -ccontains $crate})
            if($record.Count -eq 1){
                foreach($file in $record[0].files) {
                    if ($file.file -cnotmatch '^([a-f0-9]{40}|mpl-2\.0)\.txt$'){throw 'Invalid notice filename'}
                    $local=Join-Path $licDir $file.file
                    $sha=(Get-FileHash -LiteralPath $local).Hash
                    if ($sha -cne $file.hash){throw "Incorrect upstream file for $crate"}
                    $texts[$sha]=[IO.File]::ReadAllText($local).Trim()
                    $refs+=$sha
                    $origins+="https://github.com/$($record[0].repo)/blob/$($record[0].commit)/$($file.name)"
                }
                if($record[0].note){$origins+=$record[0].note}
                $filled++
            }
        }
        if(!$refs.Count){$missing+=$row.name}
        $null=$b.AppendLine("$($row.name) $($row.version) | $($row.license) | $($refs -join ', ')")
        foreach ($origin in $origins){$null=$b.AppendLine("  Source $origin")}
    }
    if($missing.Count){throw "Missing license texts for $($missing -join ', ')"}
    foreach($sha in ($texts.Keys|Sort-Object)){
        $null=$b.AppendLine().AppendLine("---- $sha ----").AppendLine($texts[$sha])
    }
    [IO.File]::WriteAllText([IO.Path]::GetFullPath($OutFile),$b.ToString(),[Text.UTF8Encoding]::new($false))
    [pscustomobject]@{packages=$packages.Count;deduplicated_texts=$texts.Count;supplemented=$filled;missing=$missing.Count}
}finally{Pop-Location}

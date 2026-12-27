#requires -Version 7.0
# Only applies test ACEs to a freshly created, isolated staging directory.
param([Parameter(Mandatory)][string]$BinDir)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$false
$exe=(Resolve-Path -LiteralPath (Join-Path $BinDir 'ccb-archive-cli.exe')).Path
$base=[IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$leaf='ccb-permission-'+[guid]::NewGuid().ToString('N')
$dir=(New-Item -ItemType Directory -Path (Join-Path $base $leaf)).FullName
$work=Join-Path $dir 'isolated'
$src=Join-Path $dir 'input.txt'
function Invoke-LocalPermissionCheck {
    $out=& $exe @args
    if ($LASTEXITCODE -ne 0){throw "Failed step $($args[0])"}
    return $out|ConvertFrom-Json
}
try {
    [IO.File]::WriteAllText($src,"temporary note")
    $null=Invoke-LocalPermissionCheck init $work
    $null=Invoke-LocalPermissionCheck contest $work c local
    $null=Invoke-LocalPermissionCheck task $work c t local local
    $null=Invoke-LocalPermissionCheck import $work c t note $src orig 0
    $before=Invoke-LocalPermissionCheck status $work c t
    $staging=Join-Path $work 'staging'
    $sid=[Security.Principal.WindowsIdentity]::GetCurrent().User
    $original=Get-Acl -LiteralPath $staging
    foreach($right in @('CreateFiles, CreateDirectories','CreateDirectories','CreateFiles')){
        $acl=Get-Acl -LiteralPath $staging
        $rule=[Security.AccessControl.FileSystemAccessRule]::new($sid,[Security.AccessControl.FileSystemRights]$right,[Security.AccessControl.AccessControlType]::Deny)
        if($right -eq 'CreateFiles'){
            $rule=[Security.AccessControl.FileSystemAccessRule]::new($sid,[Security.AccessControl.FileSystemRights]::CreateFiles,[Security.AccessControl.InheritanceFlags]::ContainerInherit,[Security.AccessControl.PropagationFlags]::InheritOnly,[Security.AccessControl.AccessControlType]::Deny)
        }
        $acl.AddAccessRule($rule)
        try {
            Set-Acl -LiteralPath $staging -AclObject $acl
            $fault=Invoke-LocalPermissionCheck preflight $work
            $null=& $exe import $work c t note $src retry 1 2>$null
            if($LASTEXITCODE -eq 0){throw "Test permission restriction ineffective: $right"}
            $readback=Invoke-LocalPermissionCheck status $work c t
            if($readback.head -cne $before.head -or $readback.revision -ne 1){throw 'Prior revision changed'}
            Write-Output "Denied $right. Existing task intact, failed write, preflight write_ok=$($fault.write_ok)"
            if($fault.write_ok -or !$fault.index_ok -or $fault.staging -ne 0){throw 'Preflight did not reflect effective permissions'}
        } finally {
            Set-Acl -LiteralPath $staging -AclObject $original
        }
    }
    $pending=Invoke-LocalPermissionCheck preflight $work
    if($pending.staging -ne 1 -or !$pending.write_ok -or $pending.issues.Count -lt 1){throw 'Interrupted staging not reported'}
    $null=Invoke-LocalPermissionCheck import $work c t note $src retry 1
    $check=Invoke-LocalPermissionCheck preflight $work
    if(!$check.write_ok -or !$check.index_ok -or $check.records -ne 2){throw 'Recovery or retry failed'}
    Write-Output 'Original ACL restored, retry and independent readback passed.'
} finally {
    if([IO.Path]::GetFullPath($dir) -ceq (Join-Path $base $leaf) -and $leaf -cmatch '^ccb-permission-[a-f0-9]{32}$' -and !((Get-Item -LiteralPath $dir).Attributes -band [IO.FileAttributes]::ReparsePoint)){
        Remove-Item -LiteralPath $dir -Recurse -Force
    }
}

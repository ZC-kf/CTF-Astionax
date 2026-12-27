#requires -Version 7.0
param([switch]$Keep,[string]$BinDir=(Join-Path $PSScriptRoot '..\target\release'))
$ErrorActionPreference = 'Stop'
# CLI 输出为 UTF-8；重定向管道下 PowerShell 默认按控制台代码页解码会乱码，这里显式设为 UTF-8。
$OutputEncoding=[Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$exe = (Resolve-Path -LiteralPath (Join-Path $BinDir 'ccb-archive-cli.exe')).Path
$base = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$leaf = 'ccb-archive-check-' + [guid]::NewGuid().ToString('N')
$dir = (New-Item -ItemType Directory -Path (Join-Path $base $leaf)).FullName
function Invoke-ArchiveCheck {
    $raw = & $exe @args
    if ($LASTEXITCODE -ne 0) { throw "Failed command $($args[0])" }
    return ($raw | ConvertFrom-Json)
}
Push-Location -LiteralPath $dir
try {
    $root = '比赛 档案'
    Set-Content -LiteralPath '复核意见.txt' -Value '核查归档材料时间范围。'
    Set-Content -LiteralPath '回执记录.txt' -Value '仅用于验证文件归档功能。'
    $null = Invoke-ArchiveCheck init $root
    $null = Invoke-ArchiveCheck contest $root check '本机归档验收'
    $null = Invoke-ArchiveCheck task $root check a 材料核查 '单题资料复核'
    $null = Invoke-ArchiveCheck task $root check b 材料核查 '材料尚未登记'
    $null = Invoke-ArchiveCheck review $root check a in-review 复核意见.txt note1 0
    $null = Invoke-ArchiveCheck receipt $root check a phase-1 unknown 回执记录.txt r1 1
    Set-Content -LiteralPath '用量.json' -Value '{"provider":"local","account":"test","request_id":"req-1","model":"test","tokens":321,"cost":{"basis":"actual","currency":"CNY","micros":16500}}'
    $null = Invoke-ArchiveCheck usage $root check a 用量.json u1 2
    $bill = Invoke-ArchiveCheck usage-summary $root check
    if ($bill.tokens -ne 321 -or $bill.actual_micros.CNY -ne 16500) { throw 'Usage mismatch' }
    $before = Invoke-ArchiveCheck status $root check a
    if ($before.revision -ne 3 -or !$before.needs_receipt_review) { throw 'Wrong status' }
    Rename-Item -LiteralPath (Join-Path $root 'database') -NewName 'previous-index'
    $rebuilt = Invoke-ArchiveCheck rebuild $root
    $after = Invoke-ArchiveCheck status $root check a
    if ($before.head -ne $after.head -or $rebuilt.rebuilt_tasks -ne 2) { throw 'Rebuild mismatch' }
    $report = Invoke-ArchiveCheck report $root check '复核报告.html'
    if ($report.tasks -ne 2 -or $report.needs_review -ne 1 -or $report.integrity_issues -ne 0) { throw 'Wrong report' }
    $wp = Invoke-ArchiveCheck wp-file $root check a $after.head '私人核对页.html'
    if ((Get-FileHash -LiteralPath '私人核对页.html').Hash -ne $wp.sha256 -or $wp.screenshots -ne 0){ throw 'Wrong WP digest or count' }
    $copy = Invoke-ArchiveCheck export $root check a '单题副本'
    $id = (Invoke-ArchiveCheck identity $root).workspace_id
    $diagnostics = Invoke-ArchiveCheck preflight $root
    if (!$diagnostics.write_ok -or !$diagnostics.index_ok -or $diagnostics.records -ne 3) {throw 'Workspace preflight failed'}
    $private = Invoke-ArchiveCheck backup $root '整库快照'
    Rename-Item -LiteralPath $root -NewName '已关闭'
    $proof = Invoke-ArchiveCheck verify-backup '整库快照' $private.manifest_sha256
    $restored = Invoke-ArchiveCheck restore-backup '整库快照' $private.manifest_sha256 '恢复档案'
    $reopened = Invoke-ArchiveCheck status '恢复档案' check a
    if ($proof.workspace_id -ne $id -or $restored.workspace_id -ne $id -or $restored.rebuilt_tasks -ne 2 -or $reopened.head -ne $before.head) { throw 'Private recovery mismatch' }
    if ((Invoke-ArchiveCheck identity '已关闭').workspace_id -ne $id -or (Invoke-ArchiveCheck status '已关闭' check a).head -ne $before.head) { throw 'Relocated identity or history mismatch' }
    $snapshot=Invoke-ArchiveCheck snapshot '已关闭' check a
    if ($snapshot.timeline.head -ne $before.head -or $snapshot.tasks.Count -ne 2){throw 'Combined snapshot mismatch'}
    $verified = Invoke-ArchiveCheck verify-export '单题副本' $copy.manifest_sha256
    if ($verified.verified_files -ne 7) { throw 'Wrong file count' }
    [pscustomobject]@{ tasks=$report.tasks; backup_files=$proof.verified_files; restored=$restored.rebuilt_tasks; recovered=$rebuilt.rebuilt_tasks; verified=$verified.verified_files; report=if ($Keep) { Join-Path $dir '复核报告.html' } } | ConvertTo-Json
} finally {
    Pop-Location
    if (!$Keep -and [IO.Path]::GetFullPath($dir) -eq (Join-Path $base $leaf) -and $leaf -cmatch '^ccb-archive-check-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $dir -Recurse -Force
    }
}

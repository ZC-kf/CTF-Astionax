#requires -Version 7.0
param([string]$BinDir=(Join-Path $PSScriptRoot '..\target\release'))
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices; public static class TrayCheck{[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);}'
$bin=(Resolve-Path -LiteralPath (Join-Path $BinDir 'ccb-desktop.exe')).Path
if(Get-Process -Name ccb-desktop -ErrorAction SilentlyContinue){throw 'Close the current desktop instance before this isolated check.'}
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--force-renderer-accessibility'
$profileDir=Join-Path ([IO.Path]::GetTempPath()) ('ccb-webview-qa-'+[guid]::NewGuid().ToString('N'))
$env:WEBVIEW2_USER_DATA_FOLDER=$profileDir
$dataDir=Join-Path ([IO.Path]::GetTempPath()) ('ccb-native-data-'+[guid]::NewGuid().ToString('N'))
$env:CCB_DATA_ROOT=$dataDir
$native=Start-Process -FilePath $bin -WindowStyle Hidden -PassThru
function Get-VerifiedWindow {
    $end=(Get-Date).AddSeconds(20)
    do{
        $native.Refresh()
        if($native.HasExited){throw "Desktop exited $($native.ExitCode)"}
        if($native.MainWindowHandle -ne [IntPtr]::Zero){
            $window=[Windows.Automation.AutomationElement]::FromHandle($native.MainWindowHandle)
            $names=$window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)|ForEach-Object {$_.Current.Name}
            if(($names -contains '打开工作区' -and $names -contains '新建工作区') -or ($names -contains '总览' -and $names -contains '新建赛事')){return $window}
        }
        Start-Sleep -Milliseconds 250
    }while ((Get-Date) -lt $end)
    throw "Missing embedded UI, returned $($names -join ',')"
}
try {
    $win=Get-VerifiedWindow
    Write-Output "Embedded WebView2 home controls present"
    $initialHandle=$native.MainWindowHandle
    $second=Start-Process -FilePath $bin -WindowStyle Hidden -PassThru
    if(!$second.WaitForExit(10000)){throw 'Secondary process did not exit'}
    $win=Get-VerifiedWindow
    Write-Output 'Single-instance second launch exits and leaves the first window visible'
    if(!$native.CloseMainWindow()){throw 'Window close failed'}
    Start-Sleep -Milliseconds 750
    $native.Refresh()
    if(!$native.HasExited){throw "Idle close should exit, still running title=$($native.MainWindowTitle) handle=$($native.MainWindowHandle)"}
    Write-Output 'Idle close exits cleanly (recording phase guard is covered by Rust tests)'
    $rec=Start-Process -FilePath $bin -ArgumentList '--recorder' -WindowStyle Hidden -PassThru
    $end=(Get-Date).AddSeconds(16)
    $loaded=$false
    do {
        Start-Sleep -Milliseconds 250
        $rec.Refresh()
        if($rec.HasExited){throw 'Recorder process exited'}
        if($rec.MainWindowHandle -eq [IntPtr]::Zero){continue}
        $window=[Windows.Automation.AutomationElement]::FromHandle($rec.MainWindowHandle)
        $controls=$window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
        $start=$controls|Where-Object {$_.Current.Name -eq '开始录像（屏幕 + 前置摄像头）'}|Select-Object -First 1
        if($start -and !$start.Current.IsEnabled -and ($controls.Current.Name -contains '核验已有录像') -and ($controls.Current.Name -contains '刷新设备') -and ($controls.Current.Name -contains '前置摄像头')){$loaded=$true;break}
    }while ((Get-Date) -lt $end)
    if(!$loaded){throw "Recorder UI controls unavailable: $($controls.Current.Name -join ',')"}
    $native.Kill()
    $native.WaitForExit()
    Start-Sleep -Milliseconds 500
    $rec.Refresh()
    if($rec.HasExited){throw 'Recorder closed with UI'}
    if(!$rec.CloseMainWindow() -or !$rec.WaitForExit(5000)){throw 'Idle recorder failed to exit'}
    Write-Output 'Independent recorder controls (screen+camera), disabled start and UI exit isolation passed'
} finally {
    if($rec -and !$rec.HasExited){$rec.Kill();$rec.WaitForExit()}
    if(!$native.HasExited){$native.Kill(); $native.WaitForExit()}
    if ($second -and !$second.HasExited){$second.Kill(); $second.WaitForExit()}
    Start-Sleep -Milliseconds 750
    Get-CimInstance Win32_Process -Filter "Name='ccb-archive-host.exe'" | Where-Object { $_.CommandLine -like "*$dataDir*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 300
    if((Test-Path -LiteralPath $dataDir) -and [IO.Path]::GetDirectoryName($dataDir) -eq ([IO.Path]::GetTempPath()).TrimEnd('\') -and [IO.Path]::GetFileName($dataDir) -match '^ccb-native-data-[a-f0-9]{32}$'){
        Remove-Item -LiteralPath $dataDir -Force -Recurse -ErrorAction Continue
    }
    if((Test-Path -LiteralPath $profileDir) -and [IO.Path]::GetDirectoryName($profileDir) -eq ([IO.Path]::GetTempPath()).TrimEnd('\') -and [IO.Path]::GetFileName($profileDir) -match '^ccb-webview-qa-[a-f0-9]{32}$'){
        Remove-Item -LiteralPath $profileDir -Force -Recurse -ErrorAction Continue
    }
}

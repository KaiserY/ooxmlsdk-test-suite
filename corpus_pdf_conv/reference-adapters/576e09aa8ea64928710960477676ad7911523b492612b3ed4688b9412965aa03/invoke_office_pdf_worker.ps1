[CmdletBinding()]
param(
    [string]$CorpusRoot,
    [string]$PlanFile,
    [string]$OutputRoot,
    [string]$ProcessIdFile,
    [int]$TimeoutSeconds = 120,
    [string]$RestoreSnapshot
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Text;
using System.Runtime.InteropServices;
public static class OwnedWindowProbe {
 delegate bool EnumProc(IntPtr h,IntPtr data);
 [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc fn,IntPtr data);
 [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent,EnumProc fn,IntPtr data);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out uint pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h,StringBuilder text,int n);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr h,StringBuilder text,int n);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr h,uint msg,IntPtr size,StringBuilder text,uint flags,uint timeout,out IntPtr result);
 public static string[] Read(int[] ids) {
  var result=new List<string>();
  EnumProc read=(h,d)=>{uint pid;GetWindowThreadProcessId(h,out pid);if(Array.IndexOf(ids,(int)pid)<0)return true;var text=new StringBuilder(2048);var cls=new StringBuilder(128);GetWindowTextW(h,text,text.Capacity);GetClassNameW(h,cls,cls.Capacity);if(cls.ToString().StartsWith("RICHEDIT")){IntPtr messageResult;SendMessageTimeoutW(h,13,new IntPtr(text.Capacity),text,2,1000,out messageResult);}result.Add(pid+"\t"+h.ToInt64().ToString("X")+"\t"+cls+"\t"+text);return true;};
  EnumWindows((h,d)=>{uint pid;GetWindowThreadProcessId(h,out pid);if(Array.IndexOf(ids,(int)pid)>=0){read(h,d);EnumChildWindows(h,read,d);}return true;},IntPtr.Zero);
  return result.ToArray();
 }
}
'@

. (Join-Path $PSScriptRoot 'office_pdf_environment.ps1')
if ($RestoreSnapshot) {
    if (Test-Path -LiteralPath $RestoreSnapshot) {
        Restore-OfficeLanguageSnapshot (Get-Content -LiteralPath $RestoreSnapshot -Raw | ConvertFrom-Json)
    }
    exit 0
}
if ($TimeoutSeconds -le 0) { throw 'TimeoutSeconds must be positive.' }
if (@(Get-Process WINWORD,EXCEL,POWERPNT -ErrorAction SilentlyContinue).Count) {
    throw 'Close existing Office applications before running the serial campaign.'
}
$records = @(Get-Content -LiteralPath $PlanFile | Where-Object { $_.Trim() } | ForEach-Object { $_ | ConvertFrom-Json })
if ($records.Count -ne 1 -or $records[0].schema_version -ne 2) {
    throw 'The environment-controlled worker requires exactly one schema-2 record.'
}
$record = $records[0]
$workerRoot = Split-Path -Parent $PlanFile
$snapshotPath = Join-Path $workerRoot 'office-language-snapshot.json'
$snapshot = Get-OfficeLanguageSnapshot
$snapshot | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $snapshotPath -Encoding utf8
$worker = $null
$workerExit = 1
try {
    Set-OfficeUiLanguage $record.environment.ui_language
    $start = [Diagnostics.ProcessStartInfo]::new()
    $start.FileName = Join-Path $PSHOME 'pwsh.exe'
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($argument in @('-NoProfile','-NonInteractive','-STA','-ExecutionPolicy','Bypass',
        '-File',(Join-Path $PSScriptRoot 'probe_office_pdf_options.ps1'),
        '-CorpusRoot',$CorpusRoot,'-PlanFile',$PlanFile,'-OutputRoot',$OutputRoot,
        '-ProcessIdFile',$ProcessIdFile)) { $start.ArgumentList.Add($argument) }
    $worker = [Diagnostics.Process]::Start($start)
    [IO.File]::WriteAllText((Join-Path $workerRoot 'controller-child-process-id.txt'),[string]$worker.Id)
    $stdout = $worker.StandardOutput.ReadToEndAsync()
    $stderr = $worker.StandardError.ReadToEndAsync()
    $probeWait = [Diagnostics.Stopwatch]::StartNew()
    $probeTimedOut = $false
    $probeTick = 0
    while (-not $worker.WaitForExit(1000)) {
        $probeTick += 1
        if ($probeTick % 10 -eq 0 -and $ProcessIdFile -and (Test-Path -LiteralPath $ProcessIdFile)) {
            try {
                $probeWordPid = [int](Get-Content -LiteralPath $ProcessIdFile -Raw)
                $probeWordProcess = Get-Process -Id $probeWordPid -ErrorAction Stop
                $probeRead = [ordered]@{seconds=$probeWait.Elapsed.TotalSeconds;pid=$probeWordPid;cpu=$probeWordProcess.CPU;responding=$probeWordProcess.Responding;windows=@([OwnedWindowProbe]::Read([int[]]@($probeWordPid)))}
                $probeLine = $probeRead | ConvertTo-Json -Depth 8 -Compress
                [IO.File]::AppendAllText((Join-Path $workerRoot 'owned-window-observations.jsonl'),$probeLine+[Environment]::NewLine)
            } catch {
                [IO.File]::AppendAllText((Join-Path $workerRoot 'observer-errors.log'),($_ | Out-String))
            }
        }
        if ($probeWait.Elapsed.TotalSeconds -ge $TimeoutSeconds) {
            $worker.Kill($true)
            $worker.WaitForExit()
            $probeTimedOut = $true
            break
        }
    }
    $workerExit = if ($probeTimedOut) {124} else {$worker.ExitCode}
    [IO.File]::WriteAllText((Join-Path $workerRoot 'office-stdout.log'),$stdout.GetAwaiter().GetResult())
    [IO.File]::WriteAllText((Join-Path $workerRoot 'office-stderr.log'),$stderr.GetAwaiter().GetResult())
    if ($workerExit -ne 0) {
        Write-Output (Get-Content (Join-Path $workerRoot 'office-stderr.log') -Raw)
        Write-Output "Office worker exit code: $workerExit"
    }
} finally {
    if ($null -ne $worker) {
        if (-not $worker.HasExited) { $worker.Kill($true); $worker.WaitForExit() }
        $worker.Dispose()
    }
    if ($ProcessIdFile -and (Test-Path -LiteralPath $ProcessIdFile)) {
        $officePid = [int](Get-Content -LiteralPath $ProcessIdFile -Raw)
        $officeProcess = Get-Process -Id $officePid -ErrorAction SilentlyContinue
        if ($null -ne $officeProcess -and $officeProcess.ProcessName -in @('WINWORD','EXCEL','POWERPNT')) {
            Stop-Process -Id $officePid -Force
        }
    }
    Restore-OfficeLanguageSnapshot $snapshot
    [IO.File]::WriteAllText((Join-Path $workerRoot 'environment-restored.json'),'{"restored":true}')
}
exit $workerExit

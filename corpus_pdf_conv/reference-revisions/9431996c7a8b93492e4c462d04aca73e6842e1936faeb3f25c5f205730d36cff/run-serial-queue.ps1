[CmdletBinding()]
param(
  [string]$SuiteScripts = (Join-Path $PSScriptRoot 'adapter'),
  [string]$Pwsh = 'C:\Program Files\PowerShell\7\pwsh.exe',
  [int[]]$CaseIndices = @(0..1)
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $CaseIndices.Count -or @($CaseIndices | Sort-Object -Unique).Count -ne $CaseIndices.Count -or @($CaseIndices | Where-Object { $_ -lt 0 -or $_ -gt 1 }).Count) { throw 'CaseIndices must be a nonempty unique subset of 0 through 1.' }
foreach ($probeFile in Get-ChildItem -LiteralPath $SuiteScripts -Filter '*.ps1') {
  $probeTokens=$null;$probeErrors=$null
  [System.Management.Automation.Language.Parser]::ParseFile($probeFile.FullName,[ref]$probeTokens,[ref]$probeErrors) | Out-Null
  if (@($probeErrors).Count) {throw ($probeErrors | Out-String)}
}
Add-Type -Path (Join-Path $SuiteScripts 'NativeChartSnapshot.cs')
Add-Type -Path (Join-Path $SuiteScripts 'DirectWritePlacementObserver.cs')
. (Join-Path $SuiteScripts 'office_pdf_environment.ps1')

$barProbeRoot = $PSScriptRoot
$barProbeInputs = Join-Path $barProbeRoot 'inputs'
$barProbeWorker = Join-Path $SuiteScripts 'invoke_office_pdf_worker.ps1'
$barProbeBeforeProcesses = @(Get-Process WINWORD,EXCEL,POWERPNT -ErrorAction SilentlyContinue)
if ($barProbeBeforeProcesses.Count) { throw 'Existing Office process: do not run alongside user Office or another test.' }
$probeNativeModules = @('C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE','C:\Program Files\Microsoft Office\root\Office16\WWLIB.DLL','C:\Program Files\Microsoft Office\root\Office16\CHART.DLL') | ForEach-Object { [ordered]@{path=$_;version=(Get-Item -LiteralPath $_).VersionInfo.FileVersion;sha256=(Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant()} }
$probeNativeModules | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $PSScriptRoot 'native-modules.json') -Encoding utf8
$barProbeSnapshot = Get-OfficeLanguageSnapshot
$barProbeSnapshot | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $barProbeRoot 'queue-language-before.json') -Encoding utf8
$barProbeHostBefore = [ordered]@{culture=(Get-Culture).Name;ui_culture=(Get-UICulture).Name;time_zone=[TimeZoneInfo]::Local.Id}
$barProbeHostBefore | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $barProbeRoot 'queue-host-before.json') -Encoding utf8
$barProbeResults = @()
try {
  foreach ($barProbeIndex in $CaseIndices) {
    $barProbeJob = Join-Path $barProbeRoot ('jobs\{0:D2}' -f $barProbeIndex)
    $barProbePlan = Join-Path $barProbeJob 'plan.jsonl'
    $barProbeOutput = Join-Path $barProbeJob 'output'
    if (@(Get-ChildItem -LiteralPath $barProbeOutput -Force).Count) { throw "Output is not empty: $barProbeOutput" }
    $barProbeRecord = Get-Content -LiteralPath $barProbePlan -Raw | ConvertFrom-Json
    Write-Output ('starting|{0:D2}|{1}' -f $barProbeIndex,$barProbeRecord.file)
    # Each child controller owns exactly one environment-controlled case and
    # restores the Office language snapshot in its existing finally block.
    & $Pwsh -NoProfile -NonInteractive -STA -ExecutionPolicy Bypass -File $barProbeWorker `
      -CorpusRoot $barProbeInputs -PlanFile $barProbePlan -OutputRoot $barProbeOutput `
      -ProcessIdFile (Join-Path $barProbeJob 'office-process-id.txt') -TimeoutSeconds 120 `
      *> (Join-Path $barProbeJob 'controller.log')
    $barProbeExit = $LASTEXITCODE
    # COM Quit can outlive its already successful worker by a few milliseconds.
    # Wait only for this worker's recorded process; never terminate unrelated Office.
    $probeOwnedPid = [int](Get-Content -LiteralPath (Join-Path $barProbeJob 'office-process-id.txt') -Raw)
    for ($probeQuitTick=0; $probeQuitTick -lt 20; $probeQuitTick++) {
      $probeQuitProcesses = @(Get-Process WINWORD,EXCEL,POWERPNT -ErrorAction SilentlyContinue)
      if (-not $probeQuitProcesses.Count) {break}
      if (@($probeQuitProcesses | Where-Object { $_.Id -ne $probeOwnedPid }).Count) {throw 'Unexpected Office process during owned-process Quit wait.'}
      Start-Sleep -Milliseconds 100
    }
    $barProbeAfterProcesses = @(Get-Process WINWORD,EXCEL,POWERPNT -ErrorAction SilentlyContinue)
    $barProbeResults += [ordered]@{index=$barProbeIndex;file=$barProbeRecord.file;exit_code=$barProbeExit;remaining_office_processes=@($barProbeAfterProcesses | Select-Object Id,ProcessName)}
    if ($barProbeExit -ne 0) { throw "Case $barProbeIndex failed with exit $barProbeExit; see jobs controller and Office logs." }
    if ($barProbeAfterProcesses.Count) { throw "Office process remains after case $barProbeIndex." }
    $barProbeReceipt = Get-Content -LiteralPath (Join-Path $barProbeOutput 'case-000.json') -Raw | ConvertFrom-Json
    foreach ($barProbeField in @('ui_language','format_locale','document_language','time_zone')) {
      if ($barProbeReceipt.environment.$barProbeField -cne $barProbeRecord.environment.$barProbeField) { throw "Observed $barProbeField differs after case $barProbeIndex." }
    }
    if ($barProbeReceipt.source_sha256 -cne (Get-FileHash -LiteralPath (Join-Path $barProbeInputs $barProbeRecord.file) -Algorithm SHA256).Hash.ToLowerInvariant()) { throw "Source hash mismatch in case $barProbeIndex." }
    Write-Output ('completed|{0:D2}|{1}|{2}' -f $barProbeIndex,$barProbeReceipt.elapsed_ms,$barProbeReceipt.output_sha256)
  }
} finally {
  $barProbeRestoredSnapshot = Get-OfficeLanguageSnapshot
  $barProbeRestoredSnapshot | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $barProbeRoot 'queue-language-after.json') -Encoding utf8
  $barProbeExpectedJson = @($barProbeSnapshot | Sort-Object { $_.name }) | ConvertTo-Json -Depth 8 -Compress
  $barProbeActualJson = @($barProbeRestoredSnapshot | Sort-Object { $_.name }) | ConvertTo-Json -Depth 8 -Compress
  $barProbeMatches = $barProbeExpectedJson -ceq $barProbeActualJson
  $barProbeHostAfter = [ordered]@{culture=(Get-Culture).Name;ui_culture=(Get-UICulture).Name;time_zone=[TimeZoneInfo]::Local.Id}
  $barProbeHostAfter | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $barProbeRoot 'queue-host-after.json') -Encoding utf8
  $barProbeHostMatches = ($barProbeHostBefore | ConvertTo-Json -Compress) -ceq ($barProbeHostAfter | ConvertTo-Json -Compress)
  $barProbeRemaining = @(Get-Process WINWORD,EXCEL,POWERPNT -ErrorAction SilentlyContinue)
  $barProbeSummary = [ordered]@{cases=$barProbeResults;language_snapshot_equal=$barProbeMatches;host_snapshot_equal=$barProbeHostMatches;remaining_office_processes=@($barProbeRemaining | Select-Object Id,ProcessName)}
  $barProbeSummary | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $barProbeRoot 'queue-summary.json') -Encoding utf8
  if (-not $barProbeMatches) {
    Restore-OfficeLanguageSnapshot $barProbeSnapshot
    throw 'Queue language snapshot differed; restored original snapshot and stopped.'
  }
  if (-not $barProbeHostMatches) { throw 'Host culture/time-zone snapshot changed unexpectedly.' }
  if ($barProbeRemaining.Count) { throw 'An Office process remains; inspect worker-owned PID before proceeding.' }
}
Write-Output ('queue-complete|{0}|language-restored|host-unchanged|office-processes-zero' -f $barProbeResults.Count)

[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$CorpusRoot,

    [Parameter(Mandatory = $true)]
    [string]$PlanFile,

    [Parameter(Mandatory = $true)]
    [string]$OutputRoot,

    [string]$ProcessIdFile,

    [switch]$DiagnosticWordXps,

    [switch]$DiagnosticWordEmf
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "office_pdf_environment.ps1")

function Test-WslPath {
    param([string]$Path)

    return $Path -match '^\\\\wsl(?:\.localhost|\$)\\[^\\]+\\'
}

function Test-WslTempPath {
    param([string]$Path)

    return $Path -match '^\\\\wsl(?:\.localhost|\$)\\[^\\]+\\tmp(?:\\|$)'
}

function Release-ComObject {
    param($Value)

    if ($null -ne $Value -and [Runtime.InteropServices.Marshal]::IsComObject($Value)) {
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($Value)
    }
}

function Assert-ExactProperties {
    param($Value, [string[]]$Names, [string]$Label)

    $actual = @($Value.PSObject.Properties.Name | Sort-Object)
    $expected = @($Names | Sort-Object)
    if ([string]::Join("`n", $actual) -ne [string]::Join("`n", $expected)) {
        throw "$Label properties must be exactly [$($expected -join ', ')]; got [$($actual -join ', ')]."
    }
}

function Assert-Boolean {
    param($Value, [string]$Label)

    if ($Value -isnot [bool]) {
        throw "$Label must be a JSON boolean."
    }
}

function Assert-Integer {
    param($Value, [string]$Label)

    if ($Value -isnot [int] -and $Value -isnot [long]) {
        throw "$Label must be a JSON integer."
    }
}

function Assert-String {
    param($Value, [string]$Label)

    if ($Value -isnot [string] -or [string]::IsNullOrWhiteSpace($Value)) {
        throw "$Label must be a non-empty JSON string."
    }
}

function Get-ApplicationFamily {
    param([string]$Extension)

    switch ($Extension.ToLowerInvariant()) {
        { $_ -in @(".doc", ".dot", ".docx", ".docm", ".dotx", ".dotm") } { return "Word" }
        { $_ -in @(".xls", ".xlt", ".xlsx", ".xlsm", ".xltx", ".xltm") } { return "Excel" }
        { $_ -in @(".ppt", ".pps", ".pot", ".pptx", ".pptm", ".ppsx", ".ppsm", ".potx", ".potm") } {
            return "PowerPoint"
        }
    }
    throw "Unrecognized Office format for this PDF probe: $Extension"
}

function Assert-ProbeOptions {
    param($Options, [string]$Family, [int]$PageCount)

    $optionNames = @(
        "bitmap_missing_fonts",
        "bookmarks",
        "include_document_properties",
        "page_from",
        "page_to",
        "pdf_a_1",
        "print_hidden_slides",
        "quality",
        "tagged_pdf"
    )
    foreach ($name in @('update_fields_at_print', 'print_hidden_text')) {
        if ($null -ne $Options.PSObject.Properties[$name]) {
            $optionNames += $name
            Assert-Boolean $Options.$name "options.$name"
            if ($Family -ne 'Word') { throw "$name applies only to Word." }
        }
    }
    Assert-ExactProperties $Options $optionNames 'options'
    foreach ($name in @(
        "bitmap_missing_fonts",
        "include_document_properties",
        "pdf_a_1",
        "print_hidden_slides",
        "tagged_pdf"
    )) {
        Assert-Boolean $Options.$name "options.$name"
    }
    Assert-String $Options.quality "options.quality"
    Assert-String $Options.bookmarks "options.bookmarks"
    if ($Options.quality -notin @("print", "screen")) {
        throw "options.quality must be print or screen."
    }
    if ($Options.bookmarks -notin @("none", "headings", "word-bookmarks")) {
        throw "options.bookmarks must be none, headings, or word-bookmarks."
    }
    if ($Family -ne "Word" -and $Options.bookmarks -ne "none") {
        throw "$Family does not expose Word's bookmark export selector."
    }
    if ($Family -ne "PowerPoint" -and $Options.print_hidden_slides) {
        throw "print_hidden_slides applies only to PowerPoint."
    }
    if ($Family -eq "Excel") {
        if ($Options.pdf_a_1) {
            throw "Excel Workbook.ExportAsFixedFormat has no per-call PDF/A selector."
        }
        if (-not $Options.tagged_pdf) {
            throw "Excel Workbook.ExportAsFixedFormat has no per-call structure-tag selector; the recorded Office profile emits tags."
        }
        if (-not $Options.bitmap_missing_fonts) {
            throw "Excel Workbook.ExportAsFixedFormat has no per-call bitmap-missing-fonts selector."
        }
    }
    $hasFrom = $null -ne $Options.page_from
    $hasTo = $null -ne $Options.page_to
    if ($hasFrom -ne $hasTo) {
        throw "options.page_from and options.page_to must both be null or both be integers."
    }
    if ($hasFrom) {
        Assert-Integer $Options.page_from "options.page_from"
        Assert-Integer $Options.page_to "options.page_to"
        $from = [long]$Options.page_from
        $to = [long]$Options.page_to
        if ($from -lt 1 -or $to -lt $from -or $to -gt $PageCount) {
            throw "Invalid 1-based page range $from-$to for $PageCount source pages."
        }
    }
}

function Get-FixedFormatQualityValue {
    param([string]$Family, [string]$Quality)

    switch ($Family) {
        "Word" { return $(if ($Quality -eq "print") { 0 } else { 1 }) }
        "Excel" { return $(if ($Quality -eq "print") { 0 } else { 1 }) }
        "PowerPoint" { return $(if ($Quality -eq "print") { 2 } else { 1 }) }
    }
    throw "Unsupported Office family for fixed-format quality: $Family"
}

function Export-WordContentEmf {
    param($Document, [string]$OutputPath)

    $content = $null
    try {
        # Word returns the native EMF bytes, without a clipboard round trip
        # or a second image encoder. This is a content-range diagnostic, not
        # a fixed-format page export and not necessarily lossless internally.
        $content = $Document.Content
        [byte[]]$bits = $content.EnhMetaFileBits
        if ($bits.Length -lt 88 -or
            [BitConverter]::ToUInt32($bits, 0) -ne 1 -or
            [BitConverter]::ToUInt32($bits, 40) -ne 0x464D4520) {
            throw "Word Content.EnhMetaFileBits did not return an EMF header."
        }
        [IO.File]::WriteAllBytes($OutputPath, $bits)
    }
    finally {
        if ($null -ne $content) { Release-ComObject $content }
    }
}

function Export-WithWord {
    param($Application, [string]$InputPath, [string]$OutputPath, $Options,
        [switch]$IncludeDiagnosticXps, [switch]$IncludeDiagnosticEmf, $RenderEnvironment)

    $document = $null
    $wordOptions = $Application.Options
    $previousUpdateFields = [bool]$wordOptions.UpdateFieldsAtPrint
    $previousHidden = [bool]$wordOptions.PrintHiddenText
    $setHidden = $null -ne $Options.PSObject.Properties['print_hidden_text']
    if ($setHidden) { $previousComments = [bool]$wordOptions.PrintComments }
    try {
        if ($setHidden) {
            Assert-Boolean $Options.print_hidden_text 'options.print_hidden_text'
            $wordOptions.PrintHiddenText = $Options.print_hidden_text
            if ([bool]$wordOptions.PrintHiddenText -ne $Options.print_hidden_text) {
                throw 'Word did not apply print_hidden_text.'
            }
        }
        if ($null -ne $Options.PSObject.Properties['update_fields_at_print']) {
            Assert-Boolean $Options.update_fields_at_print 'options.update_fields_at_print'
            $wordOptions.UpdateFieldsAtPrint = $Options.update_fields_at_print
            if ([bool]$wordOptions.UpdateFieldsAtPrint -ne $Options.update_fields_at_print) {
                throw 'Word did not apply update_fields_at_print.'
            }
        }
        if ($null -ne $RenderEnvironment) {
            $RenderEnvironment['update_fields_at_print'] = [bool]$wordOptions.UpdateFieldsAtPrint
            $RenderEnvironment['print_hidden_text'] = [bool]$wordOptions.PrintHiddenText
            $RenderEnvironment['user_name'] = [string]$Application.UserName
            $RenderEnvironment['user_initials'] = [string]$Application.UserInitials
        }
        if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock = Start-OfficeExportClock }
        $document = $Application.Documents.Open($InputPath, $false, $true, $false)
        if ($null -ne $RenderEnvironment) {
            $RenderEnvironment['opened_file_path'] = [string]$document.FullName
            $RenderEnvironment.clock.refresh_started_at_utc = [DateTime]::UtcNow.ToString('o')
            Update-OfficeWordClockFields $document
            $RenderEnvironment.clock.refresh_completed_at_utc = [DateTime]::UtcNow.ToString('o')
            $attachedTemplate = $document.AttachedTemplate
            try {
                $RenderEnvironment['attached_template_path'] = [string]$attachedTemplate.FullName
            } finally {
                [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($attachedTemplate)
            }
        }
        Assert-ProbeOptions $Options "Word" ([int]$document.ComputeStatistics(2))
        $range = if ($null -eq $Options.page_from) { 0 } else { 3 }
        $from = if ($null -eq $Options.page_from) { 1 } else { [int]$Options.page_from }
        $to = if ($null -eq $Options.page_to) { 1 } else { [int]$Options.page_to }
        $bookmarks = switch ([string]$Options.bookmarks) {
            "none" { 0 }
            "headings" { 1 }
            "word-bookmarks" { 2 }
        }
        $quality = Get-FixedFormatQualityValue "Word" ([string]$Options.quality)
        # Keep PDF first and unchanged. XPS is a companion diagnostic of the
        # same open document, not another golden assignment or a PDF fallback.
        $formats = @(17)
        if ($IncludeDiagnosticXps) { $formats += 18 }
        foreach ($format in $formats) {
            $formatPath = if ($format -eq 17) { $OutputPath } else {
                [IO.Path]::ChangeExtension($OutputPath, ".xps")
            }
            if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock.export_started_at_utc = [DateTime]::UtcNow.ToString('o') }
            $document.ExportAsFixedFormat(
                $formatPath,
                $format,
                $false,
                $quality,
                $range,
                $from,
                $to,
                0,
                [bool]$Options.include_document_properties,
                $false,
                $bookmarks,
                [bool]$Options.tagged_pdf,
                [bool]$Options.bitmap_missing_fonts,
                [bool]$Options.pdf_a_1
            )
            if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock.export_completed_at_utc = [DateTime]::UtcNow.ToString('o') }
        }
        if ($IncludeDiagnosticEmf) {
            Export-WordContentEmf $document ([IO.Path]::ChangeExtension($OutputPath, ".emf"))
        }
    }
    finally {
        try {
            if ($null -ne $document) {
                try {
                    $document.Close(0)
                }
                catch {
                    # Fixed-format export can disconnect the Document proxy while
                    # Word still holds the staged input open. Recover only that file.
                    if ($_.Exception.GetBaseException().HResult -ne -2147417848 -or
                        $Application.Documents.Count -ne 1) { throw }
                    $openDocument = $Application.Documents.Item(1)
                    try {
                        if ($openDocument.FullName -ne $InputPath) { throw }
                        $openDocument.Close(0)
                    }
                    finally { Release-ComObject $openDocument }
                }
                finally { Release-ComObject $document }
            }
        }
        finally {
            try {
                try {
                    if ($setHidden) {
                        # Switching hidden text off can also disable comment printing.
                        $wordOptions.PrintHiddenText = $previousHidden
                        if ([bool]$wordOptions.PrintComments -ne $previousComments) {
                            $wordOptions.PrintComments = $previousComments
                        }
                        if ([bool]$wordOptions.PrintHiddenText -ne $previousHidden -or
                            [bool]$wordOptions.PrintComments -ne $previousComments) {
                            throw 'Word hidden text and comment print options were not restored.'
                        }
                    }
                }
                finally {
                    $wordOptions.UpdateFieldsAtPrint = $previousUpdateFields
                    if ([bool]$wordOptions.UpdateFieldsAtPrint -ne $previousUpdateFields) {
                        throw 'Word print field update option was not restored.'
                    }
                }
            }
            finally { Release-ComObject $wordOptions }
        }
    }
}

# Read the invariant Formula and Value2 arrays together after export. Find
# searches localized formula text (e.g. ALEA in fr-CA), even with xlFormulas.
function Set-ExcelCalculationInputs {
    param($Workbook, $Environment)
    $snapshot = [ordered]@{}
    $products = @{}
    $clock = $null
    $uniformClock = $true
    foreach ($sheet in $Workbook.Worksheets) {
        $used = $sheet.UsedRange
        $formulas = $null
        $areas = $null
        try {
            # xlCellTypeFormulas, xlNumbers. Excel reports 1004 on an empty selection.
            try { $formulas = $used.SpecialCells(-4123, 1) }
            catch [System.Runtime.InteropServices.COMException] {
                if ($_.Exception.HResult -ne -2146827284) { throw }
                continue
            }
            $areas = $formulas.Areas
            $values = [ordered]@{}
            $pending = [ordered]@{}
            foreach ($area in $areas) {
                try {
                    $expressions = $area.Formula
                    $numbers = $area.Value2
                    $firstRow = $area.Row
                    $firstCol = $area.Column
                    $matrix = $expressions -is [Array]
                    $rows = if ($matrix) { $expressions.GetLength(0) } else { 1 }
                    $columns = if ($matrix) { $expressions.GetLength(1) } else { 1 }
                    for ($c = 0; $c -lt $columns; $c++) {
                        $n = $firstCol + $c
                        $columnName = ''
                        while ($n -gt 0) {
                            $n--
                            $columnName = [char](65 + [int]($n % 26)) + $columnName
                            $n = [Math]::Floor($n / 26)
                        }
                        for ($r = 0; $r -lt $rows; $r++) {
                            if ($matrix) {
                                $formula = $expressions[($r + 1), ($c + 1)]
                                $number = $numbers[($r + 1), ($c + 1)]
                            } else {
                                $formula = $expressions
                                $number = $numbers
                            }
                            if ($number -isnot [double] -or ![double]::IsFinite($number)) { continue }
                            if ($formula -match '^=\s*NOW\(\s*\)\s*$') {
                                if ($null -eq $clock) { $clock = $number }
                                elseif ($clock -ne $number) { $uniformClock = $false }
                            } elseif ($formula -match '^=\s*(?:RAND\(\s*\)|(?:_xlfn\.)?RANDBETWEEN\([^()]*\))\s*$') {
                                $values["$columnName$($firstRow + $r)"] = $number
                            } elseif ($formula -match '^=\s*(?:RAND\(\s*\)\s*\*\s*NOW\(\s*\)|NOW\(\s*\)\s*\*\s*RAND\(\s*\))\s*$') {
                                $pending["$columnName$($firstRow + $r)"] = $number
                            }
                        }
                    }
                } finally { Release-ComObject $area }
            }
            if ($values.Count -or $pending.Count) { $snapshot[$sheet.Name] = $values }
            if ($pending.Count) { $products[$sheet.Name] = $pending }
        } finally {
            Release-ComObject $areas
            Release-ComObject $formulas
            Release-ComObject $used
            Release-ComObject $sheet
        }
    }
    if ($uniformClock -and $null -ne $clock) {
        $Environment.excel_now_serial_millis = [long][Math]::Round($clock * 86400000)
        if ($clock -ne 0) {
            # A single RAND factor is recoverable from its product and an
            # independently observed NOW() in this same calculation.
            foreach ($sheetName in $products.Keys) {
                foreach ($cell in $products[$sheetName].GetEnumerator()) {
                    $draw = $cell.Value / $clock
                    if ($draw -ge 0 -and $draw -lt 1) {
                        $snapshot[$sheetName][$cell.Key] = @($draw)
                    }
                }
            }
        }
    }
    foreach ($sheetName in @($snapshot.Keys)) {
        if (!$snapshot[$sheetName].Count) { $snapshot.Remove($sheetName) }
    }
    if ($snapshot.Count) { $Environment.excel_random_values = $snapshot }
}

function Export-WithExcel {
    param($Application, [string]$InputPath, [string]$OutputPath, $Options, $RenderEnvironment)

    $workbook = $null
    try {
        if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock = Start-OfficeExportClock }
        $workbook = $Application.Workbooks.Open($InputPath, 0, $true)
        if ($null -ne $RenderEnvironment) {
            $RenderEnvironment['opened_file_path'] = [string]$workbook.FullName
            $RenderEnvironment.clock.refresh_started_at_utc = [DateTime]::UtcNow.ToString('o')
            # In these workbooks B9 is an invalid WEEKNUM mode. Excel can
            # change just that cell across CalculateFull calls in one session.
            # Require the independent expected column and the documented
            # #NUM! error before exporting. Never assign any cell or formula.
            $sheet = $workbook.Worksheets.Item('WeekNum')
            $testCell = $sheet.Range('B9')
            $expected = $sheet.Range('C9')
            if ($testCell.Formula -ne '=WEEKNUM(E9,-1)' -or $expected.Text -ne '#NUM!' -or
                $expected.HasFormula -or $sheet.Range('E9').Value2 -ne 39516) {
                throw 'Unexpected WEEKNUM control workbook'
            }
            $samples = [Collections.Generic.List[string]]::new()
            do {
                $Application.CalculateFull()
                $samples.Add([string]$testCell.Text)
            } while ($samples[-1] -ne '#NUM!' -and $samples.Count -lt 128)
            $trace = [ordered]@{
                sheet = $sheet.Name
                cell = $testCell.Address()
                formula = $testCell.Formula
                expected_cell = $expected.Address()
                expected = $expected.Text
                recalculations = $samples.ToArray()
                multithreaded = $Application.MultiThreadedCalculation.Enabled
                values = @(foreach ($cell in $sheet.Range('B4:B11')) { [string]$cell.Text })
                controls = @(foreach ($cell in $sheet.Range('C4:C11')) { [string]$cell.Text })
            }
            $tracePath = Join-Path $OutputRoot 'calculation.json'
            [IO.File]::WriteAllText($tracePath, ($trace | ConvertTo-Json -Depth 6), $utf8NoBom)
            if ($trace.values.Count -ne 8 -or ($trace.values -join '|') -ne ($trace.controls -join '|')) {
                throw 'WEEKNUM results did not match the workbook controls'
            }
            $RenderEnvironment.clock.refresh_completed_at_utc = [DateTime]::UtcNow.ToString('o')
        }
        $missing = [Type]::Missing
        Assert-ProbeOptions $Options "Excel" ([int]::MaxValue)
        $from = if ($null -eq $Options.page_from) { $missing } else { [int]$Options.page_from }
        $to = if ($null -eq $Options.page_to) { $missing } else { [int]$Options.page_to }
        $quality = Get-FixedFormatQualityValue "Excel" ([string]$Options.quality)
        if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock.export_started_at_utc = [DateTime]::UtcNow.ToString('o') }
        $workbook.ExportAsFixedFormat(
            0,
            $OutputPath,
            $quality,
            [bool]$Options.include_document_properties,
            $false,
            $from,
            $to,
            $false
        )
        if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock.export_completed_at_utc = [DateTime]::UtcNow.ToString('o') }
        if ($null -ne $RenderEnvironment) {
            $trace['after_export'] = [string]$testCell.Text
            [IO.File]::WriteAllText($tracePath, ($trace | ConvertTo-Json -Depth 6), $utf8NoBom)
            if ($trace.after_export -ne '#NUM!') { throw 'WEEKNUM changed during export' }
            Set-ExcelCalculationInputs $workbook $RenderEnvironment
        }
    }
    finally {
        if ($null -ne $workbook) {
            $workbook.Close($false)
            Release-ComObject $workbook
        }
    }
}

function Export-WithPowerPoint {
    param($Application, [string]$InputPath, [string]$OutputPath, $Options, $RenderEnvironment)

    $presentation = $null
    $printRange = $null
    try {
        if ($null -ne $RenderEnvironment) {
            $RenderEnvironment.clock = Start-OfficeExportClock
            $RenderEnvironment.clock.refresh_started_at_utc = [DateTime]::UtcNow.ToString('o')
        }
        $presentation = $Application.Presentations.Open($InputPath, -1, 0, 0)
        if ($null -ne $RenderEnvironment) {
            $RenderEnvironment.clock.refresh_completed_at_utc = [DateTime]::UtcNow.ToString('o')
        }
        $slideCount = [int]$presentation.Slides.Count
        Assert-ProbeOptions $Options "PowerPoint" $slideCount
        $from = if ($null -eq $Options.page_from) { 1 } else { [int]$Options.page_from }
        $to = if ($null -eq $Options.page_to) { $slideCount } else { [int]$Options.page_to }
        $printRange = $presentation.PrintOptions.Ranges.Add($from, $to)
        $quality = Get-FixedFormatQualityValue "PowerPoint" ([string]$Options.quality)
        if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock.export_started_at_utc = [DateTime]::UtcNow.ToString('o') }
        $presentation.ExportAsFixedFormat(
            $OutputPath,
            2,
            $quality,
            0,
            1,
            1,
            $(if ($Options.print_hidden_slides) { 1 } else { 0 }),
            $printRange,
            4,
            "",
            [bool]$Options.include_document_properties,
            $false,
            [bool]$Options.tagged_pdf,
            [bool]$Options.bitmap_missing_fonts,
            [bool]$Options.pdf_a_1
        )
        if ($null -ne $RenderEnvironment) { $RenderEnvironment.clock.export_completed_at_utc = [DateTime]::UtcNow.ToString('o') }
    }
    finally {
        if ($null -ne $printRange) {
            Release-ComObject $printRange
        }
        if ($null -ne $presentation) {
            $presentation.Close()
            Release-ComObject $presentation
        }
    }
}

function New-OfficeApplication {
    param([string]$Family)

    switch ($Family) {
        "Word" {
            $application = New-Object -ComObject "Word.Application"
            $application.Visible = $false
            $application.DisplayAlerts = 0
            $application.AutomationSecurity = 3
            return $application
        }
        "Excel" {
            $application = New-Object -ComObject "Excel.Application"
            $application.Visible = $false
            $application.DisplayAlerts = $false
            $application.AskToUpdateLinks = $false
            $application.AutomationSecurity = 3
            return $application
        }
        "PowerPoint" {
            $application = New-Object -ComObject "PowerPoint.Application"
            $application.DisplayAlerts = 1
            $application.AutomationSecurity = 3
            return $application
        }
    }
}

function Stop-OfficeApplication {
    param($Application)

    if ($null -ne $Application) {
        try { $Application.Quit() } catch {}
        Release-ComObject $Application
    }
}

function Get-OfficeProcessIds {
    param([string]$Family)

    $name = switch ($Family) {
        "Word" { "WINWORD" }
        "Excel" { "EXCEL" }
        "PowerPoint" { "POWERPNT" }
    }
    return @(Get-Process -Name $name -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
}

function Write-OfficeProcessId {
    param([string]$Family, [int[]]$BeforeIds)

    if ([string]::IsNullOrWhiteSpace($ProcessIdFile)) {
        return
    }
    $name = switch ($Family) {
        "Word" { "WINWORD" }
        "Excel" { "EXCEL" }
        "PowerPoint" { "POWERPNT" }
    }
    $process = Get-Process -Name $name -ErrorAction SilentlyContinue |
        Where-Object { $_.Id -notin $BeforeIds } |
        Sort-Object StartTime -Descending |
        Select-Object -First 1
    if ($null -ne $process) {
        [IO.File]::WriteAllText($ProcessIdFile, [string]$process.Id)
    }
}

$corpus = Get-Item -LiteralPath $CorpusRoot
$plan = Get-Item -LiteralPath $PlanFile
$output = Get-Item -LiteralPath $OutputRoot
if (-not $corpus.PSIsContainer -or -not $output.PSIsContainer -or $plan.PSIsContainer) {
    throw "CorpusRoot/OutputRoot must be directories and PlanFile must be a file."
}
$isSuiteCorpus = (Test-WslPath $corpus.FullName) -and $corpus.FullName.EndsWith(
    "\ooxmlsdk-test-suite\corpus",
    [StringComparison]::OrdinalIgnoreCase
)
$isTemporaryInputRoot = Test-WslTempPath $corpus.FullName
if (-not $isSuiteCorpus -and -not $isTemporaryInputRoot) {
    throw "CorpusRoot must be this test-suite's WSL corpus directory or a WSL /tmp minimal-case directory."
}
if (-not (Test-WslTempPath $plan.FullName) -or -not (Test-WslTempPath $output.FullName)) {
    throw "PlanFile and OutputRoot must be under WSL /tmp."
}
if (@(Get-ChildItem -LiteralPath $output.FullName -Force).Count -ne 0) {
    throw "OutputRoot must be empty."
}

$records = @()
$seen = @{}
foreach ($line in Get-Content -LiteralPath $plan.FullName -Encoding UTF8) {
    if ([string]::IsNullOrWhiteSpace($line)) {
        continue
    }
    $record = $line | ConvertFrom-Json
    if ($record.schema_version -eq 2) {
        Assert-ExactProperties $record @('file','options','schema_version','environment') 'plan record'
        Assert-ExactProperties $record.environment @('ui_language','format_locale','document_language','time_zone') 'environment'
    } else {
        Assert-ExactProperties $record @('file','options','schema_version') 'plan record'
    }
    Assert-Integer $record.schema_version "plan record schema_version"
    Assert-String $record.file "plan record file"
    if ([long]$record.schema_version -notin @(1,2)) {
        throw "Unsupported plan schema_version: $($record.schema_version)"
    }
    $rawRelative = [string]$record.file
    if ($rawRelative.Contains("\") -or $rawRelative.StartsWith("/") -or
        $rawRelative.EndsWith("/") -or $rawRelative.Contains("//")) {
        throw "Only normalized forward-slash corpus-relative paths are allowed: $rawRelative"
    }
    $relative = $rawRelative.Replace("/", "\")
    if ($DiagnosticWordXps -and
        (Get-ApplicationFamily ([IO.Path]::GetExtension($relative))) -ne "Word") {
        throw "DiagnosticWordXps accepts only Word inputs."
    }
    if ($DiagnosticWordEmf -and
        (Get-ApplicationFamily ([IO.Path]::GetExtension($relative))) -ne "Word") {
        throw "DiagnosticWordEmf accepts only Word inputs."
    }
    $segments = $relative.Split("\")
    if ([IO.Path]::IsPathRooted($relative) -or $segments -contains "" -or
        $segments -contains "." -or $segments -contains "..") {
        throw "Only normalized corpus-relative paths are allowed: $relative"
    }
    if ($seen.ContainsKey($relative)) {
        throw "Each source may have exactly one PDF option assignment: $relative"
    }
    $seen[$relative] = $true
    $records += $record
}
if ($records.Count -lt 1 -or $records.Count -gt 12) {
    throw "PlanFile must contain 1 to 12 records."
}

$corpusPrefix = $corpus.FullName.TrimEnd("\") + "\"
$applications = @{}
$stageRoot = Join-Path $env:TEMP ("ooxmlsdk-pdf-options-probe-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $stageRoot | Out-Null
$utf8NoBom = New-Object Text.UTF8Encoding($false)

try {
    for ($index = 0; $index -lt $records.Count; $index += 1) {
        $record = $records[$index]
        $relative = ([string]$record.file).Replace("/", "\")
        $source = Get-Item -LiteralPath (Join-Path $corpus.FullName $relative)
        if ($source.PSIsContainer -or -not $source.FullName.StartsWith(
            $corpusPrefix,
            [StringComparison]::OrdinalIgnoreCase
        )) {
            throw "Input is outside the allowed input root: $relative"
        }
        $family = Get-ApplicationFamily $source.Extension
        if (-not $applications.ContainsKey($family)) {
            $processIdsBefore = Get-OfficeProcessIds $family
            $applications[$family] = New-OfficeApplication $family
            Write-OfficeProcessId $family $processIdsBefore
        }
        $application = $applications[$family]
        $actualEnvironment = $null
        if ($record.schema_version -eq 2) {
            $actualEnvironment = Get-OfficeRenderEnvironment $application
            Assert-OfficeRenderEnvironment $actualEnvironment $record.environment
        }

        $stageDirectory = Join-Path $stageRoot ("case-{0:D3}" -f $index)
        New-Item -ItemType Directory -Path $stageDirectory | Out-Null
        $stageInput = Join-Path $stageDirectory $source.Name
        $stageOutput = Join-Path $stageDirectory ($source.BaseName + ".pdf")
        Copy-Item -LiteralPath $source.FullName -Destination $stageInput

        $started = [Diagnostics.Stopwatch]::StartNew()
        switch ($family) {
            "Word" {
                Export-WithWord $application $stageInput $stageOutput $record.options `
                    -IncludeDiagnosticXps:$DiagnosticWordXps `
                    -IncludeDiagnosticEmf:$DiagnosticWordEmf -RenderEnvironment $actualEnvironment
            }
            "Excel" { Export-WithExcel $application $stageInput $stageOutput $record.options -RenderEnvironment $actualEnvironment }
            "PowerPoint" {
                Export-WithPowerPoint $application $stageInput $stageOutput $record.options -RenderEnvironment $actualEnvironment
            }
        }
        $destination = Join-Path $output.FullName ("case-{0:D3}.pdf" -f $index)
        Copy-Item -LiteralPath $stageOutput -Destination $destination
        $applicationBuild = ""
        try {
            $applicationBuild = [string]$application.Build
        }
        catch {}
        $result = [ordered]@{
            schema_version = [int]$record.schema_version
            file = ([string]$record.file).Replace("\", "/")
            application = $family
            application_version = [string]$application.Version
            application_build = $applicationBuild
            options = $record.options
            source_sha256 = (Get-FileHash -LiteralPath $source.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
            output = [IO.Path]::GetFileName($destination)
            output_bytes = (Get-Item -LiteralPath $destination).Length
            output_sha256 = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash.ToLowerInvariant()
            elapsed_ms = $started.ElapsedMilliseconds
        }
        if ($record.schema_version -eq 2) {
            $result.environment = $actualEnvironment
            $afterEnvironment = Get-OfficeRenderEnvironment $application
            Assert-OfficeRenderEnvironment $afterEnvironment $record.environment
        }
        if ($DiagnosticWordXps) {
            $xpsDestination = [IO.Path]::ChangeExtension($destination, ".xps")
            Copy-Item -LiteralPath ([IO.Path]::ChangeExtension($stageOutput, ".xps")) `
                -Destination $xpsDestination
            $result.diagnostic_xps = [ordered]@{
                export_format = 18
                output = [IO.Path]::GetFileName($xpsDestination)
                output_bytes = (Get-Item -LiteralPath $xpsDestination).Length
                output_sha256 = (Get-FileHash -LiteralPath $xpsDestination -Algorithm SHA256).Hash.ToLowerInvariant()
            }
        }
        if ($DiagnosticWordEmf) {
            $emfDestination = [IO.Path]::ChangeExtension($destination, ".emf")
            Copy-Item -LiteralPath ([IO.Path]::ChangeExtension($stageOutput, ".emf")) `
                -Destination $emfDestination
            $result.diagnostic_emf = [ordered]@{
                method = "Document.Content.EnhMetaFileBits"
                scope = "entire-content-range; not fixed-format page-range export"
                output = [IO.Path]::GetFileName($emfDestination)
                output_bytes = (Get-Item -LiteralPath $emfDestination).Length
                output_sha256 = (Get-FileHash -LiteralPath $emfDestination -Algorithm SHA256).Hash.ToLowerInvariant()
            }
        }
        $resultPath = Join-Path $output.FullName ("case-{0:D3}.json" -f $index)
        [IO.File]::WriteAllText(
            $resultPath,
            (($result | ConvertTo-Json -Depth 10) -replace "`r`n", "`n") + "`n",
            $utf8NoBom
        )
        "converted|{0}|{1}|{2}|{3}" -f $index, $family, $started.ElapsedMilliseconds, $record.file
    }
}
finally {
    foreach ($family in @($applications.Keys)) {
        Stop-OfficeApplication $applications[$family]
    }
    if (Test-Path -LiteralPath $stageRoot) {
        $stageArchive = Join-Path $output.FullName "_worker-stage"
        Move-Item -LiteralPath $stageRoot -Destination $stageArchive
    }
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
}

"summary|{0}" -f $records.Count

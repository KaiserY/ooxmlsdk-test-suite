Add-Type -Path (Join-Path $PSScriptRoot 'NativeChartSnapshot.cs')
Add-Type -Path (Join-Path $PSScriptRoot 'BibliographySnapshot.cs')
function Get-ChartSnapshot { param($Document) return [NativeChartSnapshot]::Capture($Document) }

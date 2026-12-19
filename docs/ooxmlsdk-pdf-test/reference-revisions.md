# Reviewed Office reference revisions

Keep the original campaign environment and requested configuration unchanged.
An individually approved revision records its actual Office build and complete
conversion receipt. Its additional environment must authorize the exact
configuration ID, source SHA-256 and PDF SHA-256. The conversion also carries a
matching `reference-revision` annotation. An unknown, unscoped or mismatched
environment remains rejected; bulk conversion and recovery restrictions remain.
Numerical and semantic golden acceptance gates are unchanged.

The 2026-11-12 revision of Open-XML-SDK `wordprocessing/style/2.docx`, configuration
`9431996c7a8b93492e4c462d04aca73e6842e1936faeb3f25c5f205730d36cff`,
resolved a terminal blank-page conflict. Sixteen changed-source Office
controls pass the complete SDK comparison. Two exact-original exports with
print-field update ON/OFF produce two pages; both pages are pixel-identical to
the saved reference, whose third page is entirely white. Current Word
16.0.20527.20150 retains the source's effective split flag=false. The established
single-case procedure preserves the previous PDF, full old/new records, native
receipts and versions under `corpus_pdf_conv/reference-revisions/<id>/`.
Source/options/configuration/gates and implementation are unchanged; no
version-only causal claim or implementation gain is made. Detailed evidence:
`/tmp/ooxmlsdk-style2-9431996c-20261112/verification-current.json`.

Frozen PowerShell/C# export adapters are retained under
`corpus_pdf_conv/reference-adapters/`. Each revision's `adapter-reference.json`
identifies its snapshot. Environments can share a snapshot when all script and
C# dependency hashes match. Only the scripts and their
actual C# dependencies are retained; unused experiment attachments live under
`/tmp/`. Registered exporter/controller/environment script hashes stay unchanged.

| Date | Configured source | Previous Office | Revised Office | Result |
| --- | --- | --- | --- | --- |
| 2026-10-15 | `LibreOffice/sw/qa/extras/docbookexport/data/tdf91095.docx` | `16.0.20326.20144`,9pages | `16.0.20430.20146`,8pages | Approved then; superseded below |
| 2026-10-29 | Same source/configuration | Approved8-page revision | Restored original `16.0.20326.20144`,9pages | PASS; print-update conflict resolved |

On October15 the user approved this single revision after15 controlled exports, including the
exact original bytes and unchanged configured options, consistently reproduced
the8-page output. SDK and current Office have matching page-wise painted text;
maximum significant pixel fraction is0.47% on the1333px/flags17 diagnostic grid.
The build difference is recorded without attributing the behavior to it alone.
This is a reference revision, not an implementation gain.

Configuration ID:
`6db82d9aa0729584fac83fc85b9def831c9c894dc71e0939de9b210798ef3f43`.
Under `corpus_pdf_conv/reference-revisions/<configuration_id>/`, `previous.pdf`
and `review.json` preserve the old PDF and both complete conversion records;
`receipt.json` and `environment-capture.json` retain the observed new export.
The exact approval lives in
`corpus_pdf_conv/environments/2d18b7c4f973d2fe32675fdf7be260c898854c1b24af7e39cdafe5862eb6c7c6.json`.
Detailed diagnostics: `/tmp/ooxmlsdk-tdf91095-20261015/verification-current.json`.

Earlier single-reference methodology is archived under
`/tmp/office-golden-rebuild-20260911/previous-metadata/reference-revisions/`.

## Print-option resolution, 2026-10-29

The October15 exports did not record `Options.UpdateFieldsAtPrint`, so they did
not establish an identical application print-update profile. Controlled current
Word16.0.20527.20088 output gives8pages with the option OFF,9with ON, and8with a
locked TOC. ON reproduces the saved original9-page golden pixel-for-pixel on
all9pages. An Office-version cause was not established.

The user requested support for this option and resolution of the conflict.
The original9-page PDF and original conversion record were restored verbatim in
value; source bytes, configuration identity and acceptance gates are unchanged.
No document re-export was needed for this restoration. The superseded8-page PDF,
its receipt, approval and evidence remain in
`corpus_pdf_conv/reference-revisions/<configuration_id>/restoration-20261029/`.
The October15 environment registration remains as historical provenance.

`PdfOptions` and `LayoutOptions` now expose `update_fields_at_print`:
`Some(false)` preserves optional body-field caches; `Some(true)` enables their
print update; `None` retains legacy behavior. Automatic pagination/display fields
and headers/footers have separate update rules. The option does not replace
`w:updateFields` on-open or supply a date/time clock. Office workers apply,
observe and restore it; observed flags accompany new conversion receipts.

v880: canonical9-page PASS; explicit OFF8/ON9 controls both pass the unchanged
full comparison.11selected tests and2,681protected DOCX pass; no new full corpus
baseline or bulk random-option regeneration is claimed.
Evidence: `/tmp/ooxmlsdk-word-print-field-update-20261029/verification-current.json`.

## Word hidden text printing, 2026-11-21

The original Word 16.0.20326 receipt for Open-XML-SDK `AcademicReport_TP10067036.dotx` (`9a62dea3`) omits `Options.PrintHiddenText`. Word builds 16.0.20527 and 16.0.20625 reproduce both stored pages pixel for pixel with the option enabled. Build 20625 places the page 2 title baseline at 167.30 pt with the option enabled and 114.50 pt with it disabled. The historical record now supplies the observed value for the original source and PDF hashes. The SDK defaults to off for records without a value. [Native replay and prior receipt](../../corpus_pdf_conv/reference-revisions/9a62dea3a012ec484183d1300a53ffbed64352cfb9b4e77b9b74199bbc18c7bf) · [SDK option verification](/tmp/ooxmlsdk-academic-report-9a62dea3-20261121/print-option-summary.json).

## Terminal floating anchors, 2026-10-30

`LibreOffice/sw/qa/extras/ooxmlexport/data/tdf153613_textboxAfterPgBreak3.docx`
was individually approved for revision from two pages (Word16.0.20326.20144) to
one (16.0.20527.20088). Exact original bytes, configured options and languages
were retained. Both print-field/link-update states produce one page, and SDK
passes the unchanged complete comparison against each; eight changed-source
controls independently confirm the anchor ownership. The observed build change
is recorded without assigning it sole causality. This is not an implementation gain.

Configuration `082731798f644a73fc3c429b69fbaf53a28ced24efab55b196654f42f987e273`:
its `corpus_pdf_conv/reference-revisions/<configuration_id>/` preserves the old
PDF, both full conversion records, native module hashes, print-option receipts
and both original-source exports. The exact three hashes are approved only in
`corpus_pdf_conv/environments/09707cbf51b06e89c88ce0e25c3d99a568d9fff50bc8d66ff924c6ca3e4241c8.json`.
Original campaign plan/environment and acceptance gates remain unchanged.
Evidence: `/tmp/ooxmlsdk-tdf146984-anchorInShape-20261030/textboxAfterPgBreak3/reference-refresh/`.

## Run-break terminal mark, 2026-10-31

`LibreOffice/sw/qa/extras/ooxmlexport/data/tdf153964_topMarginAfterBreak14.docx`
now records six pages from Word16.0.20527.20088, preserving the seven-page
Word16.0.20326.20144 reference. After implementation repairs,74changed-source
controls retained every prior PASS and70passed completely; all4full-context
split=false controls passed. Two exact-original exports, with configured PDF
options/languages unchanged and observed print-field update ON/OFF, both have
six pages and both pass the unchanged complete SDK comparison. The saved
reference has an additional terminal mark. The build difference is recorded
without assigning it sole causality.

This follows the user's standing instruction to apply the established single-case
revision procedure to confirmed conflicts and preserve history. It is a reference
revision, not an extra implementation gain. Source bytes, configuration identity,
original campaign plan/environment and acceptance gates are unchanged.

Configuration `536b9740b24694698dbac73d377154e3a16c5bbc78e96f32bcbd38a07d06f087`:
`corpus_pdf_conv/reference-revisions/<configuration_id>/` retains the original
PDF, complete old/new conversion records, current native modules, both original
exports and observed print-option receipts. Environment
`a72ce9c43f7e078c1acb4dc72b3d834c5fc4ea76b924df71c29fa249a3c0a3de`
authorizes only this exact configuration/source/PDF hash triple. Print-link
observations stay in the native receipts; the strict conversion schema retains
its supported fields. Evidence:
`/tmp/ooxmlsdk-tdf153964-topMarginAfterBreak14-20261031/reference-refresh/`.

## Modern run-break before-space, 2026-10-31

`LibreOffice/sw/qa/extras/ooxmlexport/data/tdf153964_topMarginAfterBreak15.docx`
now records five pages from Word16.0.20527.20088; the seven-page
Word16.0.20326.20144 PDF and complete conversion record are preserved.
The SDK first repaired physical-body-top before-space ownership while retaining
lower continuous-column spacing.48changed-source controls improve34→48complete
PASS without losing a prior PASS. Both exact-original exports, unchanged bytes,
assigned options/languages and observed print-field update ON/OFF, produce five
pages and pass the unchanged complete comparison. This confirms a specific
reference conflict; it does not establish that the Office build alone caused it.

The user's standing single-case instruction applies. The revision itself is not
an extra implementation gain; source, configuration, campaign plan/environment
and acceptance gates remain unchanged. Configuration
`785631d83d8530cdc87fb32a9236ba95e0165ba667849d5944cbfa71005d845b`
has its old PDF, complete records, both current outputs, print-option receipts,
module hashes and an adapter reference under `corpus_pdf_conv/reference-revisions/<id>/`.
Environment `a72ce9c43f7e078c1acb4dc72b3d834c5fc4ea76b924df71c29fa249a3c0a3de`
appends only this exact configuration/source/PDF triple, preserving its earlier
approval and an archived copy of the previous registration.76private tests,
19previous native guards and638protected cases pass; actual GDB83captures and
dev/release byte agreement are verified. Evidence:
`/tmp/ooxmlsdk-tdf153964-topMarginAfterBreak15-20261031/verification-current.json`.

## Modern Kashida, 2026-10-31

`LibreOffice/sw/qa/extras/ooxmlexport/data/tdf155707.docx` now retains the
Word16.0.20527.20088 reference, with the two-page Word16.0.20326.20144 PDF and
complete original record preserved. Page count stays two; the confirmed conflict
concerns Latin expansion, Arabic connection selection and glyph mappings. Two
exact-original exports, unchanged configured options/languages and observed
print-field update ON/OFF, both pass the unchanged complete SDK comparison.
Implementation repairs were verified before replacing the reference; SDK PDF
bytes remain identical before/after revision. A build-only cause is not claimed.

The user's standing single-case instruction applies. The revision is not an
additional implementation gain. Configuration
`d7b1ffa7a5fc5bd2a36ebadd1b5d7e6f7e92ea0b2e9df4f43b3d403cf67d785b`
retains its old PDF, old/new records, both current exports, native modules,
print-option receipts and an adapter reference under `corpus_pdf_conv/reference-revisions/<id>/`.
Environment `8f5d880a2724c96254ab0872bd8fe54fa05b3c539314c9d156fc4f88b23c273d`
authorizes only the exact configuration/source/PDF triple. Source bytes, original
campaign plan/environment and acceptance gates are unchanged.31private tests,
2,725prior protected Word cases and final dev GDB46line/96extender observations
pass. Canonical v1007PASS is immediately protected; no full audit is claimed.
Evidence: `/tmp/ooxmlsdk-tdf155707-20261031/verification-current.json`.

## Anchored pictures and modern run-break spacing, 2026-10-31

`LibreOffice/sw/qa/extras/ooxmlexport/data/tdf160049_anchorMargin15.docx`
retains six pages with Word16.0.20527.20088; the six-page Word16.0.20326.20144
PDF and full record are preserved. Implementation first repaired independent
picture effect axes and empty-break-master background device coordinates.
58native comparisons improve19→58completePASS with no priorPASS loss;
23private tests,2733prior protectedWord cases and final read-only devGDB30 pass.

The separate conflict concerns before-space after manual page breaks.
32factor controls and two full-context bridges establish suppression in current
Word. Two exact-original exports, unchanged configured options/languages and
observed print-field update ON/OFF with linksOFF, both pass the unchanged complete
SDK comparison. The build difference is recorded without assigning sole causality.
The user's standing single-case revision procedure applies; this is not an extra
implementation gain. Source/configuration/campaign plan/environment and gates
remain unchanged; SDK candidate bytes are identical before/after revision.

Configuration `88b35128ceab158cfef89ad4d3da13f678d258b95db658a9162777757f30685b`
keeps old/new full records, oldPDF, both current outputs, flags, native modules
and an adapter reference under `corpus_pdf_conv/reference-revisions/<id>/`. Environment
`2745802959e232d8be20849cd3bfcf29ef3e2b50f2256ca6c04af917e15cbf35`
authorizes only its exact configuration/source/PDF triple. Evidence:
`/tmp/ooxmlsdk-tdf160049-anchorMargin15-20261031/verification-current.json`.

## Modern body-top spacing with embedded charts, 2026-11-05

`LibreOffice/sw/qa/extras/ooxmlexport/data/wDateValueFormat.docx` retains
19 pages with Word16.0.20527.20112. The Word16.0.20326.20144 PDF and complete
conversion record are preserved. Implementation first repaired AutoFit, semantic
EMF text/clips/pens, picture-line descent, floating VML origins and full-width
table device paint. All four exact-original exports (normal/recovery open ×
print-field update ON/OFF) pass the unchanged complete comparison. The separate
reference conflict concerns 12pt paragraph-before space at modern body-page tops;
the build difference is recorded without assigning it sole causality.

The user's standing single-case revision procedure applies. Source bytes,
configuration, original campaign plan/environment and acceptance gates remain
unchanged. The reference revision is not an extra implementation gain.
Configuration `de0368f41d2758d2e41a5d232028357baac61e90e1a5f0ccef609821a18b7ce7`
keeps old/new records, old PDF, all four current outputs, flags, module hashes
and an adapter reference under `corpus_pdf_conv/reference-revisions/<id>/`.
Environment `298779e4f97f1432253029f1fc955ed72e5c160f3ea4e219a1ccd5632fefa064`
authorizes only the exact configuration/source/PDF triple. Final private81 and
4,180 prior protected cases pass; actual read-only GDB and image review verify
the repaired output. Evidence:
`/tmp/ooxmlsdk-wDateValueFormat-20261105/verification-current.json`.

## Picture PNG cache nondeterminism, 2026-11-06

`LibreOffice/sw/qa/extras/ooxmlimport/data/tdf106606.docx` retains one page.
Observation-only C# captures and hash-pinned MSO disassembly establish that
Word's image-cache key comparison reads three uninitialized padding bytes.
Only after this evidence, four fresh unobserved Word16.0.20527.20150 exports
of the exact original, with identical options and languages, produced two
resource patterns: three keep two10×12 images; one shares51×61 throughout.
This is same-build nondeterminism, not an assumed Office-version change.

The user's standing single-case revision procedure applies. The selected
reference is the actual all-shared native output, consistent with semantic
source identity and observed larger-surface reuse. Old Word16.0.20326.20144
PDF, full records, all four current outputs and native cache evidence remain
under `corpus_pdf_conv/reference-revisions/f65ec3db676922fc6ba5467f1f5b858e3e8eae1ce7ba2bacf35813692bc1b1e9/`.
Environment `e1b80fdaa9cce5a3de84b4cea7afe75a8e955b5b8548ff475b1ba19757f50074`
authorizes only this exact configuration/source/PDF triple. Source, original
campaign plan/environment and acceptance gates are unchanged; SDK PDF bytes
are identical before/after revision.105private and286prior protected cases
PASS; finalGDB31captures and image review verified. Detailed receipt:
`/tmp/ooxmlsdk-tdf106606-20261106/verification-current.json`.

## Terminal paragraph-mark blank pages in style documents, 2026-11-13

Open-XML-SDK `wordprocessing/style/style3.docx` now retains two pages. Before
checking the original, actual GDB and source XML identified the same legacy
`splitPgBreakAndParaMark=false` owner already verified for `style/2.docx`.
Two exact-original exports with unchanged options/languages and print-field
update ON/OFF have two pages; their painted pages are pixel-identical to the
old golden's first two pages, and its third page is entirely white. Both pass
the unchanged complete SDK comparison. Word16.0.20527.20150 and the previous
16.0.20326.20144 are recorded without a version-only causal claim.

Standing single-case authorization applies. Source, configuration, campaign
plan/environment, gates, implementation and SDK candidate bytes are unchanged.
The revision is not an implementation gain. Old/new PDF and complete records,
controls, normalized settings, GDB and module evidence remain under
`corpus_pdf_conv/reference-revisions/fd271590f9a719dcc3eb71a9c6b324453e35354d87316557d1edd8fe7d249b89/`.
The existing environment `576e09aa8ea64928710960477676ad7911523b492612b3ed4688b9412965aa03`
preserves every previous approval and adds only this exact source/output triple.
158affected protected cases PASS. Detailed verification:
`/tmp/ooxmlsdk-style3-fd271590-20261113/verification-current.json`.

## Cover page with a terminal manual break, 2026-11-18

Open-XML-SDK `wordprocessing/cover page/coverpage2.docx` has one page in both
configured exports of the original from Word 16.0.20527.20196. With print field
updates on or off, every pixel matches the painted first page of the previous
Word 16.0.20326.20144 PDF. Its second page was entirely white. Both new exports
pass the complete SDK comparison. The existing implementation also matches Word
on page count in 30 changed-source controls, including additional empty
paragraphs, nested controls and the original floating-table layout.

The previous PDF, both original exports, versions, GDB observations and
receipts are under `corpus_pdf_conv/reference-revisions/3bcddb15d89e6a3facea6b26dbadfeb078507db48bdeaa1aba888e7b2fa1970e/`.
Environment `e51d6edbaae30ec6bb4f72a6fb2bea54462c891a0a6e45a450e670d95e017c33` authorizes the
exact source, configuration and revised output. All nine export-adapter files
match the existing archived snapshot. Detailed evidence is in
`/tmp/ooxmlsdk-coverpage2-3bcddb15-20261118/verification-current.json`.

## Private-use text in a two-column Word document, 2026-11-19

Open-XML-SDK `column2.docx` contains five missing private-use glyphs. The
saved PDF maps all five to U+E50C. Word 16.0.20527.20196 exports the authored
sequence U+E50C, U+E089, U+E089, U+E089, U+E21C. Two exports of the exact
source, with print-field updates on and off, agree on the sequence. At a page
width of 1,333 px, PDFium produced identical pixels for all 12 pages of both
exports and the previous reference. Both exports passed full SDK comparison
after the line-breaking repair.

The single-case revision records the prior PDF, both new PDFs, print settings,
the source and output hashes, and the previous environment registration.
The [revision record](../../corpus_pdf_conv/reference-revisions/2be808a03aef087d240714779aaaf703c5aaef93d5443ea907d0a4a0c93ab9fa/review.json)
includes the 12 page comparisons in `pixels`.

## Excel random quantities, 2026-12-03

The original configured export of `PerformanceEng.xlsx` refreshed 2,500
`RANDBETWEEN` formulas. Repeated Excel exports produced different quantities.
The approved revision captures the scalar draws from the same open workbook
that produced the new 135-page PDF. All 2,500 quantities match the printed
values. The SDK uses recorded draws when present and generates fresh draws
for unrecorded cells. It recalculates dependent amounts, summaries and dates
from the source workbook and the recorded refresh clock.
[Native export receipt](../../corpus_pdf_conv/reference-revisions/b755dd67509ce487353065e407b9b4cf858d801096d2eb9c34941920e21ef9ee/receipt.json) ·
[Previous and revised conversion](../../corpus_pdf_conv/reference-revisions/b755dd67509ce487353065e407b9b4cf858d801096d2eb9c34941920e21ef9ee/review.json)

## Excel random factors and calculation clock, 2026-12-03

The 110-page `NoExtDataA1.xlsx` revision records 1,249 direct RAND draws,
1,249 factors in RAND()*NOW(), and the workbook's NOW serial in milliseconds.
The adapter reads invariant formulas from Excel under the configured French
UI. Each product has one unknown factor and an independently observed clock
from the same calculation. All 2,498 replayed results agree at printed
precision. The original workbook, options and previous export are archived.
[Native receipt](../../corpus_pdf_conv/reference-revisions/c5201420ca53abe46ddb89d28a62e68be2700a4936bcf57e17ab8123b7304a1a/receipt.json) ·
[Revision and independent checks](../../corpus_pdf_conv/reference-revisions/c5201420ca53abe46ddb89d28a62e68be2700a4936bcf57e17ab8123b7304a1a/review.json)

The 60-page `NoExtDataA2.xlsx` revision uses the same adapter. Two exports
each captured all 1,494 RAND values and the workbook clock. The SDK reproduced
the printed draws and their dependent product in both runs. Against the earlier
PDF, all 19,756 unaffected text runs retained their glyph positions and all
4,174 drawing paths matched. [Native receipt](../../corpus_pdf_conv/reference-revisions/bb747bdba49a6f69784839b3a7988a134cd3c62834891429786d4085f956824c/receipt.json) ·
[Revision record](../../corpus_pdf_conv/reference-revisions/bb747bdba49a6f69784839b3a7988a134cd3c62834891429786d4085f956824c/review.json)

## Excel quantities recovered from the configured PDF, 2026-12-04

The original `PerformanceArabic.xlsx` PDF prints all 2,500 scalar
`RANDBETWEEN` draws. The workbook's unit prices verify every printed amount,
and the amounts independently reproduce the three summary cells. A fixed-input
Excel export reproduces all 135 historical page rasters at 1,333 px. The
calculation receipt binds the recovered draws to the existing workbook, PDF and
export environment. [Calculation receipt](../../corpus_pdf_conv/reference-revisions/b238c2a688e5515fadacdf9f5d9b42a108a633afc3152c31fe292f589a6e9a04/receipt.json) ·
[Verification record](../../corpus_pdf_conv/reference-revisions/b238c2a688e5515fadacdf9f5d9b42a108a633afc3152c31fe292f589a6e9a04/review.json)

The spreadsheet `PerformanceEng.xlsx` configuration uses the same procedure
with its own draw list and export settings. The fixed-input export reproduces
all 135 historical pages at the same raster width. A fresh Excel export
independently confirms that the printed quantities match its captured draws.
[Calculation receipt](../../corpus_pdf_conv/reference-revisions/13e510afff6eca1b2b5197306fc03e8102074fdd2a390d2db798600d1a9f2990/receipt.json) ·
[Verification record](../../corpus_pdf_conv/reference-revisions/13e510afff6eca1b2b5197306fc03e8102074fdd2a390d2db798600d1a9f2990/review.json)

## Excel conditional-format icon reuse, 2026-12-04

Open-XML-SDK `spreadsheet/noextdatab4.xlsx` (`9e24513c`) has 48 pages in all three
Excel 20625 exports of the original source with its configured options. The three
rasters match on every page. The stored Excel 20326 output differs only at the
conditional-format icons on pages 25–28. Text extraction matches on all 48 pages.
The current exports reuse the first sampled icon bitmap across the exported pages.
The selected native export passes the unchanged comparison with the chart layout,
Windows vector fonts, shadows and icon cache implemented in the SDK.
[Revision and original PDF](../../corpus_pdf_conv/reference-revisions/9e24513c867edfc44c05b316eb18a6ca2a3b0c5720f0d9ba9b8aeb0a792e1fc6/review.json)

## PowerPoint Arabic character maps, 2026-12-05

Apache-POI `test-data/integration/stress022.pptx` (`fd095c20`) has
incorrect Arabic Unicode mappings in its PowerPoint 16.0.20326.20144 PDF.
Two archived-adapter exports from PowerPoint 16.0.20625.20142 agree
pixel-for-pixel on all 45 pages with the assigned source, Print settings
and locales. Both pass the complete release comparison. An initial export
with a different font inventory on pages 42 and 43 is recorded in the
review. The selected pair shares the historical font inventory on those
pages. The prior recovery receipt remains bound to the archived PDF.
The scoped environment authorizes the exact configuration, source and
selected PDF hashes. [Revision and original PDF](../../corpus_pdf_conv/reference-revisions/fd095c20e867e8f686a2ce9b396dac6ddb829ff382d4347311c6b16d7a05b3ee/review.json)

## PowerPoint shape text typeface, 2026-12-06

The source `tdf149588_transparentSolidFill.pptx` (`014993ce`) requests Poppins.
The configured PDF embeds Nirmala UI Bold. A new PowerPoint control changing
only the shape text font names to Nirmala UI reproduced the historical page
content stream byte-for-byte and the page raster pixel-for-pixel. The campaign
replays this typeface through the recorded layout input bound to the original
source and PDF. [Typeface and verification record](../../corpus_pdf_conv/reference-input-context/014993ce751779d09de3567d6bd6b27646c499c42050e8de2967432d5e8f9c11.json)

## Excel random draws underlying a chart, 2026-12-08

The configured ClosedXML `PreserveCharts/inputfile.xlsx` PDF prints seven
uncached RANDBETWEEN draws. The dates beside those values identify their cells.
An Excel export with the draws pinned reproduced all three historical page
rasters, including the two parts of the printed chart. The receipt binds those
draws to the original source, PDF and environment.
[Calculation receipt](../../corpus_pdf_conv/reference-revisions/ffaff1ade32ff0517d53739ba170a705da482e289c61426a07d9d4b9aca4d0cb/receipt.json) ·
[Verification record](../../corpus_pdf_conv/reference-revisions/ffaff1ade32ff0517d53739ba170a705da482e289c61426a07d9d4b9aca4d0cb/review.json)

The separate `PreserveCharts/outputfile.xlsx` Print configuration has its own
seven historical draws. An independent pinned export also reproduced all three
historical page rasters for this workbook.
[Calculation receipt](../../corpus_pdf_conv/reference-revisions/23e0b7c2634e7d3c68d0ee3da3250fee650dcf334cf489a79b3af27e3c7cdda3/receipt.json) ·
[Verification record](../../corpus_pdf_conv/reference-revisions/23e0b7c2634e7d3c68d0ee3da3250fee650dcf334cf489a79b3af27e3c7cdda3/review.json)

## Excel CELL filename storage path, 2026-12-10

The configured `tdf155402.xlsx` export continues the result of
`CELL("filename",A1)` on a second page. With the original source and configured
options, Excel 16.0.20625 reproduced both stored page rasters at the historical
staging path. The same source at a shorter path printed one page. The campaign
replays the observed workbook location from the input context bound to the
source and PDF hashes. [Native receipt and page verification](../../corpus_pdf_conv/reference-input-context/09a166ec8b544ddfffa1db516468d8f80bf43fe34e4a9befc73bcf47189dc6b3.json)

The configured `tdf167019.xlsx` export prints the historical directory and
filename in its `&Z&F` footer. Excel replayed at that path reproduces the stored
page raster outside the date footer. The campaign uses the observed location
with the original export clock. [Native receipt and page verification](../../corpus_pdf_conv/reference-input-context/4e8e5d19e7e36057b98f6ec8c1ce12bc18ac07d4b8ef925e165deeeb95a2ae94.json)

## Binary Excel WEEKNUM, 2026-12-17

Excel returned 10, 11 and `#NUM!` across multithreaded recalculations of
`WEEKNUM(E9,-1)` in two Apache POI workbooks. Both BIFF caches and both
independent expected cells contain error 0x24, consistent with the
[documented invalid return type](https://support.microsoft.com/en-us/excel/functions/weeknum-function).
The approved revisions keep each original workbook, locale and print settings.
The archived worker repeated CalculateFull until all eight results matched
the controls, then checked B9 after export. Only B9 on page 3 changed at 144 DPI.
The retained SDK build already passes both revised references.

| Workbook | Recalculations | Native evidence |
| --- | ---: | --- |
| WeekNumFunctionTestCaseData.xls | 15 | [Review](../../corpus_legacy_pdf_conv/reference-revisions/bf609b8c93e5431a484a26450285db333083a87fea6e1ac0d667d43868983db8/review.json) · [Original PDF](../../corpus_legacy_pdf_conv/reference-revisions/bf609b8c93e5431a484a26450285db333083a87fea6e1ac0d667d43868983db8/previous.pdf) |
| WeekNumFunctionTestCaseData2013.xls | 4 | [Review](../../corpus_legacy_pdf_conv/reference-revisions/22b57da2b564f2a30f4b303d35ccba5ea90a76fa771d5276fd7378efc773e39e/review.json) · [Original PDF](../../corpus_legacy_pdf_conv/reference-revisions/22b57da2b564f2a30f4b303d35ccba5ea90a76fa771d5276fd7378efc773e39e/previous.pdf) |

## Binary Excel RAND intervals, 2026-12-18

Pages 5–7 of LibreOffice `opencl/database/dproduct.xls` print the 133 results
of `INT(RAND()*15)+1` in `Sheet2!A1:A133`. A result of `v` identifies the
interval `[(v-1)/15, v/15)`. The original draws are unknown. The replay
records one midpoint per RAND call. Excel reproduced all seven page rasters
at 144 DPI with either the midpoints or the lower quartiles. A fresh
calculation changed 122 values. The XLS, PDF and print options are unchanged.
[Calculation inputs](../../corpus_legacy_pdf_conv/reference-revisions/f3cf69a734033a2f245e63284fb5d21bcf847dd14a4e1b4f79cf49cef296c97b/receipt.json) ·
[Verification](../../corpus_legacy_pdf_conv/reference-revisions/f3cf69a734033a2f245e63284fb5d21bcf847dd14a4e1b4f79cf49cef296c97b/review.json)

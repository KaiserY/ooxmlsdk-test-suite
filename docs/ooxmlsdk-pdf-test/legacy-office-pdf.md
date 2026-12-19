# Binary Office PDF fidelity

| Area | Progress |
| --- | --- |
| Conversion | `convert_doc`, `convert_xls` and `convert_ppt` read binary Office streams directly. Their `_file` variants accept parsed olecfsdk files and use the same PDF layout and renderer. [Entry points](../../../ooxmlsdk/crates/ooxmlsdk-pdf/src/legacy.rs) · [Smoke tests](../../crates/ooxmlsdk-pdf-test/tests/legacy_office_pdf.rs) |
| Corpus | All 1,543 Office receipts are recorded, with 1,264 verified PDFs, 255 export failures and 24 timeouts. [Campaign plan](../../corpus_legacy_pdf_conv/plan.jsonl) · [Export verification](/tmp/olecfsdk-pdf-20261211/full-office-export-verification.json) · [Current hashes and page counts](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/reference-check.json) · [Corpus provenance](../../corpus/README.md) |
| Latest full audit | 2026-12-19 · 0.9% gate · release `8bc114ba` · 1,543 audited · 1,264 PASS · 0 FAIL · 279 REFERENCE_FAIL. [Full results](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/full/summary.json) · [112 paired timings](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/paired/summary.json) · [Checkpoint notes](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/notes.md) |
| Protected PASSes | 1,264 configurations. 0 additions since the latest paired checkpoint. [Configurations](/tmp/olecfsdk-pdf-20261211/ledger/current-pass-union.jsonl) · [Retained build](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/retained.json) · [Latest addition · tdf157543_5PointStar.ppt · `2a422c98`](/tmp/olecfsdk-pdf-20261211/repairs/2a422c98/notes.md) |
| Current configuration | LibreOffice `svx/qa/unit/data/tdf157543_5PointStar.ppt` · `2a422c98` · release `8bc114ba` PASS. [Latest comparison](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/latest/ab.png) · [Build and case](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/latest/ab.json) · [Case evidence](/tmp/olecfsdk-pdf-20261211/repairs/2a422c98/notes.md) |
| Next action | Binary Office PDF repair complete at 0.9%. All 279 native failures and timeouts remain REFERENCE_FAIL. [Final checks](/tmp/olecfsdk-pdf-20261211/checkpoint/batch-013/verification.json) · [Repair queue](/tmp/olecfsdk-pdf-20261211/ledger/repair-queue.json) |

## Source Map

| Evidence | Entry |
| --- | --- |
| Binary streams and records | [MS-CFB, MS-DOC, MS-XLS, MS-PPT and MS-ODRAW](../../references/) · [olecfsdk](../../../olecfsdk/crates/olecfsdk/) |
| Layout and paint | [Layout](../../../ooxmlsdk/crates/ooxmlsdk-layout/) · [PDF](../../../ooxmlsdk/crates/ooxmlsdk-pdf/) · [Renderer](../../../ooxmlsdk/crates/ooxmlsdk-render/) |
| Word text differences | [Converter selection and CP936](/tmp/ooxmlsdk-knowledge/word-plain-text-import.md) · [All-page PDFium extraction](/tmp/olecfsdk-pdf-20261211/review-text.py) · [Glyph positions](/tmp/olecfsdk-pdf-20261211/review-plain.py) |
| Independent importers | [LibreOffice Word](../../../core/sw/source/filter/ww8/) · [Calc](../../../core/sc/source/filter/excel/) · [Impress](../../../core/sd/source/filter/ppt/) · [Apache POI](../../../poi/) |
| Fixed output | [Office options worker](../../scripts/invoke_office_pdf_worker.ps1) · [Repair and verification](corpus_pdf_conv.md#repair-and-verification) |
| Queue review | From the suite root, run [`python3 /tmp/olecfsdk-pdf-20261211/review-head.py`](/tmp/olecfsdk-pdf-20261211/review-head.py) to build and review the first pending case on its flagged page. Supply a fresh tag for a repeat review. |
| Word protection | [Guard a reviewed release](/tmp/olecfsdk-pdf-20261211/guard-reviewed.py) with `binary-doc` for changes confined to structured document import or `binary-word` for shared Word changes and text converters. Add `ooxml-word` when affected. [Scope and timing](/tmp/olecfsdk-pdf-20261211/repairs/6d6cea61/timing.md) |
| Excel | [BIFF records](/tmp/olecfsdk-pdf-20261211/probes/biff.py) · [SST and rich runs](/tmp/olecfsdk-pdf-20261211/probes/shared.py) · [Chart groups](/tmp/olecfsdk-pdf-20261211/probes/chart.py) · Guard with `binary-excel` and add `ooxml-excel` for shared changes. |
| Excel controls | [Native export](/tmp/olecfsdk-pdf-20261211/repairs/984dd078/office/inspect.ps1) · [Compare controls](/tmp/olecfsdk-pdf-20261211/probes/compare.py) · [AutoFit](/tmp/olecfsdk-pdf-20261211/repairs/7f586b62/width/inspect.ps1) · [Chart geometry](/tmp/olecfsdk-pdf-20261211/repairs/d78b157f/investigation.md) · [Anchors, page fit and EMF sampling](/tmp/olecfsdk-pdf-20261211/repairs/4ebe6e20/investigation.md) |
| PowerPoint | [Live slides and shapes](/tmp/olecfsdk-pdf-20261211/probes/ppt.py) · [MS-PPT, OfficeArt, fonts and WMF probes](/tmp/olecfsdk-pdf-20261211/powerpoint-sources.md) · Guard with `binary-power_point` for the binary importer. Add `ooxml-power_point` for shared slide layout or the relevant cross-format scope for shared renderers. |
| Native behavior probes | [C# Office controls and command details](/tmp/ooxmlsdk-knowledge/office-golden-command-details.md) · [Matched WWLIB symbols](/tmp/olecfsdk-pdf-20261211/probes/wwlib.md) · [Craft Anything evaluation](/tmp/olecfsdk-pdf-20261211/craft-anything-evaluation.md) |

Pass `--plan corpus_legacy_pdf_conv/plan.jsonl` to `convert`, `audit`, `prepare-audit-one` and the protection and timing scripts. The review script reads the campaign from the prepared task and publishes the comparison and receipt to `/tmp/ab.png` and `/tmp/ab.json`. Native Office open or export failures are recorded with their receipts as `REFERENCE_FAIL`.

After the reference export completes, run the protection wrapper with `--full --initial`, the binary plan and the protected configuration list. Subsequent full audits use the preceding full results as well. [Protection wrapper](../../scripts/audit_office_pdf_pass_union.py)

Once the whole case passes in release, review the image and resolve visible discrepancies before running the affected protection set once. For Word, [glyph positions](/tmp/olecfsdk-pdf-20261211/review-plain.py) identify the page and nearby text at the largest displacement. Run the full release audit, strict Clippy and paired performance comparison after about 40 additions. [Verification commands](corpus_pdf_conv.md#repair-and-verification) · [Target cleanup](/tmp/olecfsdk-pdf-20261211/checkpoint/coverage.md#target-space)

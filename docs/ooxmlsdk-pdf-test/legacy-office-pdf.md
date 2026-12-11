# Binary Office PDF fidelity

| Area | Progress |
| --- | --- |
| Conversion | Native DOC, XLS and PPT smoke tests pass. The Word and Excel controls pass the 0.9% gate in release. [Smoke tests](../../crates/ooxmlsdk-pdf-test/tests/legacy_office_pdf.rs) |
| Corpus | All 1,543 Office receipts are recorded, with 1,264 verified PDFs, 255 export failures and 24 timeouts. [Campaign plan](../../corpus_legacy_pdf_conv/plan.jsonl) · [Export verification](/tmp/olecfsdk-pdf-20261211/full-office-export-verification.json) · [Corpus provenance](../../corpus/README.md) |
| Initial release audit | 27 configurations · 0.9% gate · release `d0c0f14c` · 8 PASS · 16 FAIL · 3 REFERENCE_FAIL. [Audit summary](/tmp/olecfsdk-pdf-20261211/initial-release-27/summary.json) |
| Protected PASSes | 10 configurations. The section range correction passed all 8 protected Word configurations. [Configurations](/tmp/olecfsdk-pdf-20261211/ledger/current-pass-union.jsonl) · [Protection audit](/tmp/olecfsdk-pdf-20261211/repairs/a7d8446a/protected-word/summary.json) |
| Current configuration | Apache-POI `test-data/document/51921-Word-Crash067.doc` · `a7d8446a` · release `3208e14a` PASS. [Latest comparison](/tmp/olecfsdk-pdf-20261211/repairs/a7d8446a/after-section-range/ab.png) · [Build and case](/tmp/olecfsdk-pdf-20261211/repairs/a7d8446a/after-section-range/ab.json) · [Case evidence](/tmp/olecfsdk-pdf-20261211/repairs/a7d8446a/notes.md) |
| Next action | Reproduce the page-count mismatch in Apache-POI `test-data/document/52420.doc` · `e3ef9bae`. Its authored tab stops are now mapped to the shared paragraph model and await release review. [Case evidence](/tmp/olecfsdk-pdf-20261211/repairs/e3ef9bae/notes.md) · [Repair queue](/tmp/olecfsdk-pdf-20261211/ledger/pending-repairs.jsonl) |

## Source Map

| Evidence | Entry |
| --- | --- |
| Binary streams and records | [MS-CFB, MS-DOC, MS-XLS, MS-PPT and MS-ODRAW](../../references/) · [olecfsdk](../../../olecfsdk/crates/olecfsdk/) |
| Layout and paint | [Layout](../../../ooxmlsdk/crates/ooxmlsdk-layout/) · [PDF](../../../ooxmlsdk/crates/ooxmlsdk-pdf/) · [Renderer](../../../ooxmlsdk/crates/ooxmlsdk-render/) |
| Independent importers | [LibreOffice Word](../../../core/sw/source/filter/ww8/) · [Calc](../../../core/sc/source/filter/excel/) · [Impress](../../../core/sd/source/filter/ppt/) · [Apache POI](../../../poi/) |
| Fixed output | [Office options worker](../../scripts/invoke_office_pdf_worker.ps1) · [Repair and verification](corpus_pdf_conv.md#repair-and-verification) |

Pass `--plan corpus_legacy_pdf_conv/plan.jsonl` to `convert`, `audit`, `prepare-audit-one` and the protection and timing scripts. The review script reads the campaign from the prepared task and publishes the comparison and receipt to `/tmp/ab.png` and `/tmp/ab.json`. Native Office open or export failures are recorded with their receipts as `REFERENCE_FAIL`.

After the reference export completes, run the protection wrapper with `--full --initial`, the binary plan and the protected configuration list. Subsequent full audits use the preceding full results as well. [Protection wrapper](../../scripts/audit_office_pdf_pass_union.py)

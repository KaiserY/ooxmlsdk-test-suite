# Configured Office golden PDF fidelity

## Progress and next step

| Measure | Current result |
| --- | --- |
| Latest full audit | 2026-11-27 · release `9a4577bb` · 5,370 audited · 4,670 PASS · 569 FAIL · 131 REFERENCE_FAIL. [Full results](/tmp/ooxmlsdk-repair-resume-20260912/checkpoint-batch-97-full-9a4577bb/summary.json) |
| Protected PASSes | 4,670 configurations, including 0 additions since Batch 97. [Latest addition · SmartArt_OrgChart1_3D+Animation (Fly In, as one object).pptx · 00188d9c](/tmp/ooxmlsdk-smartart-orgchart-fly-in-00188d9c-20261127/notes.md) · [Configurations](/tmp/ooxmlsdk-repair-resume-20260912/ledger/current-pass-union.jsonl) · [Batch 97](/tmp/ooxmlsdk-repair-resume-20260912/checkpoint-batch-97-full-9a4577bb/acceptance.json) · [Paired timings](/tmp/ooxmlsdk-batch97-closure-20261127/paired-opt/summary.json) · [Timing analysis](/tmp/ooxmlsdk-batch97-closure-20261127/timing-review-opt.json) |
| Current configuration | Open-XML-SDK `test/DocumentFormat.OpenXml.Tests.Assets/assets/TestDataStorage/v2FxTestFiles/presentation/SmartArt_OrgChart1_3D+Animation (Fly In, as one object).pptx` · `00188d9c` · release `9a4577bb` PASS. [Latest comparison](/tmp/ab.png) · [Build and case](/tmp/ab.json) · [Case evidence](/tmp/ooxmlsdk-smartart-orgchart-fly-in-00188d9c-20261127/notes.md) |
| Next action | Resume with the SmartArt 3D visible-output difference in Open-XML-SDK `test/DocumentFormat.OpenXml.Tests.Assets/assets/TestDataStorage/v2FxTestFiles/presentation/SmartArt_OrgChart1_3D.pptx` · `1a9d177e`. [Repair queue](/tmp/ooxmlsdk-repair-resume-20260912/ledger/pending-golden-repairs.json) |

Update the four rows in place. Verify the configuration, build, result and case evidence against the task and audit identified by the latest comparison receipt. Keep the repair queue link, corpus, full campaign file path and eight-character configuration ID in the next action row. Keep the latest protected case linked when the comparison moves to the next configuration. When the first failing check or its cause changes, replace the next action with the verified finding and remaining check. Keep probe details in the case notes. Use absolute paths for temporary evidence and document-relative links for repository sources. [Evidence index](/tmp/ooxmlsdk-knowledge/README.md)

Refresh the [repository checkpoint](campaign-checkpoint.tsv) when a full audit or the protected set changes. Run `python3 scripts/office_pdf_checkpoint.py verify` from the suite root after updating the four rows to check their counts, case IDs, comparison and evidence paths. If temporary records expire, run `python3 scripts/office_pdf_checkpoint.py restore /tmp/office-golden-restored` from the suite root with a fresh output directory. It recovers the last full verdict for every configuration, the protected set and additions since the paired checkpoint. [Checkpoint commands](../../scripts/office_pdf_checkpoint.py)

## Source Map

Configured Office output is the target. Trace the field from its specification through parsing, defaults and constraints to the code that paints it. Vary an input in Office and check the intermediate geometry and final pixels. Combine probes for interacting fields. Record the sources with the case.

| Question | Where to start |
| --- | --- |
| What does the format specify? | Search ECMA-376, MS-OI29500 and the relevant Office extension in the [suite references](../../references/). Use the [Open XML docs](../../../open-xml-docs/) and Microsoft Learn for API contracts. |
| Who owns layout or paint? | Start in [layout](../../../ooxmlsdk/crates/ooxmlsdk-layout/) or [PDF](../../../ooxmlsdk/crates/ooxmlsdk-pdf/). Compare [LibreOffice](../../../core/) (`sw`, `sc`, `sd`, `oox`, `vcl`), [Win32](../../../win32/), [WPF](../../../wpf/), [Windows Forms](../../../winforms/) and [EMF](../../../emfsdk/). |
| How can the observation be verified? | Inspect the source OOXML, configured reference PDF and its export receipt. For font differences, check the physical face, style and local Office cloud cache with the [font audit](../../scripts/audit_office_campaign_fonts.ps1). Use a small changed-source Office export for missing behavior. Retain the inputs, build, options and observed output together. [Specialist source map](/tmp/ooxmlsdk-knowledge/office-golden-source-map.md) · [Reference revisions](reference-revisions.md) |
| How did PowerPoint lay out an uncached SmartArt diagram? | Save a probe copy as PPTX and inspect its generated `ppt/diagrams/drawing*.xml` for the final shapes, bounds and guides. Give each changed layout a unique ID in every referencing part, then check the saved definition and PDF. [Measured example](/tmp/ooxmlsdk-chart-o12typical-1741c7b0-20261123/diagrams/arrows/unique/cached-geometry.json) |
| Which native routine produced it? | Start with IGX for SmartArt layout and GFX for mesh and texture rendering. Match CodeView GUID and age, apply OMAP when present, and verify on the original. Compare the 3D render target to the recorded PDF image size. [Symbol lookup](/tmp/ooxmlsdk-smartart-wrap-grid-20261120/notes.md#matching-symbols) · [GFX rasterizer capture](/tmp/ooxmlsdk-smartart-n819614-59166185-20261127/gfx/sizes.json) |

## Repair and verification

From either workspace root, run the case in the next action row. Resolve its ID against the [campaign plan](../../corpus_pdf_conv/plan.jsonl) so the command also works after temporary evidence has expired.

```sh
cd ../ooxmlsdk-test-suite
cargo build -p ooxmlsdk-pdf-test --bin office_pdf_campaign --release
prefix=$(sed -n '/^| Next action |/s/.*`\([0-9a-f]\{8\}\)`.*/\1/p' docs/ooxmlsdk-pdf-test/corpus_pdf_conv.md)
case_id=$(jq -ner --arg p "$prefix" '[inputs.configuration_id | select(startswith($p))] | select(length == 1) | first' corpus_pdf_conv/plan.jsonl)
case_dir=$(mktemp -d /tmp/office-golden.XXXXXXXX)
target/release/office_pdf_campaign prepare-audit-one --configuration-id "$case_id" --task "$case_dir/task.json"
python3 scripts/review_office_pdf.py --task "$case_dir/task.json" --output-dir "$case_dir/review" --update-progress
```

- The review command publishes the current configuration, `/tmp/ab.png` and its receipt together, including dev builds and failing results. For the queued case it refreshes a generated next action with the observed diagnostic and page while preserving case-specific findings. It links to `notes.md` next to the task when available. A PASS keeps the last reviewed page of the same configuration when that page still exists. Use `--page N` to choose a page, `--profile debug` for a dev build or `--no-update-progress` for a local snapshot. After a release PASS, inspect the page and the repaired edges, then add the case to the protected set. If the full audit passes a case with a visible defect, keep it in the repair queue and supply its audit row to checkpoint save with `--awaiting-review`. Use GDB and focused tests when a visible difference or shared code path warrants them.
- Keep Cargo, Office, GDB and campaign runs serial. Use the owning workspace's default `target/`. For SDK probe sets, `render-batch` reuses a single process with the same task. Use the configured Office worker for pagination probes. It refreshes fields and counts pages before export. Run extra diagnostic COM queries afterward. Up to 1,100 controls per experiment are authorized. For WSL `UtilBindVsockAnyPort`, invoke `pwsh.exe` directly with `sandbox_permissions=require_escalated`, using the process-level execution policy and quoted UNC command in the runbook. [Office and GDB commands](/tmp/ooxmlsdk-smartart-projection-20261119/campaign-commands.md#office-and-gdb-commands)
- Between checkpoints, verify the exact configuration and visually review the latest PDF. For a shared change, select protected cases that exercise the affected behavior. Once about 20 newly passing configurations have accumulated since the last paired checkpoint, freeze the protected set and pending additions, run the full campaign, then time the retained and current binaries on identical tasks with the [paired comparison](../../scripts/compare_office_pdf_performance.py). When repeating a timing run after a fix, pass `--repeat-selection` with the earlier run’s absolute `pins.json` path to retain its controls. Run formatting and strict release Clippy. [Audit commands](/tmp/ooxmlsdk-smartart-projection-20261119/campaign-commands.md) · [Performance method](/tmp/ooxmlsdk-knowledge/performance-comparison.md)

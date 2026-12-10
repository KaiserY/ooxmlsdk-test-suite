# Configured Office golden PDF fidelity

## Progress and next step

| Measure | Current result |
| --- | --- |
| Latest full audit | 2026-12-10 · release `8e1c3d4a` · 5,370 audited · 5,239 PASS · 0 FAIL · 131 REFERENCE_FAIL. [Full results](/tmp/ooxmlsdk-repair-resume-20260912/checkpoint-batch-121-full-8e1c3d4a/summary.json) |
| Protected PASSes | 5,236 configurations, including 0 additions since Batch 121. [Latest addition · AcademicReport_TP10067036.dotx · 9a62dea3](/tmp/ooxmlsdk-academic-report-9a62dea3-20261210/notes.md) · [Configurations](/tmp/ooxmlsdk-repair-resume-20260912/ledger/current-pass-union.jsonl) · [3 visual follow-ups](/tmp/ooxmlsdk-repair-resume-20260912/checkpoint-batch-121-full-8e1c3d4a/acceptance.json) · [Paired timings](/tmp/ooxmlsdk-golden-final-20261210/paired-complete/summary.json) · [Timing analysis](/tmp/ooxmlsdk-golden-final-20261210/timing-review-opt.json) |
| Current configuration | Open-XML-SDK `test/DocumentFormat.OpenXml.Tests.Assets/assets/TestDataStorage/v2FxTestFiles/wordprocessing/O12 templates/AcademicReport_TP10067036.dotx` · `9a62dea3` · release `8e1c3d4a` PASS. [Latest comparison](/tmp/ab.png) · [Build and case](/tmp/ab.json) · [Case evidence](/tmp/ooxmlsdk-academic-report-9a62dea3-20261210/notes.md) |
| Next action | SDK FAIL repair complete. [Closure receipt](/tmp/ooxmlsdk-repair-resume-20260912/checkpoint-batch-121-full-8e1c3d4a/acceptance.json) · [Repair queue](/tmp/ooxmlsdk-repair-resume-20260912/ledger/pending-golden-repairs.json) |

Keep these four rows current. Match the comparison to its task, build and audit. Link the latest protected addition. For an active repair, put the observed issue, corpus, full campaign path and eight-character ID in the next action. When the queue closes, link the final verification there. Keep the queue link and put measurements and probes in the case notes. Use absolute links for temporary evidence and relative links for repository sources. [Evidence index](/tmp/ooxmlsdk-knowledge/README.md)

Refresh the [repository checkpoint](campaign-checkpoint.tsv) when a full audit or the protected set changes. Run `python3 scripts/office_pdf_checkpoint.py verify` from the suite root after updating the four rows to check their counts, case IDs, comparison and evidence paths. If temporary records expire, run `python3 scripts/office_pdf_checkpoint.py restore /tmp/office-golden-restored` from the suite root with a fresh output directory. It recovers the last full verdict for every configuration, the protected set and additions since the paired checkpoint. [Checkpoint commands](../../scripts/office_pdf_checkpoint.py)

## Source Map

Start with the configured PDF, source OOXML and the code that paints the difference. Look up the relevant specification or prior case. When those leave competing explanations, vary the Office input that distinguishes them. Expand only while the result can change the fix.

| Question | Where to start |
| --- | --- |
| What does the format specify? | Search ECMA-376, MS-OI29500 and the relevant Office extension in the [suite references](../../references/). Use the [Open XML docs](../../../open-xml-docs/) and Microsoft Learn for API contracts. |
| Who owns layout or paint? | Start in [layout](../../../ooxmlsdk/crates/ooxmlsdk-layout/) or [PDF](../../../ooxmlsdk/crates/ooxmlsdk-pdf/). Compare [LibreOffice](../../../core/) (`sw`, `sc`, `sd`, `oox`, `vcl`), [Win32](../../../win32/), [WPF](../../../wpf/), [Windows Forms](../../../winforms/) and [EMF](../../../emfsdk/). [Font and graphics dependencies](/tmp/ooxmlsdk-font-dependency-check-20261130/notes.md) · [ICU4X locale and break review](/tmp/ooxmlsdk-icu4x-review-20261201/notes.md) |
| How can the observation be verified? | Inspect the source OOXML, configured reference PDF and its export receipt. For font differences, check the physical face, style and local Office cloud cache with the [font audit](../../scripts/audit_office_campaign_fonts.ps1). Use a small changed-source Office export for missing behavior. Retain the inputs, build, options and observed output together. [Specialist source map](/tmp/ooxmlsdk-knowledge/office-golden-source-map.md) · [Reference revisions](reference-revisions.md) |
| How did PowerPoint lay out an uncached SmartArt diagram? | Save a probe copy as PPTX and inspect its generated `ppt/diagrams/drawing*.xml` for the final shapes, bounds and guides. Give each changed layout a unique ID in every referencing part, then check the saved definition and PDF. [Measured example](/tmp/ooxmlsdk-chart-o12typical-1741c7b0-20261123/diagrams/arrows/unique/cached-geometry.json) |
| Which native routine produced it? | Start with IGX for SmartArt layout and GFX for mesh and texture rendering. Match CodeView GUID and age, apply OMAP when present, and verify on the original. Compare the 3D render target to the recorded PDF image size. [Symbol lookup](/tmp/ooxmlsdk-smartart-wrap-grid-20261120/notes.md#matching-symbols) · [GFX rasterizer capture](/tmp/ooxmlsdk-smartart-n819614-59166185-20261127/gfx/sizes.json) |

## Repair and verification

Prepare the queued configuration once from the [campaign plan](../../corpus_pdf_conv/plan.jsonl) and reuse its task through release review. Rebuild the selected profile after code changes before publishing a comparison. Use `--profile debug` for repeated experiments. A small fix confirmed by Office controls can go straight to release. Reuse the passing release binary for the scoped protection check.

```sh
cd ../ooxmlsdk-test-suite
cargo build -p ooxmlsdk-pdf-test --bin office_pdf_campaign --release
prefix=$(sed -n '/^| Next action |/s/.*`\([0-9a-f]\{8\}\)`.*/\1/p' docs/ooxmlsdk-pdf-test/corpus_pdf_conv.md)
case_id=$(jq -ner --arg p "$prefix" '[inputs.configuration_id | select(startswith($p))] | select(length == 1) | first' corpus_pdf_conv/plan.jsonl)
case_dir=$(mktemp -d /tmp/office-golden.XXXXXXXX)
target/release/office_pdf_campaign prepare-audit-one --configuration-id "$case_id" --task "$case_dir/task.json"
python3 scripts/review_office_pdf.py --task "$case_dir/task.json" --output-dir "$case_dir/review" --update-progress
```

- The review command publishes the current configuration, `/tmp/ab.png` and its receipt together, including dev builds and failing results. For the queued case it refreshes a generated next action with the observed diagnostic, first failing page and passing-page count when available. Keep detailed findings in the case notes. It links to `notes.md` next to the task when available. When the audit gives no page number, show the last reviewed page of the same configuration if it still exists. Use `--page N` to choose a page, `--profile debug` for a dev build or `--no-update-progress` for a local snapshot. After the complete configuration passes in release, inspect the latest comparison and repaired edges. At that point, select protected configurations that exercise the changed code, run that scope once, and record the new protected PASS after it succeeds. If the full audit passes a case with a visible defect, keep it in the repair queue and supply its audit row to checkpoint save with `--awaiting-review`. Use GDB and focused tests when a visible difference or shared code path warrants them.
- Keep Cargo, Office, GDB and campaign runs serial. Use the owning workspace's default `target/`. For SDK probe sets, `render-batch` reuses a single process with the same task. Use the configured Office worker for pagination probes. It refreshes fields and counts pages before export. Run extra diagnostic COM queries afterward. For WSL `UtilBindVsockAnyPort`, invoke `pwsh.exe` directly with `sandbox_permissions=require_escalated`, using the process-level execution policy and quoted UNC command in the runbook. [Office and GDB commands](/tmp/ooxmlsdk-smartart-projection-20261119/campaign-commands.md#office-and-gdb-commands)
- Follow the existing SDK `FAIL` queue in order, one complete configuration at a time. For a multi-page case, start at the first remaining difference and check the exact case again after each fix. Take the next queue entry after the current configuration passes review and protection. The completion criterion is a verified full release audit with zero SDK `FAIL` results. Leave `REFERENCE_FAIL` outside this repair queue.
- When a queued configuration already passes on the reviewed release, reuse the previous guard if its binary hash matches and its scope covers the affected configurations.
- After about 20 newly protected configurations, freeze the protected set and pending additions, run the full campaign and compare both binaries on identical tasks. When practical, run strict release Clippy before the final release build so lint fixes share one full audit. Reuse the earlier `pins.json` with `--repeat-selection` when repeating a timing. [Paired comparison](../../scripts/compare_office_pdf_performance.py) · [Audit commands](/tmp/ooxmlsdk-smartart-projection-20261119/campaign-commands.md) · [Timing method](/tmp/ooxmlsdk-knowledge/performance-comparison.md)

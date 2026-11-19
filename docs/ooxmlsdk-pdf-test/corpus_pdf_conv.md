# Configured Office golden PDF fidelity

**Start in `/tmp/` for evidence across all tasks.** Search from that directory
for past Office/C# probes, GDB captures, comparisons and source notes. Each
dated task directory is one stage. Use the [working index](/tmp/ooxmlsdk-knowledge/README.md)
to find a known issue quickly.

## Progress and next step

**Batch 82 / v1799** · 5,370 audited · **4,327 PASS (+21) · 912 FAIL · 131 REFERENCE_FAIL**.
All 4,327 PASSes are protected. Zero regressions, infrastructure failures or pending promotions.
Performance review and strict release Clippy passed. [Stage results](/tmp/ooxmlsdk-batch82-audit-preparation-20261118/closure-current.json)

**Next DOCX · Open-XML-SDK `equation.docx`**. Start with page 1, diagnostic line index 15
(`↻⋩𝔢𝒯𝕖`). The SDK line ends at 367.10 pt and Office at 363.03 pt.
The ink also sits about 15.3 pt higher. The document contains eight native
OfficeMath expressions. Compare their baselines and advances before adjusting glyphs.
The single-case command below selects this configuration.

## Repair and verification

1. Open the next configured failure, inspect the Office source XML and saved PDF,
   and identify the largest missing content or layout error. Search the Source
   Map and prior captures for the owner. Use GDB, the PDF operators and the
   comparison image together. A new Office export of the original requires
   specific evidence of a reference conflict. [Reference history](reference-revisions.md)
2. Isolate uncertain behavior in small Office derivatives. Up to 1,100 controls
   per experiment are authorized. Preserve the actual inputs, environments,
   module versions, outputs and counterexamples in the task directory. Export
   before diagnostics that can trigger Word to repaginate or update fields.
3. Iterate with release and run private tests for the affected subsystem.
   Protect a new canonical PASS, then inspect the actual ink and capture the
   relevant owner with dev GDB. Compare dev and release output only for a
   build-mode discrepancy or an intentional stage check. After about 20 repairs,
   run the full campaign and paired performance checks. Investigate an observed
   material slowdown earlier.
4. Run Cargo, GDB, Office and campaigns serially. Independent reads and
   artifact analysis can overlap. Rust builds are disk-I/O intensive. Run
   ordinary Cargo commands in the owning workspace with `CARGO_TARGET_DIR` unset.
   Reuse its default `target/` and binaries in place. Keep build directories in
   place on retry and choose a fresh log path. Use `/tmp/` for probes, scripts
   and comparison outputs.
   Prefer pure Rust and keep upstream checkouts read-only. Pause for a failed
   crate update or a major dependency issue.

Run the single-case commands from the test-suite root. The ID below selects the next case.

```sh
cargo build -p ooxmlsdk-pdf-test --bin office_pdf_campaign --release
case_dir=$(mktemp -d /tmp/office-golden.XXXXXXXX)
target/release/office_pdf_campaign prepare-audit-one \
  --configuration-id 5cefe7406117e7de6b8fcd9f2ebb739a1f25b6653066ac78cdc5d2f2135e8d36 --task "$case_dir/task.json"
target/release/office_pdf_campaign audit-one \
  --task "$case_dir/task.json" --result "$case_dir/result.json" --write-artifacts true
jq '{verdict,page_index,line_index,message}' "$case_dir/result.json"
input=$(jq -r '.assignment | "corpus/\(.corpus)/\(.file)"' "$case_dir/task.json")
target/release/office_pdf_campaign render-one \
  --task "$case_dir/task.json" --input "$PWD/$input" --output "$case_dir/candidate.pdf"
```

A PASS can leave an old failure artifact under `target/office-golden/`.
`render-one` requires a new output and accepts changed-source derivatives with
the original configured task. Campaign page indices start at zero. Publish a
fresh `/tmp/ab.png` with `/tmp/ab.json` identifying the source, PDFs, binary,
page and settings. The comparison uses PDFium width 1333, flags 17, white
background and a raw maximum-channel difference amplified 6×.

The current stage ledger is `/tmp/ooxmlsdk-repair-resume-20260912/ledger/`.
`current-pass-union.jsonl` covers accepted and pending PASSes. Freeze that
whole file outside the new audit output directory.

```sh
repair_stage=/tmp/ooxmlsdk-repair-resume-20260912
cp "$repair_stage/ledger/current-pass-union.jsonl" /tmp/frozen-protected-union.jsonl
python3 scripts/audit_office_pdf_pass_union.py --full \
  --baseline /tmp/frozen-protected-union.jsonl \
  --previous-results "$repair_stage/checkpoint-batch-82-full-v1799/results.jsonl" \
  --output-root /tmp/fresh-golden-audit --jobs 12 --timeout-seconds 180
```

Use the current release binary for the audit. Add `--build` when it needs rebuilding. Check exact
identity coverage, every protected PASS, infrastructure errors and timings in
`summary.json`. For a scoped audit omit `--full`, add `--require-all-pass` and
supply a matching identity set. Compare performance with the retained executable
in the same worker/cache mode. [Performance method](/tmp/ooxmlsdk-knowledge/performance-comparison.md)

Run formatting and strict release Clippy from each owning root at closure.

| Workspace | Commands |
| --- | --- |
| Implementation | `cargo fmt --all` · `cargo clippy --workspace --all-targets --release -- -D warnings` |
| Suite | `cargo fmt --all` · `cargo clippy --workspace --tests --release -- -D warnings` |
| emfsdk when changed | `cargo fmt --all` · `cargo clippy --workspace --all-targets --all-features --release -- -D warnings` |

## Office and GDB commands

Check `~/.codex/rules/default.rules` and the known working commands in `/tmp/`.
Invoke authorized `pwsh.exe` and `gdb` directly with the owning workdir,
without shell wrappers, pipes or redirection. Convert actual paths with
`wslpath -w`. In Bash keep the PowerShell expression in single quotes.

```sh
pwsh.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command '& "\\wsl.localhost\Ubuntu-26.04\tmp\case\probe.ps1"'
```

Keep the process-level execution policy and the quoted `-Command` invocation for
WSL UNC scripts. Shortened `-File` commands have failed before Office started.
The configured worker is `scripts/invoke_office_pdf_worker.ps1`. Use a new
empty output directory, match export options and all four locale/time-zone
fields, snapshot and restore Office options, and close the owned process.
For Word TOCs and fields pin both print-time update switches. Verify the
expected exports and observations. A preparation script alone supplies no
evidence of Office behavior.

From the suite root, build dev when a breakpoint needs symbols.

```sh
cargo build -p ooxmlsdk-pdf-test --bin office_pdf_campaign
gdb -q -batch -x /tmp/case.gdb --args target/debug/office_pdf_campaign
```

Use the authorized `gdb` prefix in `require_escalated` mode for ptrace.
Disable debuginfod for local code and resolve the Rust printer path using
`rustc --print sysroot`. Set the inferior's arguments in the GDB file.

```gdb
set pagination off
set confirm off
set debuginfod enabled off
set logging file /tmp/case-gdb.log
set logging overwrite on
set logging enabled on
set args render-one --task /tmp/case-task.json --input /absolute/source.docx --output /tmp/fresh-gdb.pdf
break path/to/source.rs:LINE
run
p $_exitcode
```

Verify that the breakpoint resolved, the intended observations were captured,
and the inferior exited normally. For C# observers, syntax checks, PDF
extraction pitfalls, calibrated views and uncommon command errors see the
[detailed command notes](/tmp/ooxmlsdk-knowledge/office-golden-command-details.md).

## Source Map

Office configured output is the target. Start with the relevant local spec and
implementation, then use primary online sources or controlled Office observations
to resolve gaps. Read complete functions and their consumers. Use this index to
choose a route; do not scan every project for each bug.

| Need | Durable route |
| --- | --- |
| ECMA Word, DrawingML, charts, math, MCE, OPC | `references/references/Ecma Office Open XML Part *.md` |
| Office deviations/defaults/extensions | `references/[MS-OI29500]-260519.docx`, `[MS-DOCX]-251113.docx`, `[MS-OE376]-220816.docx`, `[MS-ODRAWXML]-260217.docx` (all in `references/`). Discover existing Markdown with `rg --files --no-ignore references/` first; otherwise read `word/document.xml` from the corresponding ZIP. |
| Microsoft Open XML/API guidance | `../open-xml-docs/`, Microsoft Learn |
| Office fixed-format export policy | `scripts/convert_office_corpus.ps1`, `scripts/probe_office_pdf_options.ps1`; Microsoft Learn [Word](https://learn.microsoft.com/en-us/office/vba/api/word.document.exportasfixedformat), [Excel](https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.exportasfixedformat), [PowerPoint](https://learn.microsoft.com/en-us/office/vba/api/powerpoint.presentation.exportasfixedformat), and [fixed-format extension](https://learn.microsoft.com/en-us/office/pdf/extendingofficepdfexport) documentation |
| Archived Microsoft/Windows examples | `../msdn-code-gallery-microsoft/`, `../msdn-code-gallery-community-{0-9-non-alphabetic,a-c,d-l,s-z}/`; verify each sample's API, provenance, and license |
| VML, GDI, and Win32 contracts | `../win32/`, especially `desktop-src/VML/` |
| Windows API declarations and interop | `../win32metadata/`, `../CsWin32/`, `../WindowsAppSDK/`; `../windows-api-function-cheatsheets/` for discovery, not normative behavior |
| Windows Forms GDI text measurement and padding | `../winforms/src/System.Windows.Forms/System/Windows/Forms/Rendering/TextExtensions.cs` and `../winforms/src/test/unit/System.Windows.Forms/System/Windows/Forms/TextRendererTests.cs` |
| Geometry libraries | Existing `kurbo 0.13.1`, local `../kurbo/kurbo/src/`, owns curves/paths/strokes. [geo](https://docs.rs/geo/latest/geo/) is a candidate for polygon operations/indexed queries; [spade](https://docs.rs/spade/latest/spade/) for constrained triangulation. Neither is currently imported. Preserve Office fill rules, event/source-face ownership and material interpolation; ordinary buffering/retriangulation is not a direct replacement. Assessment: `/tmp/ooxmlsdk-audit-performance/geometry-libraries.md`. |
| Conservative visible-effect bounds | `../wpf/src/Microsoft.DotNet.Wpf/src/WpfGfx/core/uce/drawingcontext.cpp` (`GetClippedWorldSpaceBounds`); `../core/drawinglayer/source/primitive2d/{shadow,glow}primitive2d.cxx`; `../skia/src/core/SkImageFilter.cpp`; [Direct2D custom-effect bounds](https://learn.microsoft.com/en-us/windows/win32/direct2d/custom-effects). Reject only complete conservative effect support at its final coordinate owner; an off-page caster can still cast a visible shadow. |
| Geometry performance and active-edge algorithms | `../wpf/src/Microsoft.DotNet.Wpf/src/WpfGfx/core/geometry/scanner.{cpp,h}` (`CActiveList`, candidate heap); [CGAL straight-skeleton event propagation](https://doc.cgal.org/latest/Straight_skeleton_2/classCGAL_1_1Straight__skeleton__builder__2.html). Preserve event ties and winding predicates when adding indexes. Measure Office export separately from process startup/open and SDK rendering separately from comparison/diagnostic rerenders. |
| Windows rendering, printing, and XPS | `../Windows-classic-samples/`, `../Win2D/`; `../wpf/src/Microsoft.DotNet.Wpf/src/ReachFramework/Serialization/XpsImageSerializationService.cs`, `../wpf/src/Microsoft.DotNet.Wpf/src/System.Printing/CPP/src/GDIExporter/gdibitmap.cpp`, `../wpf/src/Microsoft.DotNet.Wpf/src/WpfGfx/core/common/Gamma.{cpp,h}`, `../wpf/src/Microsoft.DotNet.Wpf/src/WpfGfx/core/sw/swlib/swglyphpainter.cpp`, and `../wpf/src/Microsoft.DotNet.Wpf/src/WpfGfx/core/resources/{BlurEffect,DropShadowEffect}.cpp` |
| Direct2D path coverage and device grids | `../win32/desktop-src/Direct2D/`, local `d2d1.h` in `../win32metadata/`; Microsoft [D3D11.3 functional specification](https://microsoft.github.io/DirectX-Specs/d3d/archive/D3D11_3_FunctionalSpec.htm), especially fixed-point rasterization and per-path resolve. The standard sample patterns do not by themselves establish which profile an Office render target uses. |
| Package, schema, validators, fixtures | `../Open-XML-SDK/`; local ZIP implementation evidence in `../zip2/`. Recovery/save/comparator route: `/tmp/ooxmlsdk-knowledge/word-zip-header-recovery.md`. |
| WordprocessingML transforms and content controls | `../Open-Xml-PowerTools/` as supplemental implementation evidence |
| DOCX import and visible layout | `../core/sw/`, `../core/oox/`, matching `qa/` |
| Independent Rust Word implementation | `../wordcraft/crates/{docx,layout,fonts,pdf}/`: OOXML inheritance, paragraph/float/table flow, cache ownership and glyph adapters. Read its `docs/{layout-parity,testing}.md` for observation/font limits; Mac observations and Krilla export do not establish Windows Office policy. Focused routes: `/tmp/ooxmlsdk-knowledge/wordcraft-reference-assessment.md`. |
| HTML altChunk parsing | `../html5ever/html5ever/src/{tokenizer,tree_builder}/` for HTML tokenization and tree construction; `../rust-cssparser/src/` for CSS syntax, stylesheet/declaration parsing and error recovery |
| CSS selector matching and computed styles | `../stylo/selectors/{parser,matching}.rs` (standalone selector engine); `../stylo/style/dom.rs` and `../stylo/style/properties/cascade.rs` (full Stylo engine adapters and cascade). Keep Word-specific import and pagination policy in our layout model; browser CSS behavior alone does not establish Office behavior. |
| XLSX import and print layout | `../core/sc/source/filter/oox/`, `../core/sc/source/ui/view/printfun.cxx`, `../core/sc/qa/` |
| PPTX import and fixed pages | `../core/oox/source/ppt/`, `../core/oox/source/drawingml/`, `../core/sd/qa/` |
| LibreOffice PDF export | `../core/vcl/source/pdf/`, `../core/filter/source/pdf/`, `../core/officecfg/registry/schema/org/openoffice/Office/Common.xcs`, `../core/vcl/qa/cppunit/pdfexport/` |
| DEFLATE algorithm versus Office codec selection | `../wine/libs/zlib/{deflate,trees}.c`; [stock zlib](https://github.com/madler/zlib), [zlib-rs algorithm differences](https://trifectatech.org/blog/zlib-rs-in-firefox/). `/tmp/ooxmlsdk-bug59058-pagination/image-codec/` has actual native trial-size probes. Compression format compatibility does not establish identical size or image-policy decisions. |
| JPEG sampling and MCU edge padding | `../wine/libs/jpeg/{jcprepct,jcsample,jccoefct,jfdctint}.c`; distinguish input right-edge expansion from padding completed downsampled row groups. Native vectors: `/tmp/ooxmlsdk-stress002-xlsx-20261011/native-jpeg-padding-v258/`. |
| PDF catalog, actions, metadata, conformance | Adobe PDF Reference/pdfmark; `../pdf-issues/` for errata with their approval status; `../pdf-writer/`, `../krilla/`, and object-level `../lopdf/` tests for implementation evidence |
| OpenType contract | current Microsoft OpenType pages; `../OpenType-Specification/` is a historical mirror |
| Font parsing, shaping, bidi, breaking | `../fontations/`, `../harfrust/`, `../parley/{parley_engine,parley,fontique}/`; `../cosmic-text/` for source-cluster/bidi/fallback implementation comparisons (not PDF extraction or Office layout policy) |
| PDF comparison and output mechanisms | test code, `../pdfium-render/`, `../krilla/`, `../typst/crates/typst-pdf/`, `../cairo/`, `../tiny-skia/` |
| Geometry and graphics types | `../kurbo/`, `../color/`, `../peniko/` |
| EMF/WMF/GDI/OLE/CFB | local Microsoft specs, `../emfsdk/`, `../olecfsdk/`, `../libgdiplus/`, `../reactos/`, `../wine/` |
| Locale, generated resources and font fallback | `../icu4x/`; local `[MS-DOC]` FFM and Win32 font association/linking documentation. Word policy and shared font fallback need separate evidence. |
| CJK/ruby counterexamples | `../clreq/`, `../klreq/`, `../simple-ruby/`, `../i18n-tests/`, W3C JLREQ |
| OfficeMath/UnicodeMath | ECMA-376, Microsoft deviations, `../UnicodeMathML/` |
| Independent spreadsheet behavior | `../poi/`, `../EPPlus/`, `../ClosedXML/` |

Local implementations supply algorithms and counterexamples, not proof of Office
policy. Check provenance/license; read complete relevant sections and consumers.
Reuse the existing Markdown specs instead of reconverting them.
The `references/references/` paths above are relative to the **test-suite root**.
Discover ignored converted specs with `rg --files --no-ignore references/`;
use the actual full filename instead of guessing a shortened Part1 filename.
Before using optional PDF inspection libraries, check the available tools;
`qpdf --qdf --object-streams=disable`, `pdftotext`, `pdftoppm` and `mutool` are
available in the current environment; Python `fitz` is not.

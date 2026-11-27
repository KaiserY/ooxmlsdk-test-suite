# Pandoc Round-Trip

| Field | Value |
| --- | --- |
| Corpus path | `corpus/Pandoc` |
| Manifest | `corpus/Pandoc/manifest.toml` |
| Source | `https://github.com/jgm/pandoc` |
| License | GPL-2.0-or-later |
| License files | `licenses/Pandoc/COPYING.md`, `licenses/Pandoc/COPYRIGHT` |

## Current Status

| Total files | Round-trip candidates | Open-only | Invalid | Known failures | Last run | Passed | Failed |
| ---: | ---: | ---: | ---: | ---: | --- | ---: | ---: |
| 235 | 235 | 0 | 0 | 0 | 2026-11-19 | 235 | 0 |

The imported corpus covers Pandoc's DOCX, PPTX, and XLSX reader/writer fixtures:

| Extension | Files |
| --- | ---: |
| `docx` | 131 |
| `pptx` | 103 |
| `xlsx` | 1 |

Six byte-identical PPTX paths are omitted from the import; the retained paths
are recorded in `corpus/README.md`. The `ns0-reference.docx` fixture now runs
through round-trip: known WordprocessingML namespace aliases are serialized
with a canonical `w` binding, while its synthetic non-schema `sectPr/@type`
attribute is relaxed only for that fixture and part.

## Run Command

```sh
cargo test -p ooxmlsdk-roundtrip-tests --test pandoc_roundtrip -- --ignored
```

## Last Run

```text
test result: ok. 235 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.58s
```

Rechecked for ooxmlsdk 0.15.0 on 2026-11-19 with zip 9.2.2, release
optimization, and the default thread stack. The complete five-corpus run used
`cargo test -p ooxmlsdk-roundtrip-tests --release --no-fail-fast -- --ignored`. Original-package comparison and second-save stability both pass.
The comparator now retains significant Unicode whitespace, leading text before
entities, and inherited `xml:space` content. Existing schema-container formatting
tolerance and manifest classifications are unchanged. Registered Unix extra
fields survive raw copying without the former `unreserved` workaround.

Current failures: none.

The lane uses the shared eager two-generation package comparison model described
for the Open-XML-SDK corpus.

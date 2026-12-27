# LibreOffice Round-Trip

| Field | Value |
| --- | --- |
| Corpus path | `corpus/LibreOffice` |
| Manifest | `corpus/LibreOffice/manifest.toml` |
| Source | `https://github.com/LibreOffice/core` |
| License | MPL-2.0 |
| License files | `licenses/LibreOffice/COPYING.MPL`, `licenses/LibreOffice/COPYING.LGPL`, `licenses/LibreOffice/COPYING` |

## Current Status

| Total files | Round-trip candidates | Open-only | Invalid | Known failures | Last run | Passed | Failed |
| ---: | ---: | ---: | ---: | ---: | --- | ---: | ---: |
| 3391 | 3358 | 7 | 26 | 0 | 2026-12-27 | 3391 | 0 |

The imported corpus preserves LibreOffice core-relative paths for supported
Office package fixtures only.

Extension distribution:

| Extension | Files |
| --- | ---: |
| `docx` | 2249 |
| `docm` | 16 |
| `dotx` | 4 |
| `dotm` | 1 |
| `xlsx` | 547 |
| `xlsm` | 14 |
| `pptx` | 552 |
| `pptm` | 1 |
| `potx` | 4 |
| `vsdx` | 2 |
| `vstx` | 1 |

## Run Command

```sh
cargo test -p ooxmlsdk-roundtrip-tests --test libreoffice_roundtrip -- --ignored
```

## Last Run

```text
test result: ok. 3391 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.57s
```

The Visio files were added on 2026-12-27 and pass with KaiserY/ooxmlsdk#41 to
KaiserY/ooxmlsdk#44.

Rechecked for ooxmlsdk 0.16.0 on 2026-12-10 with zip 9.2.2, release
optimization, and the default thread stack. The complete five-corpus run used
`cargo test -p ooxmlsdk-roundtrip-tests --release --no-fail-fast -- --ignored`. Original-package comparison and second-save stability both pass.
The comparator now retains significant Unicode whitespace, leading text before
entities, and inherited `xml:space` content. Existing schema-container formatting
tolerance and manifest classifications are unchanged. Registered Unix extra
fields survive raw copying without the former `unreserved` workaround.

`package/qa/cppunit/data/two-zips.docx` remains a round-trip fixture. It contains
two concatenated archives with competing document texts. Zero-offset-first
recovery preserves text `1`, matching the existing configured Office golden and
the SDK's pre-upgrade behavior; zip 9.2.2 automatic detection selects text `2`.
A dedicated package test asserts `1` for file/memory and eager/lazy readers and
save/reopen. Upstream LibreOffice rejects this malformed input in normal mode
and only requires recovery not to crash; that does not establish a common ZIP
selection rule across readers.

Three malformed packages now use `open_only`, which requires successful eager
parsing and main-part lookup. Their existing lossless-save failures were:

- `package/qa/cppunit/data/unicode-path.docx`: first save reports
  `Duplicate filename: word/document.xml`.
- `package/qa/cppunit/data/casing.docx`: complete relationship graph differs.
- `sw/qa/core/data/ooxml/pass/tdf93284.docx`: complete relationship graph differs.

All three failures reproduce with the SDK XML reader restored to the merged
baseline, before canonical XML comparison.

Upstream expectations support import/recovery checks for these fixtures:

- `unicode-path.docx` is a corrupt ZIP rejection test. Its ZIP header filenames
  conflict with the Unicode path extra fields; upstream `testUnicodeDOCX`
  requires an opening exception. Apache POI imports the same bytes and also
  requires rejection.
- `casing.docx` contains both `WORD/DOCUMENT.XML` and `word/document.xml` with
  different payloads. Upstream `testCaseInsensitiveDOCX` requires rejection
  for duplicate OPC part names. The current graph failure shows a relationship
  source changing from `word/document.xml` to `WORD/document.xml`; treating
  this solely as harmless case normalization would miss the conflicting parts.
- `tdf93284.docx` is in the import `pass` directory, which checks successful
  loading, not lossless package round-trip. Its `word/document.xml.rels` has
  duplicate `rId5` and `rId6`: font/theme relationships collide with image
  relationships. The SDK's existing first-wins recovery omits the two later
  image edges on save, reducing the complete graph from 84 to 82 edges.
  An import or recovery test fits this fixture better than exact graph
  preservation.

Duplicate-ID recovery varies by implementation. Apache POI's
`PackageRelationshipCollection` overwrites an earlier entry with the same ID;
the SDK retains the first. Open XML SDK's default packaging backend requires
unique relationship IDs (see
[`System.IO.Packaging`](https://github.com/dotnet/runtime/blob/v10.0.2/src/libraries/System.IO.Packaging/src/System/IO/Packaging/InternalRelationshipCollection.cs)).
Source inspection does not establish a shared repair behavior for this fixture.

The rejection assertions are in upstream
[`package/qa/cppunit/test_zippackage.cxx`](https://github.com/LibreOffice/core/blob/master/package/qa/cppunit/test_zippackage.cxx).
The import directory runner is in
[`unotest/source/cpp/filters-test.cxx`](https://github.com/LibreOffice/core/blob/master/unotest/source/cpp/filters-test.cxx).
Package loading policy is unchanged. The open-only main-part check compares
Word part names without ASCII case sensitivity, allowing the imported
`WORD/DOCUMENT.XML` spelling while still requiring a parsed Word main part.

All three configured Office PDFs are approved `OpenAndRepair` recovery
references and remain protected PASSes. Their golden coverage is retained
through existing, source-hash-bound recovery overrides. Ordinary open-only
fixtures remain excluded. See
[the golden PDF entry point](../ooxmlsdk-pdf-test/corpus_pdf_conv.md).

Invalid expectations currently cover empty/non-OOXML files, encrypted CDFV2
packages, corrupt ZIP packages, and LibreOffice fixtures that require repair
mode rather than normal OOXML package loading.

## Office ZIP repair comparison

The first-save comparison for Word packages follows Office recovery when ZIP
central and local header filenames conflict for `word/document.xml`. It walks
the original central directory, recognizes that path in either header, and
uses the first matching record's payload as the expected document. A conflict
involving that path must actually exist; matching headers keep the ordinary
lossless comparison. This is a structural rule for Word packages, independent
of corpus paths, filenames, hashes, or document text.

One observed fixture is
`xmlsecurity/qa/unit/signing/data/signature-forgery-cdh-lfh.docx`, which remains
a round-trip fixture. It deliberately exchanges two central-directory filenames with
respect to their local headers. Original entry 3 has local name
`word/document.xml`, central name `aaaaaaaaaaaaaaaaa`, and text
`OOXML test file without any signature.` Entry 4 has the reverse names and a
different document. Both payloads have valid checksums; the conflict concerns
which payload is the document, rather than XML serialization loss.

Eight controlled Word `OpenAndRepair` probes distinguish normal, reverse,
both-swapped, and reordered directory cases, plus relationship/style name
recovery and UTF-8 flags. Four subsequent `SaveAs2` controls retain the chosen
document and produce consistent ZIP headers. Observed Word executable and
WWLIB versions were **16.0.20527.20150**. This establishes repair support, not
normal-package validity or signature validity. The configured Office golden
also uses entry 3. Upstream
[`testInvalidZIP`](https://github.com/LibreOffice/core/blob/master/xmlsecurity/qa/unit/signing/signing.cxx)
explicitly approves a broken-package repair request and requires a broken
signature. Microsoft's
[`Documents.Open`](https://learn.microsoft.com/en-us/office/vba/api/word.documents.open)
documents the separate `OpenAndRepair` option.

The comparator reads the expected document from the untouched source archive,
independently of the SDK reader. It compares the complete recovered XML with
the first saved document; it does not skip
document content comparison or use SDK output to construct the expectation.
All other original ZIP entries, the public part graph, and the complete
relationship graph retain their existing checks. Both saved generations must
reopen, and the second save must retain the exact entry set, strictly canonical
XML, binary payloads, and relationships. Conflicts in other part names receive
no recovery allowance. Negative controls retain strict checks for the competing
document, unrelated parts, ordinary matching headers, and second-save changes;
synthetic normal/reverse/both-swapped/reordered controls verify the general rule.

The independent public package test also checks the exact Office-selected text
for file/memory and lazy/eager readers, successful save/reopen twice, and ZIP
header consistency. This exception does not change manifest classifications,
the generic XML tolerance rules, configured golden PDFs, or their acceptance
gates. No new dependency is needed.

## CFB Round-Trip

| Total files | Round-trip candidates | Unsupported | Invalid | Last run | Passed | Failed |
| ---: | ---: | ---: | ---: | --- | ---: | ---: |
| 790 | 690 | 28 | 72 | 2026-07-11 | 790 | 0 |

```sh
cargo test -p olecfsdk-roundtrip-tests --test libreoffice_cfb_roundtrip -- --ignored
```

```text
test result: ok. 790 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.30s
```

Each valid CFB fixture is opened, rebuilt, reopened, compared by its logical
storage/stream tree and stream bytes, then rebuilt and checked a second time.
LibreOffice's RC4-wrapped regression fixtures are unwrapped in memory with the
upstream corpus key before applying the same checks. Unsupported entries cover
raw pre-CFB Office formats and mislabeled non-CFB files; invalid entries cover
empty, malformed, and deliberately corrupt fixtures.

The build-time manifest audit rejects missing fixtures, duplicate
`cfb_roundtrip` entries, unsupported extensions, escaping paths, and empty
reasons. Files without an exception entry default to round-trip, so every
scanned fixture generates exactly one test.

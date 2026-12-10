use ooxmlsdk_pdf_test::{
    PdfSummary, libreoffice_fixture, pdf_page_count_for_fixture, pdf_summary_for_fixture,
};

fn fixture(name: &str) -> std::path::PathBuf {
    libreoffice_fixture(name)
}

fn render_summary(name: &str) -> PdfSummary {
    pdf_summary_for_fixture(&fixture(name)).unwrap()
}

fn raw_page(summary: &PdfSummary, page_index: usize) -> &ooxmlsdk_pdf_test::RawPageSummary {
    summary
        .raw_pages
        .iter()
        .find(|page| page.page_index == page_index)
        .unwrap_or_else(|| panic!("missing raw page summary for page {page_index}"))
}

fn page_object_count(summary: &PdfSummary, page_index: usize) -> usize {
    let page = summary
        .page_objects
        .iter()
        .find(|page| page.page_index == page_index)
        .unwrap_or_else(|| panic!("missing page object summary for page {page_index}"));
    page.text_objects
        + page.path_objects
        + page.image_objects
        + page.shading_objects
        + page.form_objects
        + page.unsupported_objects
}

#[test]
// Source: ../core/vcl/qa/cppunit/pdfexport/pdfexport2.cxx:testTdf161346
fn pdfexport_fixture_fdo47811_word2013_has_two_pages() {
    assert_eq!(
        pdf_page_count_for_fixture(&fixture("fdo47811-1_Word2013.docx")).unwrap(),
        2
    );
}

#[test]
// Source: ../core/vcl/qa/cppunit/pdfexport/pdfexport.cxx:testTdf142133
fn pdfexport_fixture_tdf142133_preserves_google_link_annotation() {
    let summary = render_summary("tdf142133.docx");
    assert_eq!(summary.page_count, 1);
    let page = raw_page(&summary, 0);
    assert_eq!(page.annotation_count, 1);
    assert_eq!(page.annotations.len(), 1);
    assert_eq!(page.annotations[0].type_name.as_deref(), Some("Annot"));
    assert_eq!(page.annotations[0].subtype_name.as_deref(), Some("Link"));
    assert_eq!(
        page.annotations[0].action_uri.as_deref(),
        Some("https://google.com/")
    );
}

#[test]
// Source: ../core/vcl/qa/cppunit/pdfexport/pdfexport2.cxx:testTdf152246
fn pdfexport_fixture_content_control_rtl_prints_all_choice_labels() {
    let summary = render_summary("content-control-rtl.docx");
    assert_eq!(summary.page_count, 1);
    let text = summary
        .text
        .as_deref()
        .expect("extract printed choice labels");
    assert_eq!(text.matches("Choose an item").count(), 5);
    let page = raw_page(&summary, 0);
    assert!(
        page.annotations
            .iter()
            .all(|annotation| annotation.subtype_name.as_deref() != Some("Widget"))
    );
}

#[test]
// Source: ../core/svx/qa/unit/svdraw.cxx:testPageViewDrawLayerClip
fn pdfexport_fixture_page_view_draw_layer_clip_matches_page_object_counts() {
    let summary = render_summary("page-view-draw-layer-clip.docx");
    assert_eq!(summary.page_count, 2);
    assert_eq!(page_object_count(&summary, 0), 3);
    assert_eq!(page_object_count(&summary, 1), 2);
}

#[test]
// Source: ../core/sw/qa/core/text/itrform2.cxx:testContentControlHeaderPDFExport
fn pdfexport_fixture_content_control_header_preserves_page_two_text_objects() {
    let summary = render_summary("content-control-header.docx");
    assert!(summary.page_count >= 2);

    let page_two_text_objects = summary
        .text_objects
        .iter()
        .filter(|object| object.page_index == 1)
        .count();
    assert_eq!(page_two_text_objects, 3);
}

#[test]
// Source: ../core/sw/qa/extras/uiwriter/uiwriter8.cxx:testTdf131728
fn pdfexport_fixture_tdf131728_preserves_bookmark_order() {
    let summary = render_summary("sw/qa/extras/uiwriter/data/tdf131728.docx");
    assert_eq!(summary.page_count, 1);
    assert_eq!(
        summary.outlines,
        [
            "Article 1. Definitions",
            " Apple",
            " Bread",
            " Cable",
            " Cable",
            "Article 2. Three style separators in one line!",
            " Heading 2",
            " Heading 2 Again",
        ]
    );
}

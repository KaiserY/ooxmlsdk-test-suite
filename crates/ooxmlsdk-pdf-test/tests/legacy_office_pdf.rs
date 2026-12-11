use ooxmlsdk_pdf_test::{pdf_summary_for_fixture, workspace_root};

#[test]
fn binary_word_prints_the_main_story() {
    let fixture = workspace_root().join("corpus/Apache-POI/test-data/document/simple.doc");
    let summary = pdf_summary_for_fixture(&fixture).unwrap();
    assert_eq!(summary.page_count, 1);
    let text = summary.text.expect("extract printed DOC text");
    assert!(text.contains("This is a simple file created with Word 97-SR2."));
}

#[test]
fn binary_excel_prints_cells_and_omits_empty_sheets() {
    let fixture = workspace_root().join("corpus/Apache-POI/test-data/spreadsheet/Simple.xls");
    let summary = pdf_summary_for_fixture(&fixture).unwrap();
    assert_eq!(summary.page_count, 1);
    assert_eq!(summary.text.as_deref().unwrap().trim(), "replaceMe");
}

#[test]
fn binary_powerpoint_prints_slide_text_and_color() {
    let fixture =
        workspace_root().join("corpus/Apache-POI/test-data/slideshow/Single_Coloured_Page.ppt");
    let summary = pdf_summary_for_fixture(&fixture).unwrap();
    assert_eq!(summary.page_count, 1);
    let text = summary.text.as_deref().expect("extract printed PPT text");
    assert!(text.contains("This bit is blue and italic"));
    assert!(
        summary.text_objects.iter().any(|object| {
            object.text.contains("blue and italic")
                && object.fill_color.as_deref() == Some("#333399@ff")
        }),
        "PPT text objects: {:?}",
        summary.text_objects
    );
}

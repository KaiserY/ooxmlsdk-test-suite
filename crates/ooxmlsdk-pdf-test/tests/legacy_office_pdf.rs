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
    let dir = workspace_root().join("corpus/Apache-POI/test-data/spreadsheet");
    for (name, expected) in [
        ("Simple.xls", "replaceMe"),
        // Excel opens this FilePass workbook without a prompt and omits its comment.
        ("50833.xls", "test cell value"),
    ] {
        let summary = pdf_summary_for_fixture(&dir.join(name)).unwrap();
        assert_eq!(summary.page_count, 1, "{name}");
        assert_eq!(summary.text.as_deref().unwrap().trim(), expected, "{name}");
    }
}

#[test]
fn excel_5_prints_byte_string_cells_from_the_book_stream() {
    let fixture = workspace_root().join("corpus/Apache-POI/test-data/spreadsheet/59074.xls");
    let summary = pdf_summary_for_fixture(&fixture).unwrap();
    let text = summary.text.expect("extract BIFF5 labels");
    assert!(text.contains("NL0011622006"));
    assert!(text.contains("XPAR"));
}

#[test]
fn excel_95_prints_cached_formulas_and_skips_module_sheets() {
    let fixture = workspace_root().join("corpus/Apache-POI/test-data/spreadsheet/60284.xls");
    let summary = pdf_summary_for_fixture(&fixture).unwrap();
    assert_eq!(summary.page_count, 5);
    let text = summary.text.expect("extract cached BIFF5 results");
    assert!(text.contains("8.57E-03 mW"));
    assert!(text.contains(">60 dB"));
}

#[test]
fn excel_macro_sheet_prints_literal_formulas() {
    let fixture = workspace_root().join("corpus/Apache-POI/test-data/spreadsheet/60405.xls");
    let summary = pdf_summary_for_fixture(&fixture).unwrap();
    assert_eq!(summary.page_count, 2);
    let text = summary.text.expect("extract displayed formulas");
    assert!(text.contains("=ALIGNMENT("));
    assert!(text.contains("=COLUMN.WIDTH("));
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

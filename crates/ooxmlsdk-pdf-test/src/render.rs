use std::fs::File;
use std::path::Path;

use ooxmlsdk_pdf::{
    PdfConversionOutput, PdfFontAuditOutput, PdfOptions, convert_doc, convert_doc_with_diagnostics,
    convert_doc_with_font_audit, convert_docx, convert_docx_with_diagnostics,
    convert_docx_with_font_audit, convert_ppt, convert_ppt_with_diagnostics,
    convert_ppt_with_font_audit, convert_pptx, convert_pptx_with_diagnostics,
    convert_pptx_with_font_audit, convert_xls, convert_xls_with_diagnostics,
    convert_xls_with_font_audit, convert_xlsx, convert_xlsx_with_diagnostics,
    convert_xlsx_with_font_audit,
};

use crate::Result;

pub fn render_fixture_pdf(fixture: &Path) -> Result<Vec<u8>> {
    let options = PdfOptions {
        source_file_name: fixture
            .file_name()
            .and_then(|name| name.to_str())
            .map(ToString::to_string),
        ..PdfOptions::default()
    };
    render_fixture_pdf_with_options(fixture, options)
}

pub fn render_fixture_pdf_with_options(fixture: &Path, options: PdfOptions) -> Result<Vec<u8>> {
    let file = File::open(fixture)?;
    match normalized_extension(fixture).as_deref() {
        Some("pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm") => {
            Ok(convert_pptx(file, options)?)
        }
        Some("ppt" | "pps" | "pot") => Ok(convert_ppt(file, options)?),
        Some("xlsx" | "xlsm" | "xltx" | "xltm") => Ok(convert_xlsx(file, options)?),
        Some("xls" | "xlt") => Ok(convert_xls(file, options)?),
        Some("doc" | "dot") => render_word_fixture(|| convert_doc(file, options)),
        _ => render_word_fixture(|| convert_docx(file, options)),
    }
}

pub fn render_fixture_pdf_with_diagnostics(
    fixture: &Path,
    options: PdfOptions,
) -> Result<PdfConversionOutput> {
    let file = File::open(fixture)?;
    match normalized_extension(fixture).as_deref() {
        Some("pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm") => {
            Ok(convert_pptx_with_diagnostics(file, options)?)
        }
        Some("ppt" | "pps" | "pot") => Ok(convert_ppt_with_diagnostics(file, options)?),
        Some("xlsx" | "xlsm" | "xltx" | "xltm") => {
            Ok(convert_xlsx_with_diagnostics(file, options)?)
        }
        Some("xls" | "xlt") => Ok(convert_xls_with_diagnostics(file, options)?),
        Some("doc" | "dot") => render_word_fixture(|| convert_doc_with_diagnostics(file, options)),
        _ => render_word_fixture(|| convert_docx_with_diagnostics(file, options)),
    }
}

pub fn render_fixture_pdf_with_font_audit(
    fixture: &Path,
    options: PdfOptions,
) -> Result<PdfFontAuditOutput> {
    let file = File::open(fixture)?;
    match normalized_extension(fixture).as_deref() {
        Some("pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm") => {
            Ok(convert_pptx_with_font_audit(file, options)?)
        }
        Some("ppt" | "pps" | "pot") => Ok(convert_ppt_with_font_audit(file, options)?),
        Some("xlsx" | "xlsm" | "xltx" | "xltm") => Ok(convert_xlsx_with_font_audit(file, options)?),
        Some("xls" | "xlt") => Ok(convert_xls_with_font_audit(file, options)?),
        Some("doc" | "dot") => render_word_fixture(|| convert_doc_with_font_audit(file, options)),
        _ => render_word_fixture(|| convert_docx_with_font_audit(file, options)),
    }
}

fn render_word_fixture<T: Send>(
    render: impl FnOnce() -> ooxmlsdk_pdf::Result<T> + Send,
) -> Result<T> {
    if !cfg!(debug_assertions) {
        return Ok(render()?);
    }
    // Real fixtures nest text boxes in drawing canvases. Their debug layout
    // needs room for several paragraph-formatting frames on one thread.
    let result = std::thread::scope(|scope| {
        let worker = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, render)?;
        Ok::<_, std::io::Error>(
            worker
                .join()
                .unwrap_or_else(|error| std::panic::resume_unwind(error)),
        )
    })?;
    Ok(result?)
}

fn normalized_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
}

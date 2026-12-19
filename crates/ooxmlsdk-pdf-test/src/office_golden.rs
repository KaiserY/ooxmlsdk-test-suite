use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use icu_locale_core::Locale;
use icu_time::zone::WindowsParser;
use icu_time::zone::iana::IanaParserExtended;
use image::ImageFormat;
use jiff::{SignedDuration, Timestamp};
use ooxmlsdk_pdf::{FieldUpdateDateTime, PdfConversionDiagnostics, PdfFontAudit};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use unicode_bidi::{BidiClass, bidi_class};
use unicode_bidi_mirroring::get_mirrored;

use crate::office_pdf_campaign::{OfficeFamily, OfficeSourceFormat};
use crate::pdf_extract::{
    ImageSummary, PdfTextScope, PopplerLayoutPages, RenderedPagePairError,
    first_pdf_page_text_mismatch, pdf_font_structure, pdf_page_dimensions, pdftotext_page,
    pdftotext_page_raw, visit_rendered_page_pairs,
};
use crate::pdf_painted_glyphs::{
    PaintedGlyphComparison, PaintedGlyphPage, compare_painted_glyph_pages, compare_painted_glyphs,
    glyph_backed_text_fidelity, painted_glyph_pages,
};
use crate::pdf_semantic_source::inspect_docx_semantics;
use crate::{
    CalibrationError, PdfBounds, PdfSummary, PixelRect, RenderedPageImage, Result, parse_pdf_rect,
    workspace_root,
};

const RASTER_WIDTH: i32 = 1_333;
// Compare the first glyph's baseline origin and horizontal ink bounds rather
// than loose vertical edges: those edges include font-descriptor differences
// between Office's simple TrueType subsets and our CID subsets. Width stays at
// a tighter relative bound below.
// Preserve the original vector allowance for small pages, and express the
// wider-page allowance in samples at the same fixed-width raster used by the
// visible-output contract. Seven whole samples include one endpoint-
// quantization sample for the independently produced PDFs, while keeping A4,
// Letter, and widescreen pages comparable without making narrow custom pages
// stricter.
const TEXT_EDGE_TOLERANCE_MIN_PT: f32 = 2.5;
const TEXT_EDGE_TOLERANCE_RASTER_PIXELS: f32 = 7.0;
const EXACT_IMAGE_PLACEMENT_RASTER_PIXELS: f32 = 1.0;
const TEXT_WIDTH_TOLERANCE_RATIO: f32 = 0.01;
const EARLY_TEXT_PREFLIGHT_MIN_PAGES: usize = 8;
const EARLY_TEXT_PREFLIGHT_MIN_PDF_BYTES: usize = 4 * 1024 * 1024;
const TEXT_MASK_PADDING_PT: f32 = 1.0;
// ECMA-376 theme tint/shade uses an HSL round trip before the result is
// represented as 8-bit RGB. Accept one final quantization step between PDF
// producers; alpha remains exact.
const TEXT_COLOR_CHANNEL_TOLERANCE: u8 = 1;
// ISO paper sizes convert to fractional PDF points, while Office serializes
// the MediaBox through its fixed-output device grid. Keep this well below one
// rendered pixel while accepting the observed sub-tenth-point quantization.
const MEDIA_BOX_TOLERANCE_PT: f32 = 0.1;

#[derive(Clone, Copy, Debug)]
pub struct OfficeGoldenCase<'a> {
    pub id: &'a str,
    pub corpus: &'a str,
    pub source: &'a str,
    pub source_sha256: &'a str,
    pub golden_sha256: &'a str,
    pub environment_id: &'a str,
    pub ui_language: &'a str,
    pub format_locale: &'a str,
}

#[derive(Clone, Copy, Debug)]
pub struct VisualTolerance {
    pub significant_channel_delta: u8,
    pub max_significant_pixel_fraction: f64,
    pub max_mean_absolute_channel_delta: f64,
}

impl VisualTolerance {
    /// Shared starting contract for Office golden comparisons.
    ///
    /// The significant-pixel threshold absorbs rasterizer antialiasing noise;
    /// the fraction and mean limits remain independent so a sparse large error
    /// and a broad low-contrast error are both observable.
    pub const OFFICE_FIXED_OUTPUT: Self = Self {
        significant_channel_delta: 16,
        max_significant_pixel_fraction: 0.009,
        max_mean_absolute_channel_delta: 1.5,
    };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualDiffMetrics {
    pub page_pixels: usize,
    pub total_pixels: usize,
    pub masked_pixels: usize,
    pub significant_pixels: usize,
    pub significant_pixel_fraction: f64,
    pub mean_absolute_channel_delta: f64,
    pub max_channel_delta: u8,
    pub localized_graphics_regions: usize,
    pub max_localized_graphics_significant_pixel_fraction: f64,
    pub max_localized_graphics_mean_absolute_channel_delta: f64,
}

#[derive(Clone, Debug)]
pub struct OfficeGoldenReport {
    pub case_id: String,
    pub candidate: PdfSummary,
    pub golden: PdfSummary,
    pub page_diffs: Vec<VisualDiffMetrics>,
    pub artifact_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum OfficeGoldenComparisonLayer {
    Identity,
    Conversion,
    PdfExtraction,
    PageGeometry,
    Text,
    Font,
    VisibleOutput,
    ComparisonArtifact,
}

impl OfficeGoldenComparisonLayer {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Conversion => "conversion",
            Self::PdfExtraction => "pdf-extraction",
            Self::PageGeometry => "page-geometry",
            Self::Text => "text",
            Self::Font => "font",
            Self::VisibleOutput => "visible-output",
            Self::ComparisonArtifact => "comparison-artifact",
        }
    }
}

impl std::str::FromStr for OfficeGoldenComparisonLayer {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "identity" => Ok(Self::Identity),
            "conversion" => Ok(Self::Conversion),
            "pdf-extraction" => Ok(Self::PdfExtraction),
            "page-geometry" => Ok(Self::PageGeometry),
            "text" => Ok(Self::Text),
            "font" => Ok(Self::Font),
            "visible-output" => Ok(Self::VisibleOutput),
            "comparison-artifact" => Ok(Self::ComparisonArtifact),
            _ => Err(format!("unknown Office golden comparison layer {value:?}")),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OfficeGoldenFailure {
    pub layer: OfficeGoldenComparisonLayer,
    pub diagnostic_kind: OfficeGoldenDiagnosticKind,
    pub page_index: Option<usize>,
    pub line_index: Option<usize>,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum OfficeGoldenDiagnosticKind {
    #[default]
    Unclassified,
    Identity,
    CandidateConversion,
    PdfExtraction,
    PageCount,
    PageGeometry,
    TextContent,
    TextStyle,
    TextReconstruction,
    TextLineCount,
    TextLineContent,
    TextHorizontalBounds,
    TextBaseline,
    FontIntegrity,
    FontAssignment,
    VisibleOutput,
    ComparisonArtifact,
}

impl OfficeGoldenDiagnosticKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unclassified => "unclassified",
            Self::Identity => "identity",
            Self::CandidateConversion => "candidate-conversion",
            Self::PdfExtraction => "pdf-extraction",
            Self::PageCount => "page-count",
            Self::PageGeometry => "page-geometry",
            Self::TextContent => "text-content",
            Self::TextStyle => "text-style",
            Self::TextReconstruction => "text-reconstruction",
            Self::TextLineCount => "text-line-count",
            Self::TextLineContent => "text-line-content",
            Self::TextHorizontalBounds => "text-horizontal-bounds",
            Self::TextBaseline => "text-baseline",
            Self::FontIntegrity => "font-integrity",
            Self::FontAssignment => "font-assignment",
            Self::VisibleOutput => "visible-output",
            Self::ComparisonArtifact => "comparison-artifact",
        }
    }
}

impl std::str::FromStr for OfficeGoldenDiagnosticKind {
    type Err = String;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        match value {
            "unclassified" => Ok(Self::Unclassified),
            "identity" => Ok(Self::Identity),
            "candidate-conversion" => Ok(Self::CandidateConversion),
            "pdf-extraction" => Ok(Self::PdfExtraction),
            "page-count" => Ok(Self::PageCount),
            "page-geometry" => Ok(Self::PageGeometry),
            "text-content" => Ok(Self::TextContent),
            "text-style" => Ok(Self::TextStyle),
            "text-reconstruction" => Ok(Self::TextReconstruction),
            "text-line-count" => Ok(Self::TextLineCount),
            "text-line-content" => Ok(Self::TextLineContent),
            "text-horizontal-bounds" => Ok(Self::TextHorizontalBounds),
            "text-baseline" => Ok(Self::TextBaseline),
            "font-integrity" => Ok(Self::FontIntegrity),
            "font-assignment" => Ok(Self::FontAssignment),
            "visible-output" => Ok(Self::VisibleOutput),
            "comparison-artifact" => Ok(Self::ComparisonArtifact),
            _ => Err(format!("unknown Office golden diagnostic kind {value:?}")),
        }
    }
}

impl OfficeGoldenFailure {
    fn new(layer: OfficeGoldenComparisonLayer, error: impl fmt::Display) -> Self {
        let diagnostic_kind = match layer {
            OfficeGoldenComparisonLayer::Identity => OfficeGoldenDiagnosticKind::Identity,
            OfficeGoldenComparisonLayer::Conversion => {
                OfficeGoldenDiagnosticKind::CandidateConversion
            }
            OfficeGoldenComparisonLayer::PdfExtraction => OfficeGoldenDiagnosticKind::PdfExtraction,
            OfficeGoldenComparisonLayer::PageGeometry => OfficeGoldenDiagnosticKind::PageGeometry,
            OfficeGoldenComparisonLayer::Text => OfficeGoldenDiagnosticKind::Unclassified,
            OfficeGoldenComparisonLayer::Font => OfficeGoldenDiagnosticKind::FontIntegrity,
            OfficeGoldenComparisonLayer::VisibleOutput => OfficeGoldenDiagnosticKind::VisibleOutput,
            OfficeGoldenComparisonLayer::ComparisonArtifact => {
                OfficeGoldenDiagnosticKind::ComparisonArtifact
            }
        };
        Self {
            layer,
            diagnostic_kind,
            page_index: None,
            line_index: None,
            message: error.to_string(),
        }
    }

    fn diagnostic(
        layer: OfficeGoldenComparisonLayer,
        diagnostic_kind: OfficeGoldenDiagnosticKind,
        error: impl fmt::Display,
    ) -> Self {
        Self {
            layer,
            diagnostic_kind,
            page_index: None,
            line_index: None,
            message: error.to_string(),
        }
    }

    fn at(mut self, page_index: usize, line_index: Option<usize>) -> Self {
        self.page_index = Some(page_index);
        self.line_index = line_index;
        self
    }

    fn with_artifacts(mut self, artifact_dir: &Path) -> Self {
        self.message = format!("{}; artifacts={}", self.message, artifact_dir.display());
        self
    }
}

impl fmt::Display for OfficeGoldenFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.layer.as_str(), self.message)
    }
}

impl std::error::Error for OfficeGoldenFailure {}

type DetailedResult<T> = std::result::Result<T, OfficeGoldenFailure>;

pub fn compare_office_golden(
    case: OfficeGoldenCase<'_>,
    tolerance: VisualTolerance,
) -> Result<OfficeGoldenReport> {
    compare_office_golden_detailed(case, tolerance)
        .map_err(|error| CalibrationError::OfficeGolden(error.to_string()))
}

pub fn compare_office_golden_detailed(
    case: OfficeGoldenCase<'_>,
    tolerance: VisualTolerance,
) -> DetailedResult<OfficeGoldenReport> {
    compare_office_golden_detailed_with_artifacts(case, tolerance, true)
}

pub(crate) fn compare_office_golden_detailed_with_artifacts(
    case: OfficeGoldenCase<'_>,
    tolerance: VisualTolerance,
    write_failure_artifacts: bool,
) -> DetailedResult<OfficeGoldenReport> {
    compare_office_golden_detailed_inner(
        case,
        tolerance,
        write_failure_artifacts,
        false,
        None,
        true,
        &mut None,
    )
}

pub(crate) fn compare_office_golden_detailed_with_prevalidated_options(
    case: OfficeGoldenCase<'_>,
    options: ooxmlsdk_pdf::PdfOptions,
    tolerance: VisualTolerance,
    write_artifacts: bool,
    retained_candidate: &mut Option<Vec<u8>>,
) -> DetailedResult<OfficeGoldenReport> {
    compare_office_golden_detailed_inner(
        case,
        tolerance,
        write_artifacts,
        write_artifacts,
        Some(options),
        false,
        retained_candidate,
    )
}

fn compare_office_golden_detailed_inner(
    case: OfficeGoldenCase<'_>,
    tolerance: VisualTolerance,
    write_failure_artifacts: bool,
    write_page_artifacts: bool,
    configured_options: Option<ooxmlsdk_pdf::PdfOptions>,
    verify_conversion_manifest: bool,
    retained_candidate: &mut Option<Vec<u8>>,
) -> DetailedResult<OfficeGoldenReport> {
    let mut stage_trace = OfficeGoldenStageTrace::new(case);
    let root = workspace_root();
    let source_path = root.join("corpus").join(case.corpus).join(case.source);
    let extension = source_path
        .extension()
        .and_then(|extension| extension.to_str());
    let family = extension.and_then(OfficeFamily::from_extension);
    let golden_path = root
        .join(OfficeSourceFormat::from_path(&source_path).directory())
        .join(case.corpus)
        .join(format!("{}.pdf", case.source));
    let manifest_record = verify_conversion_manifest
        .then(|| verify_manifest_record(&root, case))
        .transpose()
        .map_err(|error| OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error))?;

    let source_bytes = fs::read(&source_path)
        .map_err(|error| OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error))?;
    verify_sha256("source", &source_path, &source_bytes, case.source_sha256)
        .map_err(|error| OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error))?;
    let golden_pdf = fs::read(&golden_path)
        .map_err(|error| OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error))?;
    verify_sha256("golden", &golden_path, &golden_pdf, case.golden_sha256)
        .map_err(|error| OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error))?;
    stage_trace.mark("identity");
    let options = if let Some(options) = configured_options {
        options
    } else {
        let jpeg_quality = (family == Some(OfficeFamily::Word)).then_some(75);
        let field_update_datetime =
            matches!(family, Some(OfficeFamily::Word | OfficeFamily::PowerPoint))
                .then(|| {
                    reference_field_update_datetime(
                        &root,
                        manifest_record
                            .as_ref()
                            .expect("default options require a verified conversion manifest"),
                    )
                })
                .transpose()
                .map_err(|error| {
                    OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error)
                })?;
        let field_update_time_zone = field_update_datetime
            .is_some()
            .then(|| {
                reference_field_update_time_zone(
                    &root,
                    manifest_record
                        .as_ref()
                        .expect("default options require a verified conversion manifest"),
                )
            })
            .transpose()
            .map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Identity, error)
            })?;
        ooxmlsdk_pdf::PdfOptions {
            // Word's print-optimized ExportAsFixedFormat path recompresses JPEG
            // image XObjects at quality 75. The four independently converted
            // sdtContent.docx records preserve the source dimensions and 220-DPI
            // density while changing the embedded stream from quality 95 to 75.
            // Do not impose that Word-specific policy on PowerPoint: the
            // gridSpacing-cy-0 Office PDF preserves all decoded source-JPEG
            // samples exactly in a lossless image XObject.
            jpeg_quality,
            source_file_name: source_path
                .file_name()
                .and_then(|name| name.to_str())
                .map(ToString::to_string),
            ui_language: Some(case.ui_language.to_string()),
            format_locale: Some(case.format_locale.to_string()),
            field_update_datetime,
            field_update_time_zone,
            ..Default::default()
        }
    };
    let diagnostic_options = options.clone();
    let candidate_output = crate::render::render_fixture_pdf_with_font_audit(&source_path, options)
        .map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Conversion, error)
        })?;
    // Single-case visual review can retain the exact bytes compared below.
    // Campaign workers drop their local buffer as soon as the audit ends.
    let candidate_pdf = retained_candidate.insert(candidate_output.pdf).as_slice();
    let candidate_font_audit = candidate_output.audit;
    let mut candidate_diagnostics = CandidateDiagnosticsState::Uncollected;
    stage_trace.mark("candidate-render");

    if let Err(error) = validate_candidate_font_contract(candidate_pdf, &candidate_font_audit) {
        let error = OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::Font, error);
        if !write_failure_artifacts {
            return Err(error);
        }
        collect_candidate_diagnostics(
            &source_path,
            &diagnostic_options,
            &mut candidate_diagnostics,
        );
        let artifact_dir = write_candidate_artifact(
            case.id,
            candidate_pdf,
            &golden_pdf,
            &candidate_font_audit,
            &candidate_diagnostics,
            &[0],
        )
        .map_err(|artifact_error| {
            OfficeGoldenFailure::new(
                OfficeGoldenComparisonLayer::ComparisonArtifact,
                artifact_error,
            )
        })?;
        return Err(error.with_artifacts(&artifact_dir));
    }
    stage_trace.mark("font-contract");

    // Page-count mismatches are common while growing XLSX coverage. Detect
    // them with lopdf's page tree before PDFium walks every text character and
    // page object in multi-megabyte, thousand-row reference PDFs.
    let candidate_page_dimensions = pdf_page_dimensions(candidate_pdf).map_err(|error| {
        OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
    })?;
    let golden_page_dimensions = pdf_page_dimensions(&golden_pdf).map_err(|error| {
        OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
    })?;
    stage_trace.mark("page-dimensions");
    let candidate_page_count = candidate_page_dimensions.len();
    let golden_page_count = golden_page_dimensions.len();
    if candidate_page_count != golden_page_count {
        let error = OfficeGoldenFailure::diagnostic(
            OfficeGoldenComparisonLayer::PageGeometry,
            OfficeGoldenDiagnosticKind::PageCount,
            CalibrationError::OfficeGolden(format!(
                "case {} page count mismatch: candidate={}, golden={}",
                case.id, candidate_page_count, golden_page_count
            )),
        );
        if !write_failure_artifacts {
            return Err(error);
        }
        collect_candidate_diagnostics(
            &source_path,
            &diagnostic_options,
            &mut candidate_diagnostics,
        );
        let trace_page = candidate_page_count
            .saturating_sub(1)
            .min(golden_page_count);
        let artifact_dir = write_candidate_artifact(
            case.id,
            candidate_pdf,
            &golden_pdf,
            &candidate_font_audit,
            &candidate_diagnostics,
            &[trace_page],
        )
        .map_err(|artifact_error| {
            OfficeGoldenFailure::new(
                OfficeGoldenComparisonLayer::ComparisonArtifact,
                artifact_error,
            )
        })?;
        return Err(error.with_artifacts(&artifact_dir));
    }
    if let Some((page_index, (candidate, golden))) = candidate_page_dimensions
        .iter()
        .zip(&golden_page_dimensions)
        .enumerate()
        .find(
            |(_, ((candidate_width, candidate_height), (golden_width, golden_height)))| {
                (candidate_width - golden_width).abs() > MEDIA_BOX_TOLERANCE_PT
                    || (candidate_height - golden_height).abs() > MEDIA_BOX_TOLERANCE_PT
            },
        )
    {
        let error = OfficeGoldenFailure::diagnostic(
            OfficeGoldenComparisonLayer::PageGeometry,
            OfficeGoldenDiagnosticKind::PageGeometry,
            CalibrationError::OfficeGolden(format!(
                "case {} page {page_index} media box mismatch: candidate={candidate:?}, golden={golden:?}",
                case.id
            )),
        )
        .at(page_index, None);
        if !write_failure_artifacts {
            return Err(error);
        }
        collect_candidate_diagnostics(
            &source_path,
            &diagnostic_options,
            &mut candidate_diagnostics,
        );
        let artifact_dir = write_candidate_artifact(
            case.id,
            candidate_pdf,
            &golden_pdf,
            &candidate_font_audit,
            &candidate_diagnostics,
            &[page_index],
        )
        .map_err(|artifact_error| {
            OfficeGoldenFailure::new(
                OfficeGoldenComparisonLayer::ComparisonArtifact,
                artifact_error,
            )
        })?;
        return Err(error.with_artifacts(&artifact_dir));
    }

    // Batch audits suppress artifacts for registered XFAILs, so an
    // authoritative text-content mismatch can stop before character geometry,
    // page objects, raw XObjects, and raster summaries. Passing and diagnostic
    // paths retain the size threshold to avoid reopening every small PDF.
    let run_early_text_preflight = !write_failure_artifacts
        || candidate_page_count >= EARLY_TEXT_PREFLIGHT_MIN_PAGES
        || candidate_pdf.len().max(golden_pdf.len()) >= EARLY_TEXT_PREFLIGHT_MIN_PDF_BYTES;
    let early_text_mismatch = if run_early_text_preflight {
        first_pdf_page_text_mismatch(candidate_pdf, &golden_pdf, unordered_extracted_text_content)
            .map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
        })?
    } else {
        None
    };
    let mut painted_preflight = None;
    if let Some(mismatch) = early_text_mismatch {
        stage_trace.mark("page-text-preflight-mismatch");
        let legacy_symbol_transport_match = if contains_legacy_symbol_transport(&mismatch.candidate)
            || contains_legacy_symbol_transport(&mismatch.golden)
        {
            let candidate_fallback =
                pdftotext_page(candidate_pdf, mismatch.page_index).map_err(|error| {
                    OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                        .at(mismatch.page_index, None)
                })?;
            let golden_fallback =
                pdftotext_page(&golden_pdf, mismatch.page_index).map_err(|error| {
                    OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                        .at(mismatch.page_index, None)
                })?;
            legacy_symbol_unordered_text_equivalent(&candidate_fallback, &golden_fallback)
        } else {
            false
        };
        if !write_failure_artifacts
            && !legacy_symbol_transport_match
            && family == Some(OfficeFamily::Word)
        {
            painted_preflight = compare_painted_glyphs(candidate_pdf, &golden_pdf)
                .ok()
                .filter(|report| glyph_backed_text_fidelity(report).is_ok());
        }
        if !write_failure_artifacts && !legacy_symbol_transport_match && painted_preflight.is_none()
        {
            return Err(OfficeGoldenFailure::diagnostic(
                OfficeGoldenComparisonLayer::Text,
                OfficeGoldenDiagnosticKind::TextContent,
                format!(
                    "case {} extracted text mismatch on page {}: {}",
                    case.id,
                    mismatch.page_index + 1,
                    describe_text_content_bag_difference(&mismatch.candidate, &mismatch.golden)
                ),
            )
            .at(mismatch.page_index, None));
        }
    }
    stage_trace.mark("page-text");

    // Excel can export complete rotated labels outside the worksheet's print
    // page. Word can preserve off-page portions of its authored text stories.
    let text_scope = if family == Some(OfficeFamily::Excel) {
        PdfTextScope::PageIntersectingObjects
    } else {
        PdfTextScope::AllObjects
    };
    let candidate =
        PdfSummary::from_bytes_for_golden(candidate_pdf, text_scope).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
        })?;
    let golden = PdfSummary::from_bytes_for_golden(&golden_pdf, text_scope).map_err(|error| {
        OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
    })?;
    stage_trace.mark("pdf-summary");

    let text_contract =
        match assert_page_geometry_contract(case.id, &candidate, &golden).and_then(|()| {
            assert_text_contract(case.id, &candidate, &golden, candidate_pdf, &golden_pdf)
        }) {
            Ok(text_contract) => text_contract,
            Err(error) => {
                if matches!(
                    error.diagnostic_kind,
                    OfficeGoldenDiagnosticKind::TextContent
                        | OfficeGoldenDiagnosticKind::TextLineContent
                ) && family == Some(OfficeFamily::Word)
                {
                    let painted_contract = glyph_backed_text_contract(
                        &source_path,
                        &candidate,
                        &golden,
                        (candidate_pdf, &golden_pdf),
                        &diagnostic_options,
                        &mut candidate_diagnostics,
                        painted_preflight.take(),
                    );
                    if let Ok(text_contract) = painted_contract {
                        text_contract
                    } else {
                        let mut error = error;
                        if let Err(reason) = painted_contract {
                            error
                                .message
                                .push_str(&format!("; painted-text proof rejected: {reason}"));
                        }
                        if !write_failure_artifacts {
                            return Err(error);
                        }
                        collect_candidate_diagnostics(
                            &source_path,
                            &diagnostic_options,
                            &mut candidate_diagnostics,
                        );
                        let artifact_dir = write_candidate_artifact(
                            case.id,
                            candidate_pdf,
                            &golden_pdf,
                            &candidate_font_audit,
                            &candidate_diagnostics,
                            &[0],
                        )
                        .map_err(|artifact_error| {
                            OfficeGoldenFailure::new(
                                OfficeGoldenComparisonLayer::ComparisonArtifact,
                                artifact_error,
                            )
                        })?;
                        let _ = write_painted_glyph_diagnostic_artifact(
                            &artifact_dir,
                            candidate_pdf,
                            &golden_pdf,
                        );
                        return Err(error.with_artifacts(&artifact_dir));
                    }
                } else {
                    if !write_failure_artifacts {
                        return Err(error);
                    }
                    collect_candidate_diagnostics(
                        &source_path,
                        &diagnostic_options,
                        &mut candidate_diagnostics,
                    );
                    let artifact_dir = write_candidate_artifact(
                        case.id,
                        candidate_pdf,
                        &golden_pdf,
                        &candidate_font_audit,
                        &candidate_diagnostics,
                        &[0],
                    )
                    .map_err(|artifact_error| {
                        OfficeGoldenFailure::new(
                            OfficeGoldenComparisonLayer::ComparisonArtifact,
                            artifact_error,
                        )
                    })?;
                    if error.diagnostic_kind == OfficeGoldenDiagnosticKind::TextContent {
                        // Supplement the extraction failure; an unsupported font or
                        // unavailable MuPDF must never replace the original verdict.
                        let _ = write_painted_glyph_diagnostic_artifact(
                            &artifact_dir,
                            candidate_pdf,
                            &golden_pdf,
                        );
                    }
                    return Err(error.with_artifacts(&artifact_dir));
                }
            }
        };
    stage_trace.mark("text-contract");

    if let Err(error) =
        assert_text_font_assignment_contract(case.id, &candidate, &golden, &text_contract)
    {
        if !write_failure_artifacts {
            return Err(error);
        }
        collect_candidate_diagnostics(
            &source_path,
            &diagnostic_options,
            &mut candidate_diagnostics,
        );
        let artifact_dir = write_candidate_artifact(
            case.id,
            candidate_pdf,
            &golden_pdf,
            &candidate_font_audit,
            &candidate_diagnostics,
            &[0],
        )
        .map_err(|artifact_error| {
            OfficeGoldenFailure::new(
                OfficeGoldenComparisonLayer::ComparisonArtifact,
                artifact_error,
            )
        })?;
        return Err(error.with_artifacts(&artifact_dir));
    }
    stage_trace.mark("text-font-assignment");
    let text_masks = text_contract.masks;

    let mut page_diffs = Vec::with_capacity(golden.page_count);
    let mut visual_passes = true;
    let mut failing_pages = Vec::new();
    let write_page_artifacts = write_page_artifacts
        || std::env::var("OOXMLSDK_GOLDEN_WRITE_PAGE_ARTIFACTS").is_ok_and(|value| value == "1");
    let mut artifact_dir = if write_page_artifacts {
        Some(
            write_candidate_artifact(
                case.id,
                candidate_pdf,
                &golden_pdf,
                &candidate_font_audit,
                &candidate_diagnostics,
                &[],
            )
            .map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::ComparisonArtifact, error)
            })?,
        )
    } else {
        None
    };
    let mut failure_artifact_metadata_written = false;
    visit_rendered_page_pairs(
        candidate_pdf,
        &golden_pdf,
        RASTER_WIDTH,
        |page_index, candidate_page, golden_page| -> DetailedResult<()> {
            let page_bounds = parse_pdf_rect(&golden.media_boxes[page_index]).map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
            })?;
            let comparison_height_px = candidate_page.height_px.min(golden_page.height_px);
            let localized_graphics = localized_graphics_bounds(
                &candidate,
                &golden,
                page_index,
                page_bounds,
                candidate_page.width_px,
                comparison_height_px,
            )
            .map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
            })?;
            let metrics = visual_diff_metrics(
                candidate_page,
                golden_page,
                tolerance.significant_channel_delta,
                text_masks.get(page_index).map(Vec::as_slice).unwrap_or(&[]),
                &localized_graphics,
                page_bounds,
            )
            .map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::VisibleOutput, error)
            })?;
            let page_passes = metrics.significant_pixel_fraction
                <= tolerance.max_significant_pixel_fraction
                && metrics.mean_absolute_channel_delta <= tolerance.max_mean_absolute_channel_delta
                && metrics.max_localized_graphics_significant_pixel_fraction
                    <= tolerance.max_significant_pixel_fraction
                && metrics.max_localized_graphics_mean_absolute_channel_delta
                    <= tolerance.max_mean_absolute_channel_delta;
            visual_passes &= page_passes;
            if write_page_artifacts {
                write_failure_page_artifacts(
                    artifact_dir
                        .as_deref()
                        .expect("page artifact directory should be initialized"),
                    page_index,
                    candidate_page,
                    golden_page,
                )
                .map_err(|error| {
                    OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::ComparisonArtifact, error)
                })?;
            }
            if !page_passes {
                if write_failure_artifacts {
                    collect_candidate_diagnostics(
                        &source_path,
                        &diagnostic_options,
                        &mut candidate_diagnostics,
                    );
                    if !failure_artifact_metadata_written {
                        artifact_dir = Some(
                            write_candidate_artifact(
                                case.id,
                                candidate_pdf,
                                &golden_pdf,
                                &candidate_font_audit,
                                &candidate_diagnostics,
                                &[page_index],
                            )
                            .map_err(|error| {
                                OfficeGoldenFailure::new(
                                    OfficeGoldenComparisonLayer::ComparisonArtifact,
                                    error,
                                )
                            })?,
                        );
                        failure_artifact_metadata_written = true;
                    }
                    let artifact_dir = artifact_dir
                        .as_deref()
                        .expect("failure artifact directory should be initialized");
                    let mut trace_pages = failing_pages.clone();
                    trace_pages.push(page_index);
                    write_candidate_glyph_pages(artifact_dir, &candidate_diagnostics, &trace_pages)
                        .map_err(|error| {
                            OfficeGoldenFailure::new(
                                OfficeGoldenComparisonLayer::ComparisonArtifact,
                                error,
                            )
                        })?;
                    if !write_page_artifacts {
                        write_failure_page_artifacts(
                            artifact_dir,
                            page_index,
                            candidate_page,
                            golden_page,
                        )
                        .map_err(|error| {
                            OfficeGoldenFailure::new(
                                OfficeGoldenComparisonLayer::ComparisonArtifact,
                                error,
                            )
                        })?;
                    }
                }
                failing_pages.push(page_index);
            }
            page_diffs.push(metrics);
            Ok(())
        },
    )
    .map_err(|error| match error {
        RenderedPagePairError::Pdf(error) => {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
        }
        RenderedPagePairError::Visit(error) => error,
    })?;
    stage_trace.mark("visible-output");

    let report = OfficeGoldenReport {
        case_id: case.id.to_string(),
        candidate,
        golden,
        page_diffs,
        artifact_dir,
    };
    if visual_passes {
        Ok(report)
    } else {
        let max_significant_pixel_fraction = failing_pages
            .iter()
            .map(|&page_index| report.page_diffs[page_index].significant_pixel_fraction)
            .fold(0.0_f64, f64::max);
        let max_mean_absolute_channel_delta = failing_pages
            .iter()
            .map(|&page_index| report.page_diffs[page_index].mean_absolute_channel_delta)
            .fold(0.0_f64, f64::max);
        let max_channel_delta = failing_pages
            .iter()
            .map(|&page_index| report.page_diffs[page_index].max_channel_delta)
            .max()
            .unwrap_or(0);
        let max_localized_graphics_significant_pixel_fraction = failing_pages
            .iter()
            .map(|&page_index| {
                report.page_diffs[page_index].max_localized_graphics_significant_pixel_fraction
            })
            .fold(0.0_f64, f64::max);
        let max_localized_graphics_mean_absolute_channel_delta = failing_pages
            .iter()
            .map(|&page_index| {
                report.page_diffs[page_index].max_localized_graphics_mean_absolute_channel_delta
            })
            .fold(0.0_f64, f64::max);
        let first_failing_page = failing_pages.first().copied();
        let mut failure = OfficeGoldenFailure::new(
            OfficeGoldenComparisonLayer::VisibleOutput,
            format!(
                "case {} exceeds {:?}; failing pages={} ({} of {}); maxima: significant_pixel_fraction={}, mean_absolute_channel_delta={}, max_channel_delta={}, localized_graphics_significant_pixel_fraction={}, localized_graphics_mean_absolute_channel_delta={}; artifacts={}",
                case.id,
                tolerance,
                format_page_ranges(&failing_pages),
                failing_pages.len(),
                report.page_diffs.len(),
                max_significant_pixel_fraction,
                max_mean_absolute_channel_delta,
                max_channel_delta,
                max_localized_graphics_significant_pixel_fraction,
                max_localized_graphics_mean_absolute_channel_delta,
                report
                    .artifact_dir
                    .as_deref()
                    .map_or_else(|| "none".into(), |path| path.display().to_string())
            ),
        );
        if let Some(page_index) = first_failing_page {
            failure = failure.at(page_index, None);
        }
        Err(failure)
    }
}

struct OfficeGoldenStageTrace<'a> {
    enabled: bool,
    case: OfficeGoldenCase<'a>,
    started: Instant,
}

impl<'a> OfficeGoldenStageTrace<'a> {
    fn new(case: OfficeGoldenCase<'a>) -> Self {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        let enabled = *ENABLED.get_or_init(|| {
            std::env::var("OOXMLSDK_GOLDEN_TRACE_STAGES").is_ok_and(|value| value == "1")
        });
        Self {
            enabled,
            case,
            started: Instant::now(),
        }
    }

    fn mark(&mut self, stage: &str) {
        if !self.enabled {
            return;
        }
        eprintln!(
            "office-golden stage {}/{} stage={stage} elapsed_ms={}",
            self.case.corpus,
            self.case.source,
            self.started.elapsed().as_millis()
        );
        self.started = Instant::now();
    }
}

#[derive(Clone, Debug)]
struct ConversionManifestIdentity {
    format: OfficeSourceFormat,
    configuration_id: String,
    status: String,
    reference_engine: String,
    source_sha256: String,
    output_sha256: String,
    environment_id: String,
    output: String,
    converted_at_utc: String,
    elapsed_ms: i64,
    attempts: u32,
}

type ConversionManifestIdentities =
    std::result::Result<BTreeMap<(String, String), ConversionManifestIdentity>, String>;

static CONVERSION_MANIFEST_IDENTITIES: OnceLock<ConversionManifestIdentities> = OnceLock::new();
static BINARY_CONVERSION_MANIFEST_IDENTITIES: OnceLock<ConversionManifestIdentities> =
    OnceLock::new();

fn verify_manifest_record(
    root: &Path,
    case: OfficeGoldenCase<'_>,
) -> Result<ConversionManifestIdentity> {
    let format = OfficeSourceFormat::from_path(Path::new(case.source));
    let identities = match format {
        OfficeSourceFormat::OpenXml => &CONVERSION_MANIFEST_IDENTITIES,
        OfficeSourceFormat::Binary => &BINARY_CONVERSION_MANIFEST_IDENTITIES,
    };
    let records = identities
        .get_or_init(|| load_conversion_manifest_identities(root, format))
        .as_ref()
        .map_err(|error| CalibrationError::OfficeGolden(error.clone()))?;
    let key = (case.corpus.to_string(), case.source.to_string());
    let Some(record) = records.get(&key) else {
        return Err(CalibrationError::OfficeGolden(format!(
            "expected exactly one manifest record for {}/{}, found 0",
            case.corpus, case.source
        )));
    };
    for (field, actual, expected) in [
        ("status", record.status.as_str(), "converted"),
        (
            "reference_engine",
            record.reference_engine.as_str(),
            "Microsoft Office",
        ),
        (
            "source_sha256",
            record.source_sha256.as_str(),
            case.source_sha256,
        ),
        (
            "output_sha256",
            record.output_sha256.as_str(),
            case.golden_sha256,
        ),
        (
            "environment_id",
            record.environment_id.as_str(),
            case.environment_id,
        ),
    ] {
        if actual != expected {
            return Err(CalibrationError::OfficeGolden(format!(
                "manifest field {field} mismatch for {}: actual={actual:?}, expected={expected:?}",
                case.id
            )));
        }
    }
    let expected_output = format!("{}.pdf", case.source);
    if record.output != expected_output {
        return Err(CalibrationError::OfficeGolden(format!(
            "manifest output mismatch for {}",
            case.id
        )));
    }
    Ok(record.clone())
}

fn load_conversion_manifest_identities(
    root: &Path,
    format: OfficeSourceFormat,
) -> std::result::Result<BTreeMap<(String, String), ConversionManifestIdentity>, String> {
    let conversion_root = root.join(format.directory());
    let mut manifest_paths = fs::read_dir(&conversion_root)
        .map_err(|error| format!("could not scan {}: {error}", conversion_root.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join("manifest.jsonl"))
        .filter(|path| path.is_file())
        .collect::<Vec<_>>();
    manifest_paths.sort();

    let mut records = BTreeMap::new();
    for manifest_path in manifest_paths {
        let corpus = manifest_path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("invalid corpus path {}", manifest_path.display()))?;
        let manifest = fs::read_to_string(&manifest_path)
            .map_err(|error| format!("could not read {}: {error}", manifest_path.display()))?;
        for (line_index, line) in manifest.lines().enumerate() {
            let record: Value = serde_json::from_str(line).map_err(|error| {
                format!(
                    "invalid JSON at {}:{}: {error}",
                    manifest_path.display(),
                    line_index + 1
                )
            })?;
            let string = |field: &str| {
                record
                    .get(field)
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .ok_or_else(|| {
                        format!(
                            "missing string field {field:?} at {}:{}",
                            manifest_path.display(),
                            line_index + 1
                        )
                    })
            };
            let unsigned = |field: &str| {
                record.get(field).and_then(Value::as_u64).ok_or_else(|| {
                    format!(
                        "missing unsigned integer field {field:?} at {}:{}",
                        manifest_path.display(),
                        line_index + 1
                    )
                })
            };
            let source = string("file")?;
            let key = (corpus.to_string(), source.clone());
            let identity = ConversionManifestIdentity {
                format,
                configuration_id: string("configuration_id")?,
                status: string("status")?,
                reference_engine: string("reference_engine")?,
                source_sha256: string("source_sha256")?,
                output_sha256: string("output_sha256")?,
                environment_id: string("environment_id")?,
                output: string("output")?,
                converted_at_utc: string("converted_at_utc")?,
                elapsed_ms: i64::try_from(unsigned("elapsed_ms")?).map_err(|_| {
                    format!(
                        "elapsed_ms is out of range at {}:{}",
                        manifest_path.display(),
                        line_index + 1
                    )
                })?,
                attempts: u32::try_from(unsigned("attempts")?).map_err(|_| {
                    format!(
                        "attempts is out of range at {}:{}",
                        manifest_path.display(),
                        line_index + 1
                    )
                })?,
            };
            if records.insert(key, identity).is_some() {
                return Err(format!(
                    "duplicate conversion manifest record for {corpus}/{source}"
                ));
            }
        }
    }
    Ok(records)
}

type ReferenceEnvironmentsResult =
    std::result::Result<crate::office_reference_environment::ReferenceEnvironments, String>;

static REFERENCE_ENVIRONMENTS: OnceLock<ReferenceEnvironmentsResult> = OnceLock::new();
static BINARY_REFERENCE_ENVIRONMENTS: OnceLock<ReferenceEnvironmentsResult> = OnceLock::new();

fn reference_environment(
    root: &Path,
    manifest: &ConversionManifestIdentity,
) -> Result<&'static crate::office_reference_environment::ReferenceEnvironment> {
    let environments = match manifest.format {
        OfficeSourceFormat::OpenXml => &REFERENCE_ENVIRONMENTS,
        OfficeSourceFormat::Binary => &BINARY_REFERENCE_ENVIRONMENTS,
    };
    environments
        .get_or_init(|| {
            crate::office_reference_environment::ReferenceEnvironments::load_for(
                root,
                manifest.format,
            )
        })
        .as_ref()
        .map_err(|error| CalibrationError::OfficeGolden(error.clone()))?
        .get(
            &manifest.environment_id,
            &manifest.configuration_id,
            &manifest.source_sha256,
            &manifest.output_sha256,
        )
        .map_err(CalibrationError::OfficeGolden)
}

fn reference_field_update_datetime(
    root: &Path,
    manifest: &ConversionManifestIdentity,
) -> Result<FieldUpdateDateTime> {
    let environment = reference_environment(root, manifest)?;
    if manifest.attempts != 1 {
        return parse_utc_datetime_in_reference_time_zone(
            &manifest.converted_at_utc,
            &environment.time_zone,
            &environment.culture,
        )
        .map_err(CalibrationError::OfficeGolden);
    }
    let completed_at = manifest
        .converted_at_utc
        .parse::<Timestamp>()
        .map_err(|error| {
            CalibrationError::OfficeGolden(format!(
                "invalid Office golden UTC conversion time {:?}: {error}",
                manifest.converted_at_utc
            ))
        })?;
    // convert_office_corpus.ps1 records `$started` before a source's only
    // conversion attempt, but writes converted_at_utc only after Office has
    // exported the PDF and the harness has validated, copied, and hashed it.
    // A live DATE/TIME field is expanded inside that interval. For a
    // single-attempt record, its recorded start is therefore the stable
    // refresh boundary; with retries, the successful attempt's start is not
    // recoverable and the existing completion timestamp remains authoritative.
    let update_at = completed_at
        .checked_sub(SignedDuration::from_millis(manifest.elapsed_ms))
        .map_err(|error| {
            CalibrationError::OfficeGolden(format!(
                "could not recover Office golden conversion start from {:?} - {}ms: {error}",
                manifest.converted_at_utc, manifest.elapsed_ms
            ))
        })?;
    field_update_datetime_in_reference_time_zone(
        update_at,
        &environment.time_zone,
        &environment.culture,
    )
    .map_err(CalibrationError::OfficeGolden)
}

fn reference_field_update_time_zone(
    root: &Path,
    manifest: &ConversionManifestIdentity,
) -> Result<String> {
    let environment = reference_environment(root, manifest)?;
    reference_iana_time_zone(&environment.time_zone, &environment.culture)
        .map_err(CalibrationError::OfficeGolden)
}

pub(crate) fn parse_utc_datetime_in_reference_time_zone(
    value: &str,
    time_zone: &str,
    culture: &str,
) -> std::result::Result<FieldUpdateDateTime, String> {
    let timestamp = value
        .parse::<Timestamp>()
        .map_err(|error| format!("invalid Office golden UTC conversion time {value:?}: {error}"))?;
    field_update_datetime_in_reference_time_zone(timestamp, time_zone, culture)
}

pub(crate) fn field_update_datetime_in_reference_time_zone(
    timestamp: Timestamp,
    time_zone: &str,
    culture: &str,
) -> std::result::Result<FieldUpdateDateTime, String> {
    let iana_time_zone = reference_iana_time_zone(time_zone, culture)?;
    let local = timestamp.in_tz(&iana_time_zone).map_err(|error| {
        format!(
            "could not apply Office golden time zone {time_zone:?} ({iana_time_zone:?}) to {timestamp:?}: {error}"
        )
    })?;
    Ok(FieldUpdateDateTime {
        year: u16::try_from(local.year()).map_err(|_| {
            format!(
                "Office golden conversion year is out of range: {}",
                local.year()
            )
        })?,
        month: u8::try_from(local.month()).expect("Jiff month is in range"),
        day: u8::try_from(local.day()).expect("Jiff day is in range"),
        hour: u8::try_from(local.hour()).expect("Jiff hour is in range"),
        minute: u8::try_from(local.minute()).expect("Jiff minute is in range"),
        second: u8::try_from(local.second()).expect("Jiff second is in range"),
    })
}

fn reference_iana_time_zone(
    system_time_zone: &str,
    culture: &str,
) -> std::result::Result<String, String> {
    let iana_parser = IanaParserExtended::new();
    let direct = iana_parser.parse(system_time_zone);
    if !direct.time_zone.is_unknown() {
        return Ok(direct.canonical.to_string());
    }

    let region = culture
        .parse::<Locale>()
        .ok()
        .and_then(|locale| locale.id.region);
    let time_zone = WindowsParser::new()
        .parse(system_time_zone, region)
        .ok_or_else(|| {
            format!(
                "unsupported Office golden time zone {system_time_zone:?} for culture {culture:?}"
            )
        })?;
    iana_parser
        .iter()
        .find(|candidate| candidate.time_zone == time_zone)
        .map(|candidate| candidate.canonical.to_string())
        .ok_or_else(|| {
            format!(
                "Office golden time zone {system_time_zone:?} mapped to CLDR identity {:?} without a canonical IANA zone",
                time_zone.as_str()
            )
        })
}

fn verify_sha256(label: &str, path: &Path, bytes: &[u8], expected: &str) -> Result<()> {
    let actual = format!("{:x}", Sha256::digest(bytes));
    if actual != expected {
        return Err(CalibrationError::OfficeGolden(format!(
            "{label} SHA-256 mismatch for {}: actual={actual}, expected={expected}",
            path.display()
        )));
    }
    Ok(())
}

fn assert_page_geometry_contract(
    case_id: &str,
    candidate: &PdfSummary,
    golden: &PdfSummary,
) -> DetailedResult<()> {
    if candidate.page_count != golden.page_count {
        return Err(OfficeGoldenFailure::diagnostic(
            OfficeGoldenComparisonLayer::PageGeometry,
            OfficeGoldenDiagnosticKind::PageCount,
            format!(
                "case {case_id} page count mismatch: candidate={}, golden={}",
                candidate.page_count, golden.page_count
            ),
        ));
    }
    if candidate.media_boxes.len() != golden.media_boxes.len() {
        return Err(OfficeGoldenFailure::diagnostic(
            OfficeGoldenComparisonLayer::PageGeometry,
            OfficeGoldenDiagnosticKind::PageCount,
            format!(
                "case {case_id} media box count mismatch: candidate={}, golden={}",
                candidate.media_boxes.len(),
                golden.media_boxes.len()
            ),
        ));
    }
    for (page_index, (candidate_box, golden_box)) in candidate
        .media_boxes
        .iter()
        .zip(&golden.media_boxes)
        .enumerate()
    {
        let candidate_box = parse_pdf_rect(candidate_box).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                .at(page_index, None)
        })?;
        let golden_box = parse_pdf_rect(golden_box).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                .at(page_index, None)
        })?;
        let max_delta = [
            (candidate_box.left - golden_box.left).abs(),
            (candidate_box.bottom - golden_box.bottom).abs(),
            (candidate_box.right - golden_box.right).abs(),
            (candidate_box.top - golden_box.top).abs(),
        ]
        .into_iter()
        .fold(0.0_f32, f32::max);
        if max_delta > MEDIA_BOX_TOLERANCE_PT {
            return Err(OfficeGoldenFailure::diagnostic(
                OfficeGoldenComparisonLayer::PageGeometry,
                OfficeGoldenDiagnosticKind::PageGeometry,
                format!(
                    "case {case_id} page {page_index} media box mismatch: candidate={candidate_box:?}, golden={golden_box:?}"
                ),
            )
            .at(page_index, None));
        }
    }
    Ok(())
}

fn assert_text_contract(
    case_id: &str,
    candidate: &PdfSummary,
    golden: &PdfSummary,
    candidate_pdf: &[u8],
    golden_pdf: &[u8],
) -> DetailedResult<TextContract> {
    let candidate_text = normalized_page_text(candidate);
    let golden_text = normalized_page_text(golden);
    let candidate_content = page_text_content_bags(&candidate_text);
    let golden_content = page_text_content_bags(&golden_text);
    let mut content_matches = candidate_content == golden_content;
    let mut unconfirmed_page = None;
    let mut pdftotext_confirmed_pdfium_mismatch = false;
    let mut pdftotext_confirmed_ordered_text = false;
    let mut pdftotext_checked_ordered_text = false;
    if !content_matches && candidate_content.len() == golden_content.len() {
        pdftotext_checked_ordered_text = true;
        content_matches = true;
        let mut ordered_text_matches = true;
        let mut candidate_pages = PopplerLayoutPages::new(candidate_pdf, candidate_content.len());
        let mut golden_pages = PopplerLayoutPages::new(golden_pdf, golden_content.len());
        for page_index in 0..candidate_content.len() {
            let candidate_fallback = candidate_pages.page(page_index).map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                    .at(page_index, None)
            })?;
            let golden_fallback = golden_pages.page(page_index).map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                    .at(page_index, None)
            })?;
            // The ordered-text confirmation enables mirror canonicalization in
            // later document-wide line and font comparisons, so Poppler must
            // independently confirm every non-whitespace character in order on
            // every page, including pages where PDFium's unordered content
            // already agrees. Prefer its layout order, which preserves the
            // established confirmation path. If row/column reconstruction alone
            // changes that order, retry in raw content order. PDFium line
            // topology and geometry remain strict immediately below.
            let mut page_ordered_text_matches =
                legacy_symbol_ordered_text_equivalent(&candidate_fallback, &golden_fallback);
            if !page_ordered_text_matches {
                let candidate_ordered =
                    pdftotext_page_raw(candidate_pdf, page_index).map_err(|error| {
                        OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                            .at(page_index, None)
                    })?;
                let golden_ordered =
                    pdftotext_page_raw(golden_pdf, page_index).map_err(|error| {
                        OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                            .at(page_index, None)
                    })?;
                page_ordered_text_matches =
                    legacy_symbol_ordered_text_equivalent(&candidate_ordered, &golden_ordered);
            }
            ordered_text_matches &= page_ordered_text_matches;
            if candidate_content[page_index] != golden_content[page_index]
                && !legacy_symbol_unordered_text_equivalent(&candidate_fallback, &golden_fallback)
            {
                unconfirmed_page = Some(page_index);
                content_matches = false;
                break;
            }
        }
        pdftotext_confirmed_pdfium_mismatch = content_matches;
        pdftotext_confirmed_ordered_text = content_matches && ordered_text_matches;
    }
    if !content_matches {
        let page_index = unconfirmed_page.unwrap_or(0);
        let differing_pages = candidate_content
            .iter()
            .zip(&golden_content)
            .filter(|(candidate, golden)| candidate != golden)
            .count();
        return Err(OfficeGoldenFailure::diagnostic(
            OfficeGoldenComparisonLayer::Text,
            OfficeGoldenDiagnosticKind::TextContent,
            format!(
                "case {case_id} extracted text mismatch on page {} ({differing_pages} pages have different character bags): {}",
                page_index + 1,
                describe_text_mismatch(
                    &candidate_text[page_index],
                    &golden_text[page_index],
                    &candidate_content[page_index],
                    &golden_content[page_index],
                )
            ),
        )
        .at(page_index, None));
    }
    assert_text_style_contract(case_id, candidate, golden)?;
    let mut candidate_lines =
        text_line_contracts(candidate, TextLineGeometry::Pdfium).map_err(|error| {
            OfficeGoldenFailure::diagnostic(
                OfficeGoldenComparisonLayer::Text,
                OfficeGoldenDiagnosticKind::TextReconstruction,
                error,
            )
        })?;
    let mut golden_lines =
        text_line_contracts(golden, TextLineGeometry::Pdfium).map_err(|error| {
            OfficeGoldenFailure::diagnostic(
                OfficeGoldenComparisonLayer::Text,
                OfficeGoldenDiagnosticKind::TextReconstruction,
                error,
            )
        })?;
    if !pdftotext_checked_ordered_text
        && candidate_lines
            .iter()
            .zip(&golden_lines)
            .any(|(candidate, golden)| {
                text_line_topology_differs(
                    candidate,
                    golden,
                    pdftotext_confirmed_pdfium_mismatch,
                    pdftotext_confirmed_ordered_text,
                )
            })
    {
        // A mirrored pair can leave PDFium's unordered page character bag
        // unchanged, so the page-level fallback above is not entered. Require
        // Poppler to independently confirm every ordered non-whitespace
        // character before enabling the same narrowly-scoped mirror
        // canonicalization for that case. The line-topology comparison below
        // remains authoritative for line partitioning.
        pdftotext_confirmed_ordered_text =
            pdftotext_ordered_text_matches(candidate_pdf, golden_pdf, candidate_content.len())?;
        pdftotext_confirmed_pdfium_mismatch = pdftotext_confirmed_ordered_text;
    }
    let reconstruct = candidate_lines
        .iter()
        .zip(&golden_lines)
        .map(|(candidate, golden)| {
            text_line_topology_differs(
                candidate,
                golden,
                pdftotext_confirmed_pdfium_mismatch,
                pdftotext_confirmed_ordered_text,
            )
        })
        .collect::<Vec<_>>();
    if reconstruct.iter().any(|&page| page) {
        // PDFium exposes painted glyph bounds rather than source line
        // ownership. Two unrelated text objects hundreds of points apart can
        // therefore be merged when their font boxes overlap by a fraction of
        // a point on only one side of the comparison. Reconstruct the
        // affected pages using the stricter embedded-font origin test.
        for (summary, lines) in [
            (candidate, &mut candidate_lines),
            (golden, &mut golden_lines),
        ] {
            let embedded =
                text_line_contracts_for_pages(summary, TextLineGeometry::EmbeddedFont, |page| {
                    reconstruct.get(page).copied().unwrap_or(false)
                })
                .map_err(|error| {
                    OfficeGoldenFailure::diagnostic(
                        OfficeGoldenComparisonLayer::Text,
                        OfficeGoldenDiagnosticKind::TextReconstruction,
                        error,
                    )
                })?;
            for ((line, replacement), rebuild) in lines.iter_mut().zip(embedded).zip(&reconstruct) {
                if *rebuild {
                    *line = replacement;
                }
            }
        }
    }
    align_golden_text_lines_by_content_and_position(
        &candidate_lines,
        &mut golden_lines,
        pdftotext_confirmed_pdfium_mismatch,
        pdftotext_confirmed_ordered_text,
    );
    let mut painted_pages = BTreeSet::new();
    let mut glyph_traces = None;
    let masks = loop {
        match assert_text_line_geometry(
            case_id,
            golden,
            &candidate_lines,
            &golden_lines,
            &painted_pages,
            pdftotext_confirmed_pdfium_mismatch,
            pdftotext_confirmed_ordered_text,
        ) {
            Ok(masks) => break masks,
            Err(error) => {
                if !matches!(
                    error.diagnostic_kind,
                    OfficeGoldenDiagnosticKind::TextLineContent
                        | OfficeGoldenDiagnosticKind::TextLineCount
                ) || !error.page_index.is_some_and(|page_index| {
                    candidate_lines[page_index]
                        .iter()
                        .any(detached_marked_lam_alef)
                        && marked_lam_alef_page_matches(
                            candidate_pdf,
                            golden_pdf,
                            page_index,
                            &mut glyph_traces,
                        )
                        && painted_pages.insert(page_index)
                }) {
                    return Err(error);
                }
            }
        }
    };
    Ok(TextContract {
        masks,
        candidate_lines,
        golden_lines,
        painted_pages,
        pdftotext_confirmed_pdfium_mismatch,
        pdftotext_confirmed_ordered_text,
        glyph_backed: false,
    })
}

fn detached_marked_lam_alef(line: &TextLineContract) -> bool {
    let text = extracted_text_content_key(&line.text);
    text.chars().count() == 3
        && ['ل', 'ا', '\u{0651}']
            .iter()
            .all(|value| text.contains(*value))
}

fn marked_lam_alef_transport_matches(candidate: &str, golden: &str) -> bool {
    const MARKED_LAM_ALEF: &str = "لا\u{0651}";
    let key = |text| {
        extracted_text_content_key(&normalize_extracted_text(text))
            .replace("\u{0651}ال", MARKED_LAM_ALEF)
            .replace("ل\u{0651}ا", MARKED_LAM_ALEF)
    };
    let candidate = key(candidate);
    candidate.contains(MARKED_LAM_ALEF) && candidate == key(golden)
}

fn marked_lam_alef_page_matches(
    candidate_pdf: &[u8],
    golden_pdf: &[u8],
    page: usize,
    glyph_traces: &mut Option<(Vec<PaintedGlyphPage>, Vec<PaintedGlyphPage>)>,
) -> bool {
    // PDFium can reconstruct a standalone line from a displaced shadda
    // glyph whose text represents part of the lam-alef cluster. Poppler
    // retains every scalar, but the two producers can transport those
    // three scalars in different orders. Verify the complete page text and
    // use the existing position and paint proof on the visible glyphs.
    let (Ok(candidate_text), Ok(golden_text)) = (
        pdftotext_page(candidate_pdf, page),
        pdftotext_page(golden_pdf, page),
    ) else {
        return false;
    };
    if !marked_lam_alef_transport_matches(&candidate_text, &golden_text) {
        return false;
    }
    if glyph_traces.is_none() {
        let (Ok(candidate), Ok(golden)) = (
            painted_glyph_pages(candidate_pdf),
            painted_glyph_pages(golden_pdf),
        ) else {
            return false;
        };
        *glyph_traces = Some((candidate, golden));
    }
    let Some((candidate, golden)) = glyph_traces.as_ref() else {
        return false;
    };
    let (Some(candidate), Some(golden)) = (candidate.get(page), golden.get(page)) else {
        return false;
    };
    compare_painted_glyph_pages(
        std::slice::from_ref(candidate),
        std::slice::from_ref(golden),
    )
    .is_ok_and(|proof| glyph_backed_text_fidelity(&proof).is_ok())
}

fn glyph_backed_text_contract(
    source_path: &Path,
    candidate: &PdfSummary,
    golden: &PdfSummary,
    pdf_bytes: (&[u8], &[u8]),
    options: &ooxmlsdk_pdf::PdfOptions,
    diagnostics: &mut CandidateDiagnosticsState,
    painted_preflight: Option<PaintedGlyphComparison>,
) -> std::result::Result<TextContract, String> {
    let (candidate_pdf, golden_pdf) = pdf_bytes;
    let painted = match painted_preflight {
        Some(report) => report,
        None => compare_painted_glyphs(candidate_pdf, golden_pdf)?,
    };
    glyph_backed_text_fidelity(&painted)?;
    // PDFium can remove an overlapping character from just one reconstructed
    // line even when both PDFs paint it and Poppler preserves the same ordered
    // page text. Complete transport agreement plus the unchanged strict glyph
    // proof is sufficient, just as in the ordinary text path. A reference whose
    // transport text is also broken still needs the independent source proof.
    if !pdftotext_ordered_text_matches(candidate_pdf, golden_pdf, candidate.page_count)
        .map_err(|error| error.message)?
    {
        collect_candidate_diagnostics(source_path, options, diagnostics);
        let CandidateDiagnosticsState::Collected(layout) = diagnostics else {
            return Err("candidate layout diagnostics are unavailable".into());
        };
        let mut semantic =
            inspect_docx_semantics(source_path, candidate_pdf, golden_pdf, layout, None)?;
        if !semantic.verified()
            && semantic.candidate_authored_missing > 0
            && semantic.candidate_layout_missing == 0
            && semantic.unexpected_layout_extra == 0
            && options.general.page_range.is_some()
        {
            // Page selection is applied after layout. Keep every configured
            // option except selection, and prove complete XML authorship with
            // an SDK companion export. The original selected PDF still owes
            // its per-page layout transport, strict glyphs and graphics.
            let mut full_options = options.clone();
            full_options.general.page_range = None;
            let full_document_pdf =
                crate::render::render_fixture_pdf_with_options(source_path, full_options)
                    .map_err(|error| format!("full-document source proof failed: {error}"))?;
            semantic = inspect_docx_semantics(
                source_path,
                candidate_pdf,
                golden_pdf,
                layout,
                Some(&full_document_pdf),
            )?;
        }
        // Office can map an empty Western space glyph before a generated RTL
        // note label to ZWNJ. Do not insert that PDF transport artifact into
        // the document, or ignore join controls in ordinary text comparison.
        // This branch follows the complete, unchanged painted-glyph proof,
        // preserves all authored controls, and independently checks ordered
        // Poppler text on every page. Only extra reference-side ZWNJs may go.
        let reference_join_padding = !semantic.verified()
            && semantic.complete_transport_coverage()
            && pdftotext_ordered_text_matches_with(
                candidate_pdf,
                golden_pdf,
                candidate.page_count,
                reference_join_padding_equivalent,
            )
            .map_err(|error| error.message)?;
        if !semantic.verified() && !reference_join_padding {
            return Err(format!(
                "candidate source/transport text proof failed: {semantic:?}"
            ));
        }
    }
    let candidate_lines = text_line_contracts(candidate, TextLineGeometry::EmbeddedFont)
        .map_err(|error| error.to_string())?;
    let golden_lines = text_line_contracts(golden, TextLineGeometry::EmbeddedFont)
        .map_err(|error| error.to_string())?;
    let masks = candidate_lines
        .iter()
        .zip(&golden_lines)
        .map(|(candidate, golden)| {
            candidate
                .iter()
                .chain(golden)
                .map(|line| line.bounds)
                .collect::<Vec<_>>()
        })
        .collect();
    Ok(TextContract {
        masks,
        candidate_lines: Vec::new(),
        golden_lines: Vec::new(),
        painted_pages: BTreeSet::new(),
        pdftotext_confirmed_pdfium_mismatch: false,
        pdftotext_confirmed_ordered_text: false,
        glyph_backed: true,
    })
}

fn text_line_topology_differs(
    candidate: &[TextLineContract],
    golden: &[TextLineContract],
    accept_pdfium_bidi_mirroring: bool,
    accept_pdfium_ordered_text_substitutions: bool,
) -> bool {
    candidate.len() != golden.len()
        || candidate.iter().zip(golden).any(|(candidate, golden)| {
            !extracted_text_line_content_equivalent(
                &candidate.text,
                &golden.text,
                accept_pdfium_bidi_mirroring,
                accept_pdfium_ordered_text_substitutions,
            )
        })
}

fn align_golden_text_lines_by_content_and_position(
    candidate: &[Vec<TextLineContract>],
    golden: &mut [Vec<TextLineContract>],
    accept_pdfium_bidi_mirroring: bool,
    accept_pdfium_ordered_text_substitutions: bool,
) {
    for (candidate_page, golden_page) in candidate.iter().zip(golden.iter_mut()) {
        if candidate_page.len() != golden_page.len() {
            continue;
        }
        let mut unmatched = golden_page.iter().cloned().map(Some).collect::<Vec<_>>();
        let mut aligned = Vec::with_capacity(candidate_page.len());
        for candidate_line in candidate_page {
            let candidate_key = extracted_text_line_content_key(
                &candidate_line.text,
                accept_pdfium_bidi_mirroring,
                accept_pdfium_ordered_text_substitutions,
            );
            let has_exact_match = unmatched.iter().flatten().any(|line| {
                extracted_text_line_content_key(
                    &line.text,
                    accept_pdfium_bidi_mirroring,
                    accept_pdfium_ordered_text_substitutions,
                ) == candidate_key
            });
            let Some((best_index, _)) = unmatched
                .iter()
                .enumerate()
                .filter_map(|(index, line)| line.as_ref().map(|line| (index, line)))
                .filter(|(_, line)| {
                    let line_key = extracted_text_line_content_key(
                        &line.text,
                        accept_pdfium_bidi_mirroring,
                        accept_pdfium_ordered_text_substitutions,
                    );
                    if has_exact_match {
                        line_key == candidate_key
                    } else {
                        extracted_text_line_content_equivalent(
                            &candidate_line.text,
                            &line.text,
                            accept_pdfium_bidi_mirroring,
                            accept_pdfium_ordered_text_substitutions,
                        )
                    }
                })
                .map(|(index, line)| {
                    let dx = candidate_line.origin_x - line.origin_x;
                    let dy = candidate_line.origin_y - line.origin_y;
                    (index, dx * dx + dy * dy)
                })
                .min_by(|left, right| left.1.total_cmp(&right.1))
            else {
                return;
            };
            aligned.push(
                unmatched[best_index]
                    .take()
                    .expect("selected golden text line is unmatched"),
            );
        }
        // Line order inferred from PDF text enumeration is not semantic.
        // Pair equal-content lines by their nearest page position so distant
        // columns cannot reorder one another when their baselines differ by a
        // fraction of a point. Geometry is still checked immediately after
        // this alignment with the original strict tolerances.
        *golden_page = aligned;
    }
}

struct TextContract {
    masks: Vec<Vec<PdfBounds>>,
    candidate_lines: Vec<Vec<TextLineContract>>,
    golden_lines: Vec<Vec<TextLineContract>>,
    painted_pages: BTreeSet<usize>,
    pdftotext_confirmed_pdfium_mismatch: bool,
    pdftotext_confirmed_ordered_text: bool,
    glyph_backed: bool,
}

#[derive(Clone, Debug)]
struct TextLineContract {
    text: String,
    font_runs: Vec<TextFontRunContract>,
    bounds: PdfBounds,
    ink_bounds: PdfBounds,
    origin_x: f32,
    origin_y: f32,
    writing_direction: TextWritingDirection,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TextFontRunContract {
    font_name: String,
    text: String,
}

#[derive(Clone, Copy, Debug)]
struct TextWritingDirection {
    angle_degrees: f32,
    advance_x: f32,
    advance_y: f32,
}

impl TextWritingDirection {
    fn from_degrees(angle_degrees: f32) -> Self {
        let angle_degrees = angle_degrees.rem_euclid(360.0);
        let angle_radians = angle_degrees.to_radians();
        Self {
            angle_degrees,
            advance_x: angle_radians.cos(),
            advance_y: angle_radians.sin(),
        }
    }

    fn advance_coordinate(self, x: f32, y: f32) -> f32 {
        x * self.advance_x + y * self.advance_y
    }

    fn cross_coordinate(self, x: f32, y: f32) -> f32 {
        x * -self.advance_y + y * self.advance_x
    }

    fn projected_bounds(self, bounds: PdfBounds, advance_axis: bool) -> (f32, f32) {
        let (axis_x, axis_y) = if advance_axis {
            (self.advance_x, self.advance_y)
        } else {
            (-self.advance_y, self.advance_x)
        };
        let center_x = (bounds.left + bounds.right) * 0.5;
        let center_y = (bounds.bottom + bounds.top) * 0.5;
        let radius = (bounds.right - bounds.left).abs() * 0.5 * axis_x.abs()
            + (bounds.top - bounds.bottom).abs() * 0.5 * axis_y.abs();
        let center = center_x * axis_x + center_y * axis_y;
        (center - radius, center + radius)
    }
}

#[derive(Clone, Debug)]
struct TextCharacterContract {
    text: String,
    font_name: String,
    bounds: PdfBounds,
    ink_bounds: PdfBounds,
    origin_x: f32,
    origin_y: f32,
    writing_direction: TextWritingDirection,
}

fn assert_text_style_contract(
    case_id: &str,
    candidate: &PdfSummary,
    golden: &PdfSummary,
) -> DetailedResult<()> {
    use std::collections::BTreeSet;

    let style_set = |summary: &PdfSummary| {
        summary
            .text_objects
            .iter()
            .enumerate()
            .filter(|(_, object)| !object.text.trim().is_empty())
            .map(|(index, object)| {
                let object = pdfium_visible_text_style_object(&summary.text_objects, index)
                    .unwrap_or(object);
                // PDF /BaseFont is a producer-specific PostScript name (for
                // example, Arial versus ArialMT). Canonicalize separators and
                // the common MT/PSMT foundry suffixes while retaining explicit
                // Bold/Italic markers. The PDF font-family descriptor is not
                // used here because embedded subsets may describe Calibri
                // Light as either "Calibri" or "Calibri Light".
                (
                    canonical_pdf_base_font_name(&object.font_name),
                    object.render_mode.clone(),
                    object.fill_color.clone(),
                )
            })
            .collect::<BTreeSet<_>>()
    };
    let candidate_styles = style_set(candidate);
    let golden_styles = style_set(golden);
    if !text_style_sets_equivalent(&candidate_styles, &golden_styles) {
        return Err(OfficeGoldenFailure::diagnostic(
            OfficeGoldenComparisonLayer::Text,
            OfficeGoldenDiagnosticKind::TextStyle,
            format!(
                "case {case_id} text style set mismatch: candidate={candidate_styles:?}, golden={golden_styles:?}"
            ),
        ));
    }
    // Adobe's PDF reference defines final glyph placement through the complete
    // text rendering matrix. A producer's `Tf` and extracted vertical scale
    // are therefore not independent visible-output contracts. Effective size
    // remains constrained below by glyph baseline and horizontal ink bounds,
    // while family, explicit style, rendering mode, and color are checked here.
    Ok(())
}

fn pdfium_visible_text_style_object(
    objects: &[crate::pdf_extract::TextObjectSummary],
    index: usize,
) -> Option<&crate::pdf_extract::TextObjectSummary> {
    let shadow = objects.get(index)?;
    let foreground = objects.get(index + 1)?;
    if foreground.text.is_empty()
        && foreground.page_index == shadow.page_index
        && foreground.font_name == shadow.font_name
        && foreground.scaled_font_size == shadow.scaled_font_size
        && foreground.unscaled_font_size == shadow.unscaled_font_size
        && foreground.render_mode == shadow.render_mode
        && foreground
            .fill_color
            .as_deref()
            .and_then(parse_pdf_style_color)
            .is_some_and(|(_, alpha)| alpha == u8::MAX)
        && text_object_bounds_are_overlapping_translations(shadow, foreground)
    {
        // ECMA-376 17.3.2.31 places a classic run shadow beneath the text.
        // Word's fixed-format writer paints that shadow first and the opaque
        // foreground second. For tdf139549 it emits one object per layer and
        // glyph; PDFium retains the foreground object's paint and bounds but
        // returns an empty string for that overlapping duplicate. Select the
        // later visible layer for style only. Requiring an adjacent,
        // same-font, same-size, strongly overlapping translation excludes
        // unrelated empty objects and the distinct duplicated text exposed by
        // tdf154370's outline/imprint effects.
        Some(foreground)
    } else {
        None
    }
}

fn text_object_bounds_are_overlapping_translations(
    first: &crate::pdf_extract::TextObjectSummary,
    second: &crate::pdf_extract::TextObjectSummary,
) -> bool {
    const MAX_TRANSLATION_PT: f32 = 3.0;
    const SIZE_TOLERANCE_PT: f32 = 0.1;
    const MIN_OVERLAP_FRACTION: f32 = 0.75;

    let (Some(first), Some(second)) = (
        first
            .bounds
            .as_deref()
            .and_then(|value| parse_pdf_rect(value).ok()),
        second
            .bounds
            .as_deref()
            .and_then(|value| parse_pdf_rect(value).ok()),
    ) else {
        return false;
    };
    let first_width = (first.right - first.left).abs();
    let first_height = (first.top - first.bottom).abs();
    let second_width = (second.right - second.left).abs();
    let second_height = (second.top - second.bottom).abs();
    if first_width <= f32::EPSILON
        || first_height <= f32::EPSILON
        || (first_width - second_width).abs() > SIZE_TOLERANCE_PT
        || (first_height - second_height).abs() > SIZE_TOLERANCE_PT
    {
        return false;
    }

    let first_center_x = (first.left + first.right) * 0.5;
    let first_center_y = (first.bottom + first.top) * 0.5;
    let second_center_x = (second.left + second.right) * 0.5;
    let second_center_y = (second.bottom + second.top) * 0.5;
    if (first_center_x - second_center_x).abs() > MAX_TRANSLATION_PT
        || (first_center_y - second_center_y).abs() > MAX_TRANSLATION_PT
    {
        return false;
    }

    let overlap_width = first.right.min(second.right) - first.left.max(second.left);
    let overlap_height = first.top.min(second.top) - first.bottom.max(second.bottom);
    if overlap_width <= 0.0 || overlap_height <= 0.0 {
        return false;
    }
    let overlap_area = overlap_width * overlap_height;
    let smaller_area = (first_width * first_height).min(second_width * second_height);
    overlap_area / smaller_area >= MIN_OVERLAP_FRACTION
}

fn text_style_sets_equivalent(
    candidate: &std::collections::BTreeSet<(String, String, Option<String>)>,
    golden: &std::collections::BTreeSet<(String, String, Option<String>)>,
) -> bool {
    candidate.len() == golden.len()
        && candidate.iter().all(|candidate_style| {
            golden.iter().any(|golden_style| {
                candidate_style.0 == golden_style.0
                    && candidate_style.1 == golden_style.1
                    && pdf_style_colors_equivalent(&candidate_style.2, &golden_style.2)
            })
        })
        && golden.iter().all(|golden_style| {
            candidate.iter().any(|candidate_style| {
                candidate_style.0 == golden_style.0
                    && candidate_style.1 == golden_style.1
                    && pdf_style_colors_equivalent(&candidate_style.2, &golden_style.2)
            })
        })
}

fn pdf_style_colors_equivalent(candidate: &Option<String>, golden: &Option<String>) -> bool {
    match (candidate, golden) {
        (Some(candidate), Some(golden)) => {
            match (
                parse_pdf_style_color(candidate),
                parse_pdf_style_color(golden),
            ) {
                (Some((candidate_rgb, candidate_alpha)), Some((golden_rgb, golden_alpha))) => {
                    candidate_alpha == golden_alpha
                        && candidate_rgb
                            .into_iter()
                            .zip(golden_rgb)
                            .all(|(candidate, golden)| {
                                candidate.abs_diff(golden) <= TEXT_COLOR_CHANNEL_TOLERANCE
                            })
                }
                _ => candidate == golden,
            }
        }
        (None, None) => true,
        _ => false,
    }
}

fn parse_pdf_style_color(value: &str) -> Option<([u8; 3], u8)> {
    let (rgb, alpha) = value.strip_prefix('#')?.split_once('@')?;
    if rgb.len() != 6 || alpha.len() != 2 {
        return None;
    }
    Some((
        [
            u8::from_str_radix(&rgb[0..2], 16).ok()?,
            u8::from_str_radix(&rgb[2..4], 16).ok()?,
            u8::from_str_radix(&rgb[4..6], 16).ok()?,
        ],
        u8::from_str_radix(alpha, 16).ok()?,
    ))
}

fn canonical_pdf_base_font_name(font_name: &str) -> String {
    // Excel can write the localized family name in a simple TrueType font's
    // BaseFont, while another producer writes its PostScript name. The font
    // embedded in tdf134392's Office PDF declares both SimSun and 宋体 in its
    // name table. Resolve this exact alias before ASCII normalization would
    // erase it; neither another CJK family nor a styled face is equivalent.
    let font_name = match font_name {
        "宋体" => "SimSun",
        other => other,
    };
    let mut normalized = font_name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>();
    if let Some(without_suffix) = normalized.strip_suffix("psmt") {
        normalized.truncate(without_suffix.len());
    } else if let Some(without_suffix) = normalized.strip_suffix("mt") {
        normalized.truncate(without_suffix.len());
    }
    if let Some(without_suffix) = normalized.strip_suffix("regular") {
        normalized.truncate(without_suffix.len());
    }
    // Office commonly emits the PDF Base-14 family name `Times`, while other
    // producers retain the registered family name `Times New Roman` (including
    // the historical `PS` marker). These names identify the same Times family;
    // normalize only this standards-defined alias and preserve all other family
    // distinctions.
    if let Some(style) = normalized.strip_prefix("timesnewromanps") {
        normalized = format!("times{style}");
    } else if let Some(style) = normalized.strip_prefix("timesnewroman") {
        normalized = format!("times{style}");
    }
    normalized
}

fn assert_text_line_geometry(
    case_id: &str,
    golden: &PdfSummary,
    candidate_lines: &[Vec<TextLineContract>],
    golden_lines: &[Vec<TextLineContract>],
    painted_pages: &BTreeSet<usize>,
    accept_pdfium_bidi_mirroring: bool,
    accept_pdfium_ordered_text_substitutions: bool,
) -> DetailedResult<Vec<Vec<PdfBounds>>> {
    let mut masks = vec![Vec::new(); candidate_lines.len()];
    for page_index in 0..candidate_lines.len() {
        let candidate_page = &candidate_lines[page_index];
        let golden_page = &golden_lines[page_index];
        if painted_pages.contains(&page_index) {
            masks[page_index].extend(
                candidate_page
                    .iter()
                    .chain(golden_page)
                    .map(|line| line.bounds),
            );
            continue;
        }
        let golden_page_bounds =
            parse_pdf_rect(&golden.media_boxes[page_index]).map_err(|error| {
                OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                    .at(page_index, None)
            })?;
        let edge_tolerance = text_edge_tolerance_pt(golden_page_bounds);
        if candidate_page.len() != golden_page.len() {
            let line_summary = |lines: &[TextLineContract]| {
                lines
                    .iter()
                    .map(|line| {
                        format!(
                            "{:?}@({},{}),{}deg:{:?}",
                            line.text,
                            line.origin_x,
                            line.origin_y,
                            line.writing_direction.angle_degrees,
                            line.bounds
                        )
                    })
                    .collect::<Vec<_>>()
            };
            return Err(OfficeGoldenFailure::diagnostic(
                OfficeGoldenComparisonLayer::Text,
                OfficeGoldenDiagnosticKind::TextLineCount,
                format!(
                    "case {case_id} page {page_index} text line count mismatch: candidate={}, golden={}; candidate_lines={:?}; golden_lines={:?}",
                    candidate_page.len(),
                    golden_page.len(),
                    line_summary(candidate_page),
                    line_summary(golden_page),
                ),
            )
            .at(page_index, None));
        }
        for (line_index, (candidate_line, golden_line)) in
            candidate_page.iter().zip(golden_page).enumerate()
        {
            if !extracted_text_line_content_equivalent(
                &candidate_line.text,
                &golden_line.text,
                accept_pdfium_bidi_mirroring,
                accept_pdfium_ordered_text_substitutions,
            ) {
                return Err(OfficeGoldenFailure::diagnostic(
                    OfficeGoldenComparisonLayer::Text,
                    OfficeGoldenDiagnosticKind::TextLineContent,
                    format!(
                        "case {case_id} page {page_index} line {line_index} text mismatch: candidate={:?}, golden={:?}",
                        candidate_line.text, golden_line.text
                    ),
                )
                .at(page_index, Some(line_index)));
            }
            if !same_writing_axis(
                candidate_line.writing_direction,
                golden_line.writing_direction,
            ) {
                return Err(OfficeGoldenFailure::diagnostic(
                    OfficeGoldenComparisonLayer::Text,
                    OfficeGoldenDiagnosticKind::TextReconstruction,
                    format!(
                        "case {case_id} page {page_index} line {line_index} writing-axis mismatch: candidate={}deg, golden={}deg; text={:?}",
                        candidate_line.writing_direction.angle_degrees,
                        golden_line.writing_direction.angle_degrees,
                        candidate_line.text
                    ),
                )
                .at(page_index, Some(line_index)));
            }
            // Compare in the golden line's coordinate system. For ordinary
            // horizontal text these are the painted left/right edges and
            // baseline-y. Keep the loose font boxes for line reconstruction
            // and raster masks, but do not treat PDF /Widths as painted ink:
            // Office simple TrueType subsets can declare .notdef widths for
            // Latin-1 characters while placing the correct embedded outlines.
            // Rotated text uses the corresponding projected ink edges.
            let writing_direction = golden_line.writing_direction;
            let (candidate_start, candidate_end) =
                writing_direction.projected_bounds(candidate_line.ink_bounds, true);
            let (golden_start, golden_end) =
                writing_direction.projected_bounds(golden_line.ink_bounds, true);
            let candidate_cross_origin = writing_direction
                .cross_coordinate(candidate_line.origin_x, candidate_line.origin_y);
            let golden_cross_origin =
                writing_direction.cross_coordinate(golden_line.origin_x, golden_line.origin_y);
            let golden_extent = golden_end - golden_start;
            let extent_tolerance =
                (golden_extent.abs() * TEXT_WIDTH_TOLERANCE_RATIO).max(edge_tolerance);
            for (edge, candidate_value, golden_value, tolerance) in [
                (
                    "advance start",
                    candidate_start,
                    golden_start,
                    edge_tolerance,
                ),
                ("advance end", candidate_end, golden_end, extent_tolerance),
                (
                    "cross-axis baseline origin",
                    candidate_cross_origin,
                    golden_cross_origin,
                    edge_tolerance,
                ),
            ] {
                if (candidate_value - golden_value).abs() > tolerance {
                    let diagnostic_kind = if edge == "cross-axis baseline origin" {
                        OfficeGoldenDiagnosticKind::TextBaseline
                    } else {
                        OfficeGoldenDiagnosticKind::TextHorizontalBounds
                    };
                    return Err(OfficeGoldenFailure::diagnostic(
                        OfficeGoldenComparisonLayer::Text,
                        diagnostic_kind,
                        format!(
                            "case {case_id} page {page_index} line {line_index} {edge} mismatch: candidate={candidate_value}, golden={golden_value}, tolerance={tolerance}; text={:?}; candidate_ink_bounds={:?}; golden_ink_bounds={:?}; candidate_bounds={:?}; golden_bounds={:?}",
                            candidate_line.text, candidate_line.ink_bounds, golden_line.ink_bounds, candidate_line.bounds, golden_line.bounds
                        ),
                    )
                    .at(page_index, Some(line_index)));
                }
            }
            masks[page_index].push(union_pdf_bounds(candidate_line.bounds, golden_line.bounds));
        }
    }
    Ok(masks)
}

fn assert_text_font_assignment_contract(
    case_id: &str,
    candidate: &PdfSummary,
    golden: &PdfSummary,
    contract: &TextContract,
) -> DetailedResult<()> {
    if contract.glyph_backed {
        return Ok(());
    }
    let mirror = contract.pdftotext_confirmed_pdfium_mismatch;
    let ordered = contract.pdftotext_confirmed_ordered_text;
    // MS-OI29500 17.3.2.26 assigns fonts by character class, while PDF
    // producers may split the same run into different text objects. Compare
    // the character-level font assignment after spatial line reconstruction.
    'page: for (page_index, (candidate_page, golden_page)) in contract
        .candidate_lines
        .iter()
        .zip(&contract.golden_lines)
        .enumerate()
    {
        if contract.painted_pages.contains(&page_index) {
            continue;
        }
        for (line_index, (candidate_line, golden_line)) in
            candidate_page.iter().zip(golden_page).enumerate()
        {
            if font_runs_match(
                &candidate_line.font_runs,
                &golden_line.font_runs,
                mirror,
                ordered,
            ) {
                continue;
            }
            if font_assignment_character_bag(&candidate_line.font_runs, mirror, ordered)
                == font_assignment_character_bag(&golden_line.font_runs, mirror, ordered)
            {
                if ordered {
                    continue;
                }
                if embedded_baseline_font_assignments_match(
                    case_id, candidate, golden, contract, page_index,
                ) {
                    continue 'page;
                }
            }
            return Err(OfficeGoldenFailure::diagnostic(
                OfficeGoldenComparisonLayer::Font,
                OfficeGoldenDiagnosticKind::FontAssignment,
                format!(
                    "case {case_id} page {page_index} line {line_index} font assignment mismatch: candidate={:?}, golden={:?}",
                    candidate_line.font_runs, golden_line.font_runs
                ),
            )
            .at(page_index, Some(line_index)));
        }
    }
    Ok(())
}

fn font_runs_match(
    candidate: &[TextFontRunContract],
    golden: &[TextFontRunContract],
    mirror: bool,
    ordered: bool,
) -> bool {
    candidate.len() == golden.len()
        && candidate.iter().zip(golden).all(|(candidate, golden)| {
            canonical_pdf_base_font_name(&candidate.font_name)
                == canonical_pdf_base_font_name(&golden.font_name)
                && extracted_text_line_content_equivalent(
                    &candidate.text,
                    &golden.text,
                    mirror,
                    ordered,
                )
        })
}

fn embedded_baseline_font_assignments_match(
    case_id: &str,
    candidate: &PdfSummary,
    golden: &PdfSummary,
    contract: &TextContract,
    page_index: usize,
) -> bool {
    // Overlapping font boxes can interleave characters from separate
    // baselines. Require both reconstructions to separate them and verify
    // the complete page's line geometry and ordered font runs again.
    let reconstruct = |pdf| {
        text_line_contracts_for_pages(pdf, TextLineGeometry::EmbeddedFont, |page| {
            page == page_index
        })
    };
    let (Ok(candidate_lines), Ok(mut golden_lines)) = (reconstruct(candidate), reconstruct(golden))
    else {
        return false;
    };
    if candidate_lines[page_index].len() <= contract.candidate_lines[page_index].len()
        || golden_lines[page_index].len() <= contract.golden_lines[page_index].len()
    {
        return false;
    }
    let mirror = contract.pdftotext_confirmed_pdfium_mismatch;
    align_golden_text_lines_by_content_and_position(
        &candidate_lines,
        &mut golden_lines,
        mirror,
        false,
    );
    assert_text_line_geometry(
        case_id,
        golden,
        &candidate_lines,
        &golden_lines,
        &contract.painted_pages,
        mirror,
        false,
    )
    .is_ok()
        && candidate_lines[page_index]
            .iter()
            .zip(&golden_lines[page_index])
            .all(|(candidate, golden)| {
                font_runs_match(&candidate.font_runs, &golden.font_runs, mirror, false)
            })
}

fn font_assignment_character_bag(
    runs: &[TextFontRunContract],
    accept_pdfium_bidi_mirroring: bool,
    accept_pdfium_ordered_text_substitutions: bool,
) -> BTreeMap<String, Vec<char>> {
    let mut by_font = BTreeMap::<String, Vec<char>>::new();
    for run in runs {
        by_font
            .entry(canonical_pdf_base_font_name(&run.font_name))
            .or_default()
            .extend(
                extracted_text_line_content_key(
                    &run.text,
                    accept_pdfium_bidi_mirroring,
                    accept_pdfium_ordered_text_substitutions,
                )
                .chars(),
            );
    }
    for characters in by_font.values_mut() {
        characters.sort_unstable();
    }
    by_font
}

fn text_edge_tolerance_pt(page_bounds: PdfBounds) -> f32 {
    (page_bounds.width().abs() / RASTER_WIDTH as f32 * TEXT_EDGE_TOLERANCE_RASTER_PIXELS)
        .max(TEXT_EDGE_TOLERANCE_MIN_PT)
}

#[derive(Clone, Copy)]
enum TextLineGeometry {
    Pdfium,
    EmbeddedFont,
}

fn text_line_contracts(
    summary: &PdfSummary,
    geometry: TextLineGeometry,
) -> Result<Vec<Vec<TextLineContract>>> {
    text_line_contracts_for_pages(summary, geometry, |_| true)
}

fn text_line_contracts_for_pages(
    summary: &PdfSummary,
    geometry: TextLineGeometry,
    include_page: impl Fn(usize) -> bool,
) -> Result<Vec<Vec<TextLineContract>>> {
    let mut characters = vec![Vec::<TextCharacterContract>::new(); summary.page_count];
    for character in &summary.text_chars {
        if !include_page(character.page_index)
            || character.text.chars().all(is_extracted_whitespace)
        {
            continue;
        }
        let bounds = match geometry {
            TextLineGeometry::Pdfium => parse_pdf_rect(&character.bounds),
            TextLineGeometry::EmbeddedFont => parse_pdf_rect(
                character
                    .font_metric_bounds
                    .as_deref()
                    .unwrap_or(&character.bounds),
            ),
        }
        .map_err(CalibrationError::PdfiumExtraction)?;
        let origin_x = character.origin_x.parse::<f32>().map_err(|error| {
            CalibrationError::OfficeGolden(format!(
                "invalid extracted text x origin {:?}: {error}",
                character.origin_x
            ))
        })?;
        let origin_y = character.origin_y.parse::<f32>().map_err(|error| {
            CalibrationError::OfficeGolden(format!(
                "invalid extracted text y origin {:?}: {error}",
                character.origin_y
            ))
        })?;
        let angle_degrees = character.angle_degrees.parse::<f32>().map_err(|error| {
            CalibrationError::OfficeGolden(format!(
                "invalid extracted text angle {:?}: {error}",
                character.angle_degrees
            ))
        })?;
        let page = characters.get_mut(character.page_index).ok_or_else(|| {
            CalibrationError::OfficeGolden(format!(
                "text character references missing page {}",
                character.page_index
            ))
        })?;
        let font_name = canonical_pdf_base_font_name(&character.font_name);
        page.push(TextCharacterContract {
            text: legacy_symbol_semantic_text(&character.text, &font_name).into_owned(),
            font_name,
            bounds,
            ink_bounds: parse_pdf_rect(&character.ink_bounds)
                .map_err(CalibrationError::PdfiumExtraction)?,
            origin_x,
            origin_y,
            writing_direction: TextWritingDirection::from_degrees(angle_degrees),
        });
    }

    let mut pages = Vec::with_capacity(characters.len());
    for mut page_characters in characters {
        page_characters.sort_by(|left, right| {
            right
                .origin_y
                .total_cmp(&left.origin_y)
                .then_with(|| left.origin_x.total_cmp(&right.origin_x))
                .then_with(|| {
                    left.writing_direction
                        .angle_degrees
                        .total_cmp(&right.writing_direction.angle_degrees)
                })
        });
        let mut line_characters = Vec::<Vec<TextCharacterContract>>::new();
        for character in page_characters {
            if let Some(line) = line_characters.iter_mut().find(|line| {
                line.first()
                    .is_some_and(|first| text_characters_share_line(first, &character, geometry))
            }) {
                line.push(character);
            } else {
                line_characters.push(vec![character]);
            }
        }
        let mut lines = line_characters
            .into_iter()
            .map(|mut characters| {
                let writing_direction = characters
                    .first()
                    .expect("a spatial text line always contains a character")
                    .writing_direction;
                characters.sort_by(|left, right| {
                    writing_direction
                        .advance_coordinate(left.origin_x, left.origin_y)
                        .total_cmp(
                            &writing_direction.advance_coordinate(right.origin_x, right.origin_y),
                        )
                        .then_with(|| left.origin_x.total_cmp(&right.origin_x))
                        .then_with(|| right.origin_y.total_cmp(&left.origin_y))
                });
                let first = characters
                    .first()
                    .expect("a spatial text line always contains a character");
                let mut line = TextLineContract {
                    text: String::new(),
                    font_runs: Vec::new(),
                    bounds: first.bounds,
                    ink_bounds: first.ink_bounds,
                    origin_x: first.origin_x,
                    origin_y: first.origin_y,
                    writing_direction,
                };
                for character in characters {
                    line.text.push_str(&character.text);
                    if let Some(run) = line
                        .font_runs
                        .last_mut()
                        .filter(|run| run.font_name == character.font_name)
                    {
                        run.text.push_str(&character.text);
                    } else {
                        line.font_runs.push(TextFontRunContract {
                            font_name: character.font_name,
                            text: character.text.clone(),
                        });
                    }
                    line.bounds = union_pdf_bounds(line.bounds, character.bounds);
                    line.ink_bounds = union_pdf_bounds(line.ink_bounds, character.ink_bounds);
                }
                line
            })
            .collect::<Vec<_>>();
        lines.sort_by(|left, right| {
            right
                .origin_y
                .total_cmp(&left.origin_y)
                .then_with(|| left.origin_x.total_cmp(&right.origin_x))
                .then_with(|| {
                    left.writing_direction
                        .angle_degrees
                        .total_cmp(&right.writing_direction.angle_degrees)
                })
        });
        pages.push(lines);
    }
    Ok(pages)
}

fn text_characters_share_line(
    first: &TextCharacterContract,
    character: &TextCharacterContract,
    geometry: TextLineGeometry,
) -> bool {
    if !same_writing_axis(first.writing_direction, character.writing_direction) {
        return false;
    }
    match geometry {
        TextLineGeometry::Pdfium => {
            writing_cross_bounds_overlap(first.writing_direction, first.bounds, character.bounds)
        }
        TextLineGeometry::EmbeddedFont => same_text_line(
            first
                .writing_direction
                .cross_coordinate(first.origin_x, first.origin_y),
            first
                .writing_direction
                .cross_coordinate(character.origin_x, character.origin_y),
        ),
    }
}

fn same_writing_axis(left: TextWritingDirection, right: TextWritingDirection) -> bool {
    // PDFium reports an angle for each character, not source text-object
    // ownership. Angles are serialized to 0.01 degree; compare axes modulo
    // 180 degrees so reverse-direction runs still share a baseline.
    const EXTRACTED_ANGLE_TOLERANCE_DEGREES: f32 = 0.05;
    let delta = (left.angle_degrees - right.angle_degrees)
        .abs()
        .rem_euclid(180.0);
    delta.min(180.0 - delta) <= EXTRACTED_ANGLE_TOLERANCE_DEGREES
}

fn same_text_line(left_cross_origin: f32, right_cross_origin: f32) -> bool {
    // Layout engines such as Parley own line membership explicitly and expose
    // its baseline. A PDF extractor has no equivalent source ownership, so do
    // not infer it from overlapping font extents or relative font size.
    // PDFium origins are recorded at 0.01pt precision; 0.25pt covers numeric
    // extraction noise while keeping independently positioned text separate.
    (left_cross_origin - right_cross_origin).abs() <= 0.25
}

fn writing_cross_bounds_overlap(
    direction: TextWritingDirection,
    left: PdfBounds,
    right: PdfBounds,
) -> bool {
    let (left_start, left_end) = direction.projected_bounds(left, false);
    let (right_start, right_end) = direction.projected_bounds(right, false);
    left_end.min(right_end) > left_start.max(right_start)
}

fn union_pdf_bounds(left: PdfBounds, right: PdfBounds) -> PdfBounds {
    PdfBounds {
        left: left.left.min(right.left),
        bottom: left.bottom.min(right.bottom),
        right: left.right.max(right.right),
        top: left.top.max(right.top),
    }
}

fn normalized_page_text(summary: &PdfSummary) -> Vec<String> {
    let characters = summary
        .text_chars
        .iter()
        .map(|character| {
            let font_name = canonical_pdf_base_font_name(&character.font_name);
            (
                character.page_index,
                legacy_symbol_semantic_text(&character.text, &font_name).into_owned(),
            )
        })
        .collect::<Vec<_>>();
    normalized_page_text_from_parts(
        summary.page_count,
        characters
            .iter()
            .map(|(page_index, text)| (*page_index, text.as_str())),
        summary
            .text_segments
            .iter()
            .map(|segment| (segment.page_index, segment.text.as_str())),
    )
}

fn normalized_page_text_from_parts<'a>(
    page_count: usize,
    characters: impl IntoIterator<Item = (usize, &'a str)>,
    segments: impl IntoIterator<Item = (usize, &'a str)>,
) -> Vec<String> {
    let mut extracted_pages = vec![String::new(); page_count];
    let mut pages_with_characters = vec![false; page_count];
    for (page_index, text) in characters {
        if let Some(page) = extracted_pages.get_mut(page_index) {
            page.push_str(text);
            pages_with_characters[page_index] = true;
        }
    }
    for (page_index, text) in segments {
        if pages_with_characters.get(page_index).copied() == Some(false)
            && let Some(page) = extracted_pages.get_mut(page_index)
        {
            if !page.is_empty() {
                page.push(' ');
            }
            page.push_str(text);
        }
    }
    extracted_pages
        .into_iter()
        .map(|text| normalize_extracted_text(&text))
        .collect()
}

fn normalize_extracted_text(text: &str) -> String {
    let mut normalized = String::with_capacity(text.len());
    let mut pending_space = false;
    for character in text.chars() {
        if is_extracted_whitespace(character) {
            pending_space = true;
            continue;
        }
        let previous_is_opening = normalized
            .chars()
            .next_back()
            .is_some_and(|previous| matches!(previous, '(' | '[' | '{'));
        let is_closing = matches!(
            character,
            '.' | ',' | ';' | ':' | '!' | '?' | '%' | ')' | ']' | '}'
        );
        if pending_space && !normalized.is_empty() && !previous_is_opening && !is_closing {
            normalized.push(' ');
        }
        normalized.push(character);
        pending_space = false;
    }
    normalized
}

fn unordered_extracted_text_content(text: &str) -> String {
    let mut characters = extracted_text_content_key(&normalize_extracted_text(text))
        .chars()
        .collect::<Vec<_>>();
    characters.sort_unstable();
    characters.into_iter().collect()
}

fn page_text_content_bags(pages: &[String]) -> Vec<String> {
    pages
        .iter()
        .map(|page| unordered_extracted_text_content(page))
        .collect()
}

fn describe_text_mismatch(
    candidate: &str,
    golden: &str,
    candidate_bag: &str,
    golden_bag: &str,
) -> String {
    let candidate_chars = candidate.chars().collect::<Vec<_>>();
    let golden_chars = golden.chars().collect::<Vec<_>>();
    let first_difference = candidate_chars
        .iter()
        .zip(&golden_chars)
        .position(|(candidate, golden)| candidate != golden)
        .unwrap_or(candidate_chars.len().min(golden_chars.len()));
    let start = first_difference.saturating_sub(24);
    let candidate_end = (first_difference + 25).min(candidate_chars.len());
    let golden_end = (first_difference + 25).min(golden_chars.len());
    let candidate_excerpt = candidate_chars[start.min(candidate_end)..candidate_end]
        .iter()
        .collect::<String>();
    let golden_excerpt = golden_chars[start.min(golden_end)..golden_end]
        .iter()
        .collect::<String>();
    format!(
        "candidate_chars={}, golden_chars={}, first_ordered_difference_at={}, candidate_excerpt={candidate_excerpt:?}, golden_excerpt={golden_excerpt:?}; {}",
        candidate_chars.len(),
        golden_chars.len(),
        first_difference,
        describe_text_content_bag_difference(candidate_bag, golden_bag)
    )
}

fn describe_text_content_bag_difference(candidate: &str, golden: &str) -> String {
    let mut deltas = BTreeMap::<char, i64>::new();
    for character in candidate.chars() {
        *deltas.entry(character).or_default() += 1;
    }
    for character in golden.chars() {
        *deltas.entry(character).or_default() -= 1;
    }
    let candidate_only = deltas
        .iter()
        .filter(|(_, count)| **count > 0)
        .take(8)
        .map(|(character, count)| format!("U+{:04X} {character:?} x{count}", *character as u32))
        .collect::<Vec<_>>();
    let golden_only = deltas
        .iter()
        .filter(|(_, count)| **count < 0)
        .take(8)
        .map(|(character, count)| format!("U+{:04X} {character:?} x{}", *character as u32, -*count))
        .collect::<Vec<_>>();
    format!("candidate_only={candidate_only:?}, golden_only={golden_only:?}")
}

fn extracted_text_content_key(text: &str) -> String {
    text.chars()
        .filter(|character| !is_extracted_whitespace(*character))
        .collect()
}

fn legacy_symbol_semantic_text<'a>(text: &'a str, canonical_font_name: &str) -> Cow<'a, str> {
    let symbol = canonical_font_name == "symbol";
    let wingdings = canonical_font_name == "wingdings";
    let wingdings_2 = canonical_font_name == "wingdings2";
    let mt_extra = canonical_font_name == "mtextra";
    if !(symbol || wingdings || wingdings_2 || mt_extra) {
        return Cow::Borrowed(text);
    }

    let mut changed = false;
    let mapped = text
        .chars()
        .map(|character| {
            let mapped = match character {
                '\u{f020}' if symbol => '\u{0020}',
                '\u{f02a}' if symbol => '\u{2217}',
                '\u{f02d}' if symbol => '\u{2212}',
                '\u{f031}' if symbol => '\u{0031}',
                '\u{f05e}' if symbol => '\u{22a5}',
                '\u{f061}' if symbol => '\u{03b1}',
                '\u{f062}' if symbol => '\u{03b2}',
                '\u{f0a2}' if symbol => '\u{2032}',
                '\u{f0a3}' if symbol => '\u{2264}',
                '\u{f0b3}' if symbol => '\u{2265}',
                '\u{f0b4}' if symbol => '\u{00d7}',
                '\u{f0b7}' if symbol => '\u{2022}',
                '\u{f0b9}' if symbol => '\u{2260}',
                '\u{f0c9}' if symbol => '\u{2283}',
                '\u{f0ca}' if symbol => '\u{2287}',
                '\u{f0cb}' if symbol => '\u{2284}',
                '\u{f0cc}' if symbol => '\u{2282}',
                '\u{f0cd}' if symbol => '\u{2286}',
                '\u{f0ce}' if symbol => '\u{2208}',
                '\u{f0cf}' if symbol => '\u{2209}',
                '\u{f0d5}' if symbol => '\u{220f}',
                '\u{f0d6}' if symbol => '\u{221a}',
                '\u{f0d7}' if symbol => '\u{22c5}',
                '\u{f0e5}' if symbol => '\u{2211}',
                '\u{f0e6}' if symbol => '\u{239b}',
                '\u{f0e7}' if symbol => '\u{239c}',
                '\u{f0e8}' if symbol => '\u{239d}',
                '\u{f0f6}' if symbol => '\u{239e}',
                '\u{f0f7}' if symbol => '\u{239f}',
                '\u{f0f8}' if symbol => '\u{23a0}',
                '\u{f07f}' if symbol => '\u{25a1}',
                '\u{f081}' if symbol => '\u{25a1}',
                '\u{f04a}' if wingdings => '\u{263a}',
                '\u{f04c}' if wingdings => '\u{2639}',
                '\u{f04d}' if wingdings => '\u{1f4a3}',
                '\u{f04f}' if wingdings => '\u{1f3f3}',
                '\u{f06c}' if wingdings => '\u{26ab}',
                '\u{f06e}' if wingdings => '\u{25fc}',
                '\u{f06f}' if wingdings => '\u{1f78f}',
                '\u{f071}' if wingdings => '\u{2751}',
                '\u{f075}' if wingdings => '\u{25c6}',
                '\u{f076}' if wingdings => '\u{2756}',
                '\u{f097}' if wingdings => '\u{1f660}',
                '\u{f0a3}' if wingdings => '\u{1f788}',
                '\u{f0a7}' if wingdings => '\u{25aa}',
                '\u{f0c9}' if wingdings => '\u{2bb6}',
                '\u{f0ca}' if wingdings => '\u{2bb7}',
                '\u{f0cb}' if wingdings => '\u{1f66a}',
                '\u{f0cc}' if wingdings => '\u{1f66b}',
                '\u{f0cd}' if wingdings => '\u{1f655}',
                '\u{f0ce}' if wingdings => '\u{1f654}',
                '\u{f0cf}' if wingdings => '\u{1f657}',
                '\u{f0d5}' if wingdings => '\u{232b}',
                '\u{f0d8}' if wingdings => '\u{27a2}',
                '\u{f0e0}' if wingdings => '\u{2192}',
                '\u{f0e7}' if wingdings => '\u{1f878}',
                '\u{f0fb}' if wingdings => '\u{1f5f6}',
                '\u{f0fc}' if wingdings => '\u{2713}',
                '\u{f0fd}' if wingdings => '\u{1f5f7}',
                '\u{f0fe}' if wingdings => '\u{1f5f9}',
                '\u{f020}' if wingdings => '\u{2002}',
                '\u{f097}' if wingdings_2 => '\u{2981}',
                '\u{f0a3}' if wingdings_2 => '\u{25a1}',
                '\u{f04c}' if mt_extra => '\u{22ef}',
                '\u{f04d}' if mt_extra => '\u{22ee}',
                '\u{f04f}' if mt_extra => '\u{22f1}',
                _ => character,
            };
            changed |= mapped != character;
            mapped
        })
        .collect();
    if changed {
        Cow::Owned(mapped)
    } else {
        Cow::Borrowed(text)
    }
}

fn contains_legacy_symbol_transport(text: &str) -> bool {
    text.chars()
        .any(|character| !legacy_symbol_standard_equivalents(character).is_empty())
}

fn legacy_symbol_standard_equivalents(character: char) -> &'static [char] {
    match character {
        '\u{f020}' => &['\u{0020}', '\u{2002}'],
        '\u{f02a}' => &['\u{2217}'],
        '\u{f02d}' => &['\u{2212}'],
        '\u{f031}' => &['\u{0031}'],
        '\u{f05e}' => &['\u{22a5}'],
        '\u{f061}' => &['\u{03b1}'],
        '\u{f062}' => &['\u{03b2}'],
        '\u{f04a}' => &['\u{263a}'],
        '\u{f04c}' => &['\u{2639}', '\u{22ef}'],
        '\u{f04d}' => &['\u{1f4a3}', '\u{22ee}'],
        '\u{f04f}' => &['\u{1f3f3}', '\u{22f1}'],
        '\u{f06c}' => &['\u{26ab}'],
        '\u{f06e}' => &['\u{25fc}'],
        '\u{f06f}' => &['\u{1f78f}'],
        '\u{f071}' => &['\u{2751}'],
        '\u{f075}' => &['\u{25c6}'],
        '\u{f076}' => &['\u{2756}'],
        '\u{f097}' => &['\u{1f660}', '\u{2981}'],
        '\u{f0a2}' => &['\u{2032}'],
        '\u{f0a3}' => &['\u{2264}', '\u{1f788}', '\u{25a1}'],
        '\u{f0a7}' => &['\u{25aa}'],
        '\u{f0b3}' => &['\u{2265}'],
        '\u{f0b4}' => &['\u{00d7}'],
        '\u{f0b7}' => &['\u{2022}'],
        '\u{f0b9}' => &['\u{2260}'],
        '\u{f0c9}' => &['\u{2283}', '\u{2bb6}'],
        '\u{f0ca}' => &['\u{2287}', '\u{2bb7}'],
        '\u{f0cb}' => &['\u{2284}', '\u{1f66a}'],
        '\u{f0cc}' => &['\u{2282}', '\u{1f66b}'],
        '\u{f0cd}' => &['\u{2286}', '\u{1f655}'],
        '\u{f0ce}' => &['\u{2208}', '\u{1f654}'],
        '\u{f0cf}' => &['\u{2209}', '\u{1f657}'],
        '\u{f0d5}' => &['\u{220f}', '\u{232b}'],
        '\u{f0d6}' => &['\u{221a}', '\u{2326}'],
        '\u{f0d7}' => &['\u{22c5}'],
        '\u{f0d8}' => &['\u{27a2}'],
        '\u{f0e0}' => &['\u{2192}'],
        '\u{f0e5}' => &['\u{2211}'],
        '\u{f0e6}' => &['\u{239b}'],
        '\u{f0e7}' => &['\u{1f878}', '\u{239c}'],
        '\u{f0e8}' => &['\u{239d}'],
        '\u{f0f6}' => &['\u{239e}'],
        '\u{f0f7}' => &['\u{239f}'],
        '\u{f0f8}' => &['\u{23a0}'],
        '\u{f07f}' | '\u{f081}' => &['\u{25a1}'],
        '\u{f0fb}' => &['\u{1f5f6}'],
        '\u{f0fc}' => &['\u{2713}'],
        '\u{f0fd}' => &['\u{1f5f7}'],
        '\u{f0fe}' => &['\u{1f5f9}'],
        _ => &[],
    }
}

fn legacy_symbol_characters_equivalent(candidate: char, golden: char) -> bool {
    candidate == golden
        || legacy_symbol_standard_equivalents(candidate).contains(&golden)
        || legacy_symbol_standard_equivalents(golden).contains(&candidate)
}

fn legacy_symbol_ordered_text_equivalent(candidate: &str, golden: &str) -> bool {
    let candidate = extracted_text_content_key(&normalize_extracted_text(candidate))
        .chars()
        .collect::<Vec<_>>();
    let golden = extracted_text_content_key(&normalize_extracted_text(golden))
        .chars()
        .collect::<Vec<_>>();
    candidate.len() == golden.len()
        && candidate
            .into_iter()
            .zip(golden)
            .all(|(candidate, golden)| legacy_symbol_characters_equivalent(candidate, golden))
}

fn legacy_symbol_unordered_text_equivalent(candidate: &str, golden: &str) -> bool {
    let mut candidate = extracted_text_content_key(&normalize_extracted_text(candidate))
        .chars()
        .collect::<Vec<_>>();
    let mut golden = extracted_text_content_key(&normalize_extracted_text(golden))
        .chars()
        .collect::<Vec<_>>();
    if candidate.len() != golden.len() {
        return false;
    }

    // Cancel exact characters first so an ambiguous transport code cannot
    // consume a standard character that has an exact counterpart.
    let mut unmatched_candidate = Vec::new();
    for character in candidate.drain(..) {
        if let Some(index) = golden.iter().position(|other| *other == character) {
            golden.swap_remove(index);
        } else {
            unmatched_candidate.push(character);
        }
    }
    unmatched_candidate.into_iter().all(|character| {
        golden
            .iter()
            .position(|other| legacy_symbol_characters_equivalent(character, *other))
            .is_some_and(|index| {
                golden.swap_remove(index);
                true
            })
    }) && golden.is_empty()
}

fn pdftotext_ordered_text_matches(
    candidate_pdf: &[u8],
    golden_pdf: &[u8],
    page_count: usize,
) -> DetailedResult<bool> {
    pdftotext_ordered_text_matches_with(
        candidate_pdf,
        golden_pdf,
        page_count,
        legacy_symbol_ordered_text_equivalent,
    )
}

fn reference_join_padding_equivalent(candidate: &str, golden: &str) -> bool {
    let mut candidate = candidate
        .chars()
        .filter(|character| !is_extracted_whitespace(*character))
        .peekable();
    for character in golden
        .chars()
        .filter(|character| !is_extracted_whitespace(*character))
    {
        if character == '\u{200c}' && candidate.peek() != Some(&character) {
            continue;
        }
        if candidate.next() != Some(character) {
            return false;
        }
    }
    candidate.next().is_none()
}

fn pdftotext_ordered_text_matches_with(
    candidate_pdf: &[u8],
    golden_pdf: &[u8],
    page_count: usize,
    equivalent: impl Fn(&str, &str) -> bool,
) -> DetailedResult<bool> {
    let mut candidate_pages = PopplerLayoutPages::new(candidate_pdf, page_count);
    let mut golden_pages = PopplerLayoutPages::new(golden_pdf, page_count);
    for page_index in 0..page_count {
        let candidate = candidate_pages.page(page_index).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                .at(page_index, None)
        })?;
        let golden = golden_pages.page(page_index).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                .at(page_index, None)
        })?;
        if equivalent(&candidate, &golden) {
            continue;
        }
        let candidate_raw = pdftotext_page_raw(candidate_pdf, page_index).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                .at(page_index, None)
        })?;
        let golden_raw = pdftotext_page_raw(golden_pdf, page_index).map_err(|error| {
            OfficeGoldenFailure::new(OfficeGoldenComparisonLayer::PdfExtraction, error)
                .at(page_index, None)
        })?;
        if !equivalent(&candidate_raw, &golden_raw) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn extracted_text_line_content_key(
    text: &str,
    accept_pdfium_bidi_mirroring: bool,
    accept_pdfium_ordered_text_substitutions: bool,
) -> String {
    let key = extracted_text_content_key_with_bidi_mirroring(
        text,
        accept_pdfium_bidi_mirroring
            && (accept_pdfium_ordered_text_substitutions || contains_strong_rtl_character(text)),
    );
    if accept_pdfium_ordered_text_substitutions {
        // PDFium expands an embedded-font U+2026 glyph into three U+002E
        // characters for some candidate PDFs even though their ToUnicode CMap
        // and Poppler extraction retain U+2026. It can likewise report one
        // SimSun U+FF1D glyph as U+003D, or a Times New Roman U+201D glyph as
        // U+201C, while the CMap and Poppler retain the source character. Only
        // canonicalize these known cases after Poppler has independently
        // confirmed every ordered non-empty line in both PDFs. Real source
        // differences cannot enable this gate.
        key.replace("...", "\u{2026}")
            .replace('\u{ff1d}', "=")
            .replace('\u{201c}', "\u{201d}")
    } else {
        key
    }
}

fn extracted_text_line_content_equivalent(
    candidate: &str,
    golden: &str,
    accept_pdfium_bidi_mirroring: bool,
    pdftotext_confirmed_ordered_text: bool,
) -> bool {
    let candidate = extracted_text_line_content_key(
        candidate,
        accept_pdfium_bidi_mirroring,
        pdftotext_confirmed_ordered_text,
    );
    let golden = extracted_text_line_content_key(
        golden,
        accept_pdfium_bidi_mirroring,
        pdftotext_confirmed_ordered_text,
    );
    // Independent Poppler extraction has already proved the complete ordered
    // document text. PDFium can still interleave characters differently when
    // separate text objects overlap on one baseline: their nearly equal glyph
    // origins do not define a stable semantic order. Keep line membership and
    // multiplicity exact while geometry and raster checks remain unchanged.
    candidate == golden
        || (pdftotext_confirmed_ordered_text
            && legacy_symbol_unordered_text_equivalent(&candidate, &golden))
}

fn contains_strong_rtl_character(text: &str) -> bool {
    text.chars()
        .any(|character| matches!(bidi_class(character), BidiClass::R | BidiClass::AL))
}

fn extracted_text_content_key_with_bidi_mirroring(
    text: &str,
    canonicalize_mirrors: bool,
) -> String {
    text.chars()
        .filter(|character| !is_extracted_whitespace(*character))
        .map(|character| {
            if canonicalize_mirrors {
                get_mirrored(character)
                    .map(|mirrored| character.min(mirrored))
                    .unwrap_or(character)
            } else {
                character
            }
        })
        .collect()
}

fn is_extracted_whitespace(character: char) -> bool {
    character.is_whitespace() || character == '\u{f020}'
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LocalizedGraphicsComparison {
    Pixels,
    SoftMaskStencil { solid_rgb: [u8; 3] },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct LocalizedGraphicRegion {
    bounds: PdfBounds,
    comparison: LocalizedGraphicsComparison,
}

fn localized_graphics_bounds(
    candidate: &PdfSummary,
    golden: &PdfSummary,
    page_index: usize,
    page_bounds: PdfBounds,
    raster_width_px: u32,
    raster_height_px: u32,
) -> Result<Vec<LocalizedGraphicRegion>> {
    let mut bounds = Vec::new();
    let mut matched_candidate_images = vec![false; candidate.images.len()];
    for image in golden
        .images
        .iter()
        .filter(|image| image.page_index == page_index)
    {
        // A decoded, all-zero soft mask makes this image invisible. Word can
        // leave such images beside its visible WordArt shadings; their bounds
        // must not impose an unrelated localized raster check on the shading.
        // Unknown or partially transparent masks still take the usual path.
        if fully_transparent_soft_mask_image(golden, image) {
            continue;
        }
        // A decoded-pixel, native-dimension, and placement match is stronger
        // evidence than comparing the same tiny image after two PDF producers
        // independently quantize it onto a three-pixel raster. Consume the
        // candidate objects as a multiset so one occurrence cannot stand in
        // for two. The page-wide raster contract remains active for adjacent
        // content, and every non-identical or vectorized image still takes the
        // localized visible-output path below.
        if let Some((candidate_index, _)) =
            candidate
                .images
                .iter()
                .enumerate()
                .find(|(candidate_index, candidate_image)| {
                    !matched_candidate_images[*candidate_index]
                        && exact_decoded_image_match(
                            candidate,
                            golden,
                            candidate_image,
                            image,
                            page_bounds,
                            raster_width_px,
                            raster_height_px,
                        )
                })
        {
            matched_candidate_images[candidate_index] = true;
            continue;
        }
        if std::env::var("OOXMLSDK_GOLDEN_TRACE_STAGES").is_ok_and(|value| value == "1") {
            let candidates = candidate
                .images
                .iter()
                .enumerate()
                .filter(|(_, candidate_image)| {
                    candidate_image.page_index == page_index
                        && candidate_image.width == image.width
                        && candidate_image.height == image.height
                        && image_placement_matches_at_comparison_grid(
                            candidate_image.bounds.as_deref(),
                            image.bounds.as_deref(),
                            page_bounds,
                            raster_width_px,
                            raster_height_px,
                        )
                })
                .map(|(candidate_index, candidate_image)| {
                    format!(
                        "#{candidate_index}:bounds={} samples={} orientation={:?}",
                        candidate_image.bounds.as_deref().unwrap_or("none"),
                        decoded_image_samples_match(candidate_image, image),
                        candidate_image.axis_aligned_orientation,
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            eprintln!(
                "office-golden unmatched-image page={page_index} golden-bounds={} orientation={:?} candidates=[{candidates}]",
                image.bounds.as_deref().unwrap_or("none"),
                image.axis_aligned_orientation,
            );
        }
        if let Some(rect) = image.bounds.as_deref() {
            let rect = parse_pdf_rect(rect).map_err(CalibrationError::OfficeGolden)?;
            // The page-wide contract catches a complete omission of a large
            // image, but it can dilute a narrow lighting or edge error inside
            // that image below both global thresholds. Every unmatched Office
            // image therefore gets the same localized raster comparison,
            // regardless of its fraction of the page. The candidate may still
            // preserve the content as vectors or a form instead of mirroring
            // Office's PDF object decomposition.
            if unmatched_image_requires_localized_comparison(page_bounds, rect) {
                let comparison = soft_mask_stencil_color(golden, image)
                    .map_or(LocalizedGraphicsComparison::Pixels, |solid_rgb| {
                        LocalizedGraphicsComparison::SoftMaskStencil { solid_rgb }
                    });
                bounds.push(LocalizedGraphicRegion {
                    bounds: rect,
                    comparison,
                });
            }
        }
    }
    Ok(bounds)
}

fn fully_transparent_soft_mask_image(summary: &PdfSummary, image: &ImageSummary) -> bool {
    page_object_semantic_soft_mask_image(summary, image).is_some_and(|soft_mask| {
        !soft_mask.alpha.is_empty() && soft_mask.alpha.iter().all(|&alpha| alpha == 0)
    })
}

fn soft_mask_stencil_color(summary: &PdfSummary, image: &ImageSummary) -> Option<[u8; 3]> {
    let width = image.width.as_deref()?.parse::<u32>().ok()?;
    let height = image.height.as_deref()?.parse::<u32>().ok()?;
    let resource_name = page_object_image_resource_name(summary, image)?;
    let raw_page = summary
        .raw_pages
        .iter()
        .find(|page| page.page_index == image.page_index)?;
    let xobject = raw_page.xobjects.iter().find(|xobject| {
        xobject.name == resource_name
            && xobject.subtype_name.as_deref() == Some("Image")
            && xobject.width_px == Some(width)
            && xobject.height_px == Some(height)
    })?;
    if !xobject.has_soft_mask || xobject.soft_mask_has_opaque_core != Some(true) {
        return None;
    }
    xobject
        .semantic_soft_mask_image
        .as_ref()
        .and_then(crate::pdf_extract::semantic_soft_mask_opaque_core_color)
        .or(xobject.solid_rgb)
}

fn page_object_image_resource_name<'a>(
    summary: &'a PdfSummary,
    image: &ImageSummary,
) -> Option<&'a str> {
    let raw_page = summary
        .raw_pages
        .iter()
        .find(|page| page.page_index == image.page_index)?;
    let page_image_count = summary
        .images
        .iter()
        .filter(|candidate| candidate.page_index == image.page_index)
        .count();
    if raw_page.image_draw_names.len() != page_image_count {
        return None;
    }
    raw_page
        .image_draw_names
        .get(image.page_image_index)
        .map(String::as_str)
}

fn unmatched_image_requires_localized_comparison(
    page_bounds: PdfBounds,
    image_bounds: PdfBounds,
) -> bool {
    page_bounds.width() > 0.0
        && page_bounds.height() > 0.0
        && image_bounds.width() > 0.0
        && image_bounds.height() > 0.0
}

fn exact_decoded_image_match(
    candidate_summary: &PdfSummary,
    golden_summary: &PdfSummary,
    candidate: &ImageSummary,
    golden: &ImageSummary,
    page_bounds: PdfBounds,
    raster_width_px: u32,
    raster_height_px: u32,
) -> bool {
    let same_identity = candidate.page_index == golden.page_index
        && candidate.width == golden.width
        && candidate.height == golden.height
        && image_placement_matches_at_comparison_grid(
            candidate.bounds.as_deref(),
            golden.bounds.as_deref(),
            page_bounds,
            raster_width_px,
            raster_height_px,
        );
    if !same_identity {
        return false;
    }
    // The cheap PDFium bitmap hash omits /SMask. Equal RGB samples cannot
    // establish visible identity for two differently shaped black shadows.
    // An unavailable/budget-limited mask must take the pixel comparison, not
    // silently fall back to the color-only identity.
    let identity_alpha = |image: &crate::pdf_extract::RawXObjectSummary| {
        !image.has_soft_mask
            || image
                .semantic_soft_mask_image
                .as_ref()
                .is_some_and(|image| {
                    !image.alpha.is_empty() && image.alpha.iter().all(|&alpha| alpha == u16::MAX)
                })
    };
    let both_opaque = page_object_raw_image(candidate_summary, candidate)
        .is_some_and(identity_alpha)
        && page_object_raw_image(golden_summary, golden).is_some_and(identity_alpha);
    (both_opaque && decoded_image_samples_match(candidate, golden))
        || semantic_soft_mask_images_match(candidate_summary, golden_summary, candidate, golden)
        || affine_decoded_image_match(
            candidate_summary,
            golden_summary,
            candidate,
            golden,
            [
                f64::from(raster_width_px) / f64::from(page_bounds.width()),
                f64::from(raster_height_px) / f64::from(page_bounds.height()),
            ],
            both_opaque,
        )
}

fn affine_decoded_image_match(
    candidate_summary: &PdfSummary,
    golden_summary: &PdfSummary,
    candidate: &ImageSummary,
    golden: &ImageSummary,
    scale: [f64; 2],
    both_opaque: bool,
) -> bool {
    let (Some(candidate_geometry), Some(golden_geometry)) =
        (&candidate.affine_geometry, &golden.affine_geometry)
    else {
        return false;
    };
    if !scale.iter().all(|v| v.is_finite() && *v > 0.0) {
        return false;
    }
    let candidate_semantic = page_object_semantic_soft_mask_image(candidate_summary, candidate);
    let golden_semantic = page_object_semantic_soft_mask_image(golden_summary, golden);
    let Some(width) = candidate
        .width
        .as_deref()
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return false;
    };
    let Some(height) = candidate
        .height
        .as_deref()
        .and_then(|v| v.parse::<usize>().ok())
    else {
        return false;
    };
    let native_match = |flipped| {
        let raw_match = both_opaque
            && golden.decoded_pixel_sha256.is_some()
            && if flipped {
                candidate.decoded_vertical_flip_sha256 == golden.decoded_pixel_sha256
            } else {
                candidate.decoded_pixel_sha256 == golden.decoded_pixel_sha256
            };
        raw_match
            || match (candidate_semantic, golden_semantic) {
                (Some(c), Some(g)) if flipped => {
                    vertically_flipped_semantic_soft_mask_samples_match(c, g, width)
                }
                (Some(c), Some(g)) => semantic_soft_mask_samples_match(c, g),
                _ => false,
            }
    };
    [false, true].into_iter().any(|flipped| {
        native_match(flipped)
            && affine_image_corners_match(candidate_geometry, golden_geometry, scale, flipped)
            && affine_image_clip_preserves_samples(
                candidate_geometry,
                candidate_semantic,
                width,
                height,
                scale,
            )
            && affine_image_clip_preserves_samples(
                golden_geometry,
                golden_semantic,
                width,
                height,
                scale,
            )
    })
}

fn affine_image_point(
    geometry: &crate::pdf_extract::AffineImageGeometry,
    x: f64,
    y: f64,
) -> [f64; 2] {
    let [a, b, c, d, e, f] = geometry.matrix_bits.map(|v| f64::from(f32::from_bits(v)));
    [a * x + c * y + e, b * x + d * y + f]
}

fn affine_image_corners_match(
    candidate: &crate::pdf_extract::AffineImageGeometry,
    golden: &crate::pdf_extract::AffineImageGeometry,
    scale: [f64; 2],
    flipped: bool,
) -> bool {
    let c = candidate.matrix_bits.map(|v| f64::from(f32::from_bits(v)));
    let g = golden.matrix_bits.map(|v| f64::from(f32::from_bits(v)));
    let sign = if flipped { -1.0 } else { 1.0 };
    // Positive corresponding axes and matching handedness prevent a tiny
    // mirrored/quarter-turned image from exploiting the placement allowance.
    if c[0] * g[0] + c[1] * g[1] <= 0.0
        || sign * (c[2] * g[2] + c[3] * g[3]) <= 0.0
        || sign * (c[0] * c[3] - c[1] * c[2]) * (g[0] * g[3] - g[1] * g[2]) <= 0.0
    {
        return false;
    }
    [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
        .into_iter()
        .all(|[x, y]| {
            let cp = affine_image_point(candidate, x, if flipped { 1.0 - y } else { y });
            let gp = affine_image_point(golden, x, y);
            (0..2).all(|axis| {
                (cp[axis] - gp[axis]).abs() * scale[axis]
                    <= f64::from(EXACT_IMAGE_PLACEMENT_RASTER_PIXELS)
            })
        })
}

fn affine_image_clip_preserves_samples(
    geometry: &crate::pdf_extract::AffineImageGeometry,
    semantic: Option<&crate::pdf_extract::SemanticSoftMaskImage>,
    width: usize,
    height: usize,
    scale: [f64; 2],
) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    for polygon in &geometry.clip_polygons {
        let points: Vec<_> = polygon
            .iter()
            .map(|p| {
                [
                    f64::from(f32::from_bits(p[0])) * scale[0],
                    f64::from(f32::from_bits(p[1])) * scale[1],
                ]
            })
            .collect();
        let cross = |a: [f64; 2], b: [f64; 2], p: [f64; 2]| {
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
        };
        let area: f64 = (0..points.len())
            .map(|i| cross([0.0, 0.0], points[i], points[(i + 1) % points.len()]))
            .sum();
        if area == 0.0 {
            return false;
        }
        let sign = area.signum();
        for i in 0..points.len() {
            let a = points[i];
            let b = points[(i + 1) % points.len()];
            // Only convex, single-subpath clips have a half-plane proof.
            if points.iter().any(|p| sign * cross(a, b, *p) < -1e-9) {
                return false;
            }
            let length = (b[0] - a[0]).hypot(b[1] - a[1]);
            if length == 0.0 {
                continue;
            }
            let inside = |x, y| {
                let p = affine_image_point(geometry, x, y);
                sign * cross(a, b, [p[0] * scale[0], p[1] * scale[1]])
                    >= -f64::from(EXACT_IMAGE_PLACEMENT_RASTER_PIXELS) * length
            };
            if [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]
                .into_iter()
                .all(|[x, y]| inside(x, y))
            {
                continue;
            }
            let Some(semantic) = semantic else {
                return false;
            };
            if width.checked_mul(height) != Some(semantic.alpha.len()) {
                return false;
            }
            for (index, _) in semantic.alpha.iter().enumerate().filter(|(_, a)| **a != 0) {
                let x = (index % width) as f64 / width as f64;
                let y = 1.0 - (index / width) as f64 / height as f64;
                if ![
                    [x, y],
                    [x + 1.0 / width as f64, y],
                    [x, y - 1.0 / height as f64],
                    [x + 1.0 / width as f64, y - 1.0 / height as f64],
                ]
                .into_iter()
                .all(|[x, y]| inside(x, y))
                {
                    return false;
                }
            }
        }
    }
    true
}

fn semantic_soft_mask_images_match(
    candidate_summary: &PdfSummary,
    golden_summary: &PdfSummary,
    candidate: &ImageSummary,
    golden: &ImageSummary,
) -> bool {
    if candidate.axis_aligned_orientation.is_none() || golden.axis_aligned_orientation.is_none() {
        return false;
    }
    let Some(candidate_image) = page_object_semantic_soft_mask_image(candidate_summary, candidate)
    else {
        return false;
    };
    let Some(golden_image) = page_object_semantic_soft_mask_image(golden_summary, golden) else {
        return false;
    };
    if candidate.axis_aligned_orientation == golden.axis_aligned_orientation {
        return semantic_soft_mask_samples_match(candidate_image, golden_image);
    }
    let Some((candidate_x, candidate_y)) = candidate.axis_aligned_orientation else {
        return false;
    };
    let Some((golden_x, golden_y)) = golden.axis_aligned_orientation else {
        return false;
    };
    let Some(width) = candidate
        .width
        .as_deref()
        .and_then(|value| value.parse::<usize>().ok())
    else {
        return false;
    };
    candidate_x == golden_x
        && candidate_y == -golden_y
        && vertically_flipped_semantic_soft_mask_samples_match(candidate_image, golden_image, width)
}

fn page_object_semantic_soft_mask_image<'a>(
    summary: &'a PdfSummary,
    image: &ImageSummary,
) -> Option<&'a crate::pdf_extract::SemanticSoftMaskImage> {
    page_object_raw_image(summary, image)?
        .semantic_soft_mask_image
        .as_ref()
}

fn page_object_raw_image<'a>(
    summary: &'a PdfSummary,
    image: &ImageSummary,
) -> Option<&'a crate::pdf_extract::RawXObjectSummary> {
    let width = image.width.as_deref()?.parse::<u32>().ok()?;
    let height = image.height.as_deref()?.parse::<u32>().ok()?;
    let resource_name = page_object_image_resource_name(summary, image)?;
    summary
        .raw_pages
        .iter()
        .find(|page| page.page_index == image.page_index)?
        .xobjects
        .iter()
        .find(|xobject| {
            xobject.name == resource_name
                && xobject.subtype_name.as_deref() == Some("Image")
                && xobject.width_px == Some(width)
                && xobject.height_px == Some(height)
        })
}

fn semantic_soft_mask_samples_match(
    candidate: &crate::pdf_extract::SemanticSoftMaskImage,
    golden: &crate::pdf_extract::SemanticSoftMaskImage,
) -> bool {
    candidate.alpha == golden.alpha
        && candidate.black_matte_rgb.len() == golden.black_matte_rgb.len()
        && candidate
            .black_matte_rgb
            .iter()
            .zip(&golden.black_matte_rgb)
            .all(|(candidate, golden)| candidate.abs_diff(*golden) <= 1)
}

fn vertically_flipped_semantic_soft_mask_samples_match(
    candidate: &crate::pdf_extract::SemanticSoftMaskImage,
    golden: &crate::pdf_extract::SemanticSoftMaskImage,
    width: usize,
) -> bool {
    if width == 0
        || candidate.alpha.len() != golden.alpha.len()
        || !candidate.alpha.len().is_multiple_of(width)
        || candidate.black_matte_rgb.len() != golden.black_matte_rgb.len()
        || candidate.black_matte_rgb.len() != candidate.alpha.len() * 3
    {
        return false;
    }
    candidate
        .alpha
        .chunks_exact(width)
        .rev()
        .flatten()
        .eq(golden.alpha.iter())
        && candidate
            .black_matte_rgb
            .chunks_exact(width * 3)
            .rev()
            .flatten()
            .zip(&golden.black_matte_rgb)
            .all(|(candidate, golden)| candidate.abs_diff(*golden) <= 1)
}

fn decoded_image_samples_match(candidate: &ImageSummary, golden: &ImageSummary) -> bool {
    let Some((candidate_x, candidate_y)) = candidate.axis_aligned_orientation else {
        return false;
    };
    let Some((golden_x, golden_y)) = golden.axis_aligned_orientation else {
        return false;
    };
    if candidate_x == golden_x
        && candidate_y == golden_y
        && golden.decoded_pixel_sha256.is_some()
        && candidate.decoded_pixel_sha256 == golden.decoded_pixel_sha256
    {
        return true;
    }
    candidate_x == golden_x
        && candidate_y == -golden_y
        && ((candidate.decoded_pixel_sha256.is_some()
            && candidate.decoded_pixel_sha256 == golden.decoded_vertical_flip_sha256)
            || (candidate.decoded_vertical_flip_sha256.is_some()
                && candidate.decoded_vertical_flip_sha256 == golden.decoded_pixel_sha256))
}

fn image_placement_matches_at_comparison_grid(
    candidate: Option<&str>,
    golden: Option<&str>,
    page_bounds: PdfBounds,
    raster_width_px: u32,
    raster_height_px: u32,
) -> bool {
    let Some(candidate_bounds) = candidate.and_then(|bounds| parse_pdf_rect(bounds).ok()) else {
        return false;
    };
    let Some(golden_bounds) = golden.and_then(|bounds| parse_pdf_rect(bounds).ok()) else {
        return false;
    };
    let candidate_pixels = pdf_bounds_to_pixel_rect(
        candidate_bounds,
        page_bounds,
        raster_width_px,
        raster_height_px,
    );
    let golden_pixels = pdf_bounds_to_pixel_rect(
        golden_bounds,
        page_bounds,
        raster_width_px,
        raster_height_px,
    );
    if candidate_pixels.is_some() && candidate_pixels == golden_pixels {
        return true;
    }
    if page_bounds.width() <= 0.0 || page_bounds.height() <= 0.0 {
        return false;
    }
    let x_scale = raster_width_px as f32 / page_bounds.width();
    let y_scale = raster_height_px as f32 / page_bounds.height();
    (candidate_bounds.left - golden_bounds.left).abs() * x_scale
        <= EXACT_IMAGE_PLACEMENT_RASTER_PIXELS
        && (candidate_bounds.right - golden_bounds.right).abs() * x_scale
            <= EXACT_IMAGE_PLACEMENT_RASTER_PIXELS
        && (candidate_bounds.bottom - golden_bounds.bottom).abs() * y_scale
            <= EXACT_IMAGE_PLACEMENT_RASTER_PIXELS
        && (candidate_bounds.top - golden_bounds.top).abs() * y_scale
            <= EXACT_IMAGE_PLACEMENT_RASTER_PIXELS
}

fn visual_diff_metrics(
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
    significant_channel_delta: u8,
    text_masks: &[PdfBounds],
    localized_graphics: &[LocalizedGraphicRegion],
    page_bounds: PdfBounds,
) -> Result<VisualDiffMetrics> {
    if candidate.width_px != golden.width_px || candidate.height_px.abs_diff(golden.height_px) > 1 {
        return Err(CalibrationError::OfficeGolden(format!(
            "rendered page dimensions differ: candidate={}x{}, golden={}x{}",
            candidate.width_px, candidate.height_px, golden.width_px, golden.height_px
        )));
    }
    // The media-box contract has already accepted the vector page geometry.
    // At a fixed raster width, sub-point height differences can round to one
    // pixel; compare the shared rows instead of rejecting equivalent pages.
    let comparison_height_px = candidate.height_px.min(golden.height_px);
    let page_pixels = (candidate.width_px * comparison_height_px) as usize;
    let mut total_pixels = 0usize;
    let mut significant_pixels = 0usize;
    let mut absolute_delta_sum = 0u64;
    let mut max_channel_delta = 0u8;
    let text_mask_rows = text_mask_x_spans_by_row(
        candidate.width_px,
        golden.height_px,
        page_bounds,
        text_masks,
    );
    let row_bytes = candidate.width_px as usize * 4;
    for ((candidate_row, golden_row), text_mask_spans) in candidate
        .rgba
        .chunks_exact(row_bytes)
        .zip(golden.rgba.chunks_exact(row_bytes))
        .zip(&text_mask_rows)
        .take(comparison_height_px as usize)
    {
        // Mask spans are sorted and merged. Count every unmasked pixel, but
        // only calculate RGB deltas for runs whose bytes differ.
        let mut compare_run = |start: usize, end: usize| {
            let candidate = &candidate_row[start * 4..end * 4];
            let golden = &golden_row[start * 4..end * 4];
            total_pixels += end - start;
            if candidate == golden {
                return;
            }
            for (left, right) in candidate
                .as_chunks::<4>()
                .0
                .iter()
                .zip(golden.as_chunks::<4>().0)
            {
                let mut pixel_max = 0u8;
                for channel in 0..3 {
                    let delta = left[channel].abs_diff(right[channel]);
                    absolute_delta_sum += u64::from(delta);
                    pixel_max = pixel_max.max(delta);
                }
                max_channel_delta = max_channel_delta.max(pixel_max);
                if pixel_max > significant_channel_delta {
                    significant_pixels += 1;
                }
            }
        };
        let mut start = 0;
        for span in text_mask_spans {
            compare_run(start, span.start as usize);
            start = span.end as usize;
        }
        compare_run(start, candidate.width_px as usize);
    }
    let mut localized_graphics_regions = 0usize;
    let mut max_localized_graphics_significant_pixel_fraction = 0.0_f64;
    let mut max_localized_graphics_mean_absolute_channel_delta = 0.0_f64;
    let mut pixel_regions = localized_graphics
        .iter()
        .filter_map(|region| {
            pdf_bounds_to_pixel_rect(
                region.bounds,
                page_bounds,
                candidate.width_px,
                comparison_height_px,
            )
            .map(|rect| (rect, region.comparison))
        })
        .collect::<Vec<_>>();
    pixel_regions.sort_unstable_by_key(|(rect, comparison)| {
        (
            rect.top,
            rect.left,
            rect.height,
            rect.width,
            match comparison {
                LocalizedGraphicsComparison::Pixels => (0, [0, 0, 0]),
                LocalizedGraphicsComparison::SoftMaskStencil { solid_rgb } => (1, *solid_rgb),
            },
        )
    });
    pixel_regions.dedup();
    for (rect, comparison) in pixel_regions {
        // The text contract has already verified content, style, bounds, and
        // font assignment before this raster stage. Office can place an image
        // XObject below independently painted text while another producer
        // preserves the same background as vectors. Attribute only the
        // unoccluded pixels to that unmatched image; otherwise text rasterizer
        // differences inside the image bounds are counted a second time as a
        // graphics error. The localized guard remains strict everywhere not
        // covered by a verified text run.
        let localized = match comparison {
            LocalizedGraphicsComparison::Pixels => localized_visual_diff_metrics_with_text_masks(
                candidate,
                golden,
                rect,
                significant_channel_delta,
                comparison_height_px,
                &text_mask_rows,
            ),
            LocalizedGraphicsComparison::SoftMaskStencil { solid_rgb } => {
                localized_stencil_diff_metrics(
                    candidate,
                    golden,
                    rect,
                    solid_rgb,
                    significant_channel_delta,
                    comparison_height_px,
                    TEXT_EDGE_TOLERANCE_RASTER_PIXELS.ceil() as u32,
                )
            }
        };
        if std::env::var("OOXMLSDK_GOLDEN_TRACE_STAGES").is_ok_and(|value| value == "1") {
            eprintln!(
                "office-golden localized-image rect=[{} {} {} {}] comparison={comparison:?} significant_fraction={} mean_delta={}",
                rect.left,
                rect.top,
                rect.width,
                rect.height,
                localized.significant_pixel_fraction,
                localized.mean_absolute_channel_delta,
            );
        }
        localized_graphics_regions += 1;
        max_localized_graphics_significant_pixel_fraction =
            max_localized_graphics_significant_pixel_fraction
                .max(localized.significant_pixel_fraction);
        max_localized_graphics_mean_absolute_channel_delta =
            max_localized_graphics_mean_absolute_channel_delta
                .max(localized.mean_absolute_channel_delta);
    }
    let masked_pixels = page_pixels - total_pixels;
    Ok(VisualDiffMetrics {
        page_pixels,
        total_pixels,
        masked_pixels,
        significant_pixels,
        significant_pixel_fraction: ratio(significant_pixels as u64, total_pixels as u64),
        mean_absolute_channel_delta: ratio(absolute_delta_sum, total_pixels as u64 * 3),
        max_channel_delta,
        localized_graphics_regions,
        max_localized_graphics_significant_pixel_fraction,
        max_localized_graphics_mean_absolute_channel_delta,
    })
}

#[derive(Clone, Copy, Debug)]
struct TextMaskXSpan {
    start: u32,
    end: u32,
}

fn ratio(numerator: u64, denominator: u64) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        numerator as f64 / denominator as f64
    }
}

fn pixel_center_span(
    first_center_coordinate: f32,
    last_center_coordinate: f32,
    extent_start: f32,
    extent_end: f32,
    pixels: u32,
) -> Option<TextMaskXSpan> {
    if pixels == 0 || extent_end <= extent_start {
        return None;
    }
    let scale = pixels as f32 / (extent_end - extent_start);
    let first = ((first_center_coordinate - extent_start) * scale - 0.5).ceil() as i64;
    let last = ((last_center_coordinate - extent_start) * scale - 0.5).floor() as i64;
    let start = first.max(0).min(i64::from(pixels)) as u32;
    let end = (last + 1).max(0).min(i64::from(pixels)) as u32;
    (start < end).then_some(TextMaskXSpan { start, end })
}

fn horizontal_pixel_center_span(
    left: f32,
    right: f32,
    page: PdfBounds,
    width_px: u32,
) -> Option<TextMaskXSpan> {
    pixel_center_span(left, right, page.left, page.right, width_px)
}

fn vertical_pixel_center_span(
    bottom: f32,
    top: f32,
    page: PdfBounds,
    height_px: u32,
) -> Option<TextMaskXSpan> {
    // Raster rows grow down from the PDF top edge.
    pixel_center_span(
        page.top - top,
        page.top - bottom,
        0.0,
        page.top - page.bottom,
        height_px,
    )
}

fn pdf_bounds_to_pixel_rect(
    bounds: PdfBounds,
    page: PdfBounds,
    width_px: u32,
    height_px: u32,
) -> Option<PixelRect> {
    let x = horizontal_pixel_center_span(bounds.left, bounds.right, page, width_px)?;
    let y = vertical_pixel_center_span(bounds.bottom, bounds.top, page, height_px)?;
    Some(PixelRect {
        left: x.start,
        top: y.start,
        width: x.end - x.start,
        height: y.end - y.start,
    })
}

#[derive(Clone, Copy, Debug, Default)]
struct LocalizedVisualDiffMetrics {
    significant_pixel_fraction: f64,
    mean_absolute_channel_delta: f64,
}

#[cfg(test)]
fn localized_visual_diff_metrics(
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
    rect: PixelRect,
    significant_channel_delta: u8,
    comparison_height_px: u32,
) -> LocalizedVisualDiffMetrics {
    localized_visual_diff_metrics_with_optional_text_masks(
        candidate,
        golden,
        rect,
        significant_channel_delta,
        comparison_height_px,
        None,
    )
}

fn localized_visual_diff_metrics_with_text_masks(
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
    rect: PixelRect,
    significant_channel_delta: u8,
    comparison_height_px: u32,
    text_mask_rows: &[Vec<TextMaskXSpan>],
) -> LocalizedVisualDiffMetrics {
    localized_visual_diff_metrics_with_optional_text_masks(
        candidate,
        golden,
        rect,
        significant_channel_delta,
        comparison_height_px,
        Some(text_mask_rows),
    )
}

fn localized_visual_diff_metrics_with_optional_text_masks(
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
    rect: PixelRect,
    significant_channel_delta: u8,
    comparison_height_px: u32,
    text_mask_rows: Option<&[Vec<TextMaskXSpan>]>,
) -> LocalizedVisualDiffMetrics {
    // Image XObject bounds are independently rounded to each producer's
    // output grid. Exclude exactly one fixed-raster sample at the perimeter
    // when the region has a real interior. The page comparison still observes
    // that perimeter, while the localized omission guard compares the stable
    // image content rather than a subpixel resampling edge.
    let rect = inset_pixel_rect(rect, 1).unwrap_or(rect);
    // Office frequently resamples a source image while writing PDF. For
    // tdf170095 the Office and candidate placements differ by less than
    // 0.55 pt, which becomes one raster-pixel phase at the fixed golden
    // width even though the visible image content is unchanged. Select one
    // global subpixel alignment for the complete localized region; do not
    // search independently per block, which could hide missing or displaced
    // image content.
    (-1..=1)
        .flat_map(|offset_y| (-1..=1).map(move |offset_x| (offset_x, offset_y)))
        .filter(|&(offset_x, offset_y)| {
            shifted_pixel_rect_fits(
                rect,
                offset_x,
                offset_y,
                candidate.width_px,
                comparison_height_px,
            )
        })
        .map(|(offset_x, offset_y)| {
            localized_visual_diff_metrics_at_offset(
                candidate,
                golden,
                rect,
                significant_channel_delta,
                comparison_height_px,
                PixelOffset {
                    x: offset_x,
                    y: offset_y,
                },
                text_mask_rows,
            )
        })
        .min_by(|left, right| {
            left.significant_pixel_fraction
                .total_cmp(&right.significant_pixel_fraction)
                .then_with(|| {
                    left.mean_absolute_channel_delta
                        .total_cmp(&right.mean_absolute_channel_delta)
                })
        })
        .unwrap_or_default()
}

fn inset_pixel_rect(rect: PixelRect, amount: u32) -> Option<PixelRect> {
    let inset = amount.checked_mul(2)?;
    Some(PixelRect {
        left: rect.left.checked_add(amount)?,
        top: rect.top.checked_add(amount)?,
        width: rect.width.checked_sub(inset)?,
        height: rect.height.checked_sub(inset)?,
    })
    .filter(|rect| rect.width > 0 && rect.height > 0)
}

fn shifted_pixel_rect_fits(
    rect: PixelRect,
    offset_x: i32,
    offset_y: i32,
    width_px: u32,
    height_px: u32,
) -> bool {
    let left = i64::from(rect.left) + i64::from(offset_x);
    let top = i64::from(rect.top) + i64::from(offset_y);
    left >= 0
        && top >= 0
        && left + i64::from(rect.width) <= i64::from(width_px)
        && top + i64::from(rect.height) <= i64::from(height_px)
}

#[derive(Clone, Copy)]
struct PixelOffset {
    x: i32,
    y: i32,
}

#[derive(Clone, Copy)]
struct LocalizedRgbSample {
    candidate: [u8; 3],
    golden: [u8; 3],
}

fn localized_visual_diff_metrics_at_offset(
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
    rect: PixelRect,
    significant_channel_delta: u8,
    comparison_height_px: u32,
    candidate_offset: PixelOffset,
    text_mask_rows: Option<&[Vec<TextMaskXSpan>]>,
) -> LocalizedVisualDiffMetrics {
    // Resolve both producers through the same box filter before measuring
    // them. This is a uniform sampling normalization: it absorbs different
    // antialias sample phases without knowing whether the pixels came from
    // text, a soft mask, a vector shape, a shadow, or a photograph.
    const BLOCK_SIZE: u32 = 4;
    let right = (rect.left + rect.width).min(candidate.width_px);
    let bottom = (rect.top + rect.height).min(comparison_height_px);
    let mut resolved = Vec::new();
    for block_top in (rect.top..bottom).step_by(BLOCK_SIZE as usize) {
        for block_left in (rect.left..right).step_by(BLOCK_SIZE as usize) {
            let block_right = (block_left + BLOCK_SIZE).min(right);
            let block_bottom = (block_top + BLOCK_SIZE).min(bottom);
            let mut candidate_sum = [0u32; 3];
            let mut golden_sum = [0u32; 3];
            let mut pixels = 0u32;
            for y in block_top..block_bottom {
                for x in block_left..block_right {
                    if text_mask_rows.is_some_and(|rows| {
                        rows.get(y as usize)
                            .is_some_and(|spans| pixel_is_in_text_mask(spans, x))
                    }) {
                        continue;
                    }
                    let candidate_pixel = pixel_rgb(
                        candidate,
                        (i64::from(x) + i64::from(candidate_offset.x)) as u32,
                        (i64::from(y) + i64::from(candidate_offset.y)) as u32,
                    );
                    let golden_pixel = pixel_rgb(golden, x, y);
                    for channel in 0..3 {
                        candidate_sum[channel] += u32::from(candidate_pixel[channel]);
                        golden_sum[channel] += u32::from(golden_pixel[channel]);
                    }
                    pixels += 1;
                }
            }
            if pixels == 0 {
                continue;
            }
            resolved.push(LocalizedRgbSample {
                candidate: candidate_sum.map(|sum| (sum / pixels) as u8),
                golden: golden_sum.map(|sum| (sum / pixels) as u8),
            });
        }
    }

    // Kompari's image-agnostic comparison core normalizes the significant
    // foreground fraction to a dominant background shared by both images, so
    // unchanged background cannot dilute a missing or recolored feature. The
    // mean delta has a different purpose: it detects broad low-contrast
    // changes and therefore keeps the complete unmasked region as its
    // denominator. Using only foreground blocks for that mean amplifies a few
    // sub-threshold antialias samples into a false broad-area failure.
    let common_background = dominant_rgb(resolved.iter().map(|sample| sample.candidate))
        .zip(dominant_rgb(resolved.iter().map(|sample| sample.golden)))
        .and_then(|(candidate, golden)| (candidate == golden).then_some(candidate));
    let mut significant = 0u64;
    let mut foreground_samples = 0u64;
    let mut mean_absolute_delta_sum = 0u64;
    let mut mean_samples = 0u64;
    for sample in resolved {
        let deltas = [
            sample.candidate[0].abs_diff(sample.golden[0]),
            sample.candidate[1].abs_diff(sample.golden[1]),
            sample.candidate[2].abs_diff(sample.golden[2]),
        ];
        mean_absolute_delta_sum += deltas.iter().copied().map(u64::from).sum::<u64>();
        mean_samples += 1;
        if common_background
            .is_some_and(|background| sample.candidate == background && sample.golden == background)
        {
            continue;
        }
        significant +=
            u64::from(deltas.iter().copied().max().unwrap_or_default() > significant_channel_delta);
        foreground_samples += 1;
    }
    LocalizedVisualDiffMetrics {
        significant_pixel_fraction: ratio(significant, foreground_samples),
        mean_absolute_channel_delta: ratio(mean_absolute_delta_sum, mean_samples * 3),
    }
}

fn pixel_is_in_text_mask(spans: &[TextMaskXSpan], x: u32) -> bool {
    spans
        .iter()
        .take_while(|span| span.start <= x)
        .any(|span| x < span.end)
}

fn localized_stencil_diff_metrics(
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
    rect: PixelRect,
    solid_rgb: [u8; 3],
    significant_channel_delta: u8,
    comparison_height_px: u32,
    radius: u32,
) -> LocalizedVisualDiffMetrics {
    let right = (rect.left + rect.width).min(candidate.width_px);
    let bottom = (rect.top + rect.height).min(comparison_height_px);
    let width = right.saturating_sub(rect.left);
    let height = bottom.saturating_sub(rect.top);
    if width == 0 || height == 0 {
        return LocalizedVisualDiffMetrics::default();
    }

    let candidate_mask = stencil_core_mask(
        candidate,
        rect.left,
        rect.top,
        width,
        height,
        solid_rgb,
        significant_channel_delta,
    );
    let golden_mask = stencil_core_mask(
        golden,
        rect.left,
        rect.top,
        width,
        height,
        solid_rgb,
        significant_channel_delta,
    );
    let candidate_pixels = candidate_mask.iter().filter(|&&pixel| pixel).count() as u64;
    let golden_pixels = golden_mask.iter().filter(|&&pixel| pixel).count() as u64;
    let stencil_pixels = candidate_pixels + golden_pixels;
    if stencil_pixels == 0 {
        // A fully transparent stencil has no visible contract of its own; the
        // surrounding page comparison still covers the rendered background.
        return LocalizedVisualDiffMetrics::default();
    }

    let unmatched = unmatched_stencil_pixels(&candidate_mask, &golden_mask, width, height, radius)
        + unmatched_stencil_pixels(&golden_mask, &candidate_mask, width, height, radius);
    LocalizedVisualDiffMetrics {
        significant_pixel_fraction: ratio(unmatched, stencil_pixels),
        // A recolored or missing core produces no matching stencil samples and
        // is represented by the foreground-normalized significant fraction.
        mean_absolute_channel_delta: 0.0,
    }
}

fn stencil_core_mask(
    image: &RenderedPageImage,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    solid_rgb: [u8; 3],
    channel_tolerance: u8,
) -> Vec<bool> {
    let mut mask = Vec::with_capacity((width * height) as usize);
    for y in top..top + height {
        for x in left..left + width {
            mask.push(pixel_matches_stencil_paint(
                pixel_rgb(image, x, y),
                solid_rgb,
                channel_tolerance,
            ));
        }
    }
    mask
}

fn pixel_matches_stencil_paint(actual: [u8; 3], solid_rgb: [u8; 3], channel_tolerance: u8) -> bool {
    const WHITE: u8 = u8::MAX;

    // A fixed-width page raster can resample a one-device-pixel stencil until
    // no fully opaque sample survives. Recognize the PDF alpha-compositing
    // line between the solid paint and the white page backdrop rather than
    // requiring the straight paint color itself.
    let Some(reference_channel) = solid_rgb
        .iter()
        .enumerate()
        .max_by_key(|(_, component)| WHITE - **component)
        .filter(|(_, component)| **component != WHITE)
        .map(|(channel, _)| channel)
    else {
        return false;
    };
    let reference_contrast = u16::from(WHITE - solid_rgb[reference_channel]);
    let reference_delta = u16::from(WHITE - actual[reference_channel]);
    if reference_delta <= u16::from(channel_tolerance) {
        return false;
    }
    let alpha = ((reference_delta * u16::from(WHITE) + reference_contrast / 2)
        / reference_contrast)
        .min(u16::from(WHITE));
    actual.into_iter().zip(solid_rgb).all(|(actual, solid)| {
        let contrast = u16::from(WHITE - solid);
        let expected = WHITE - ((contrast * alpha + u16::from(WHITE) / 2) / u16::from(WHITE)) as u8;
        actual.abs_diff(expected) <= channel_tolerance
    })
}

fn unmatched_stencil_pixels(
    source: &[bool],
    target: &[bool],
    width: u32,
    height: u32,
    radius: u32,
) -> u64 {
    let stride = width as usize + 1;
    let mut integral = vec![0u32; stride * (height as usize + 1)];
    for y in 0..height as usize {
        let mut row_sum = 0u32;
        for x in 0..width as usize {
            row_sum += u32::from(target[y * width as usize + x]);
            integral[(y + 1) * stride + x + 1] = integral[y * stride + x + 1] + row_sum;
        }
    }

    let mut unmatched = 0u64;
    for y in 0..height {
        for x in 0..width {
            if !source[(y * width + x) as usize] {
                continue;
            }
            let left = x.saturating_sub(radius) as usize;
            let top = y.saturating_sub(radius) as usize;
            let right = (x + radius + 1).min(width) as usize;
            let bottom = (y + radius + 1).min(height) as usize;
            let target_pixels = integral[bottom * stride + right] + integral[top * stride + left]
                - integral[top * stride + right]
                - integral[bottom * stride + left];
            unmatched += u64::from(target_pixels == 0);
        }
    }
    unmatched
}

fn dominant_rgb(samples: impl Iterator<Item = [u8; 3]>) -> Option<[u8; 3]> {
    let mut counts = BTreeMap::<[u8; 3], usize>::new();
    let mut sample_count = 0usize;
    for sample in samples {
        *counts.entry(sample).or_default() += 1;
        sample_count += 1;
    }
    let (color, count) = counts
        .into_iter()
        .max_by_key(|(color, count)| (*count, *color))?;
    (count > sample_count / 4).then_some(color)
}

#[inline]
fn pixel_rgb(image: &RenderedPageImage, x: u32, y: u32) -> [u8; 3] {
    let offset = ((y * image.width_px + x) * 4) as usize;
    [
        image.rgba[offset],
        image.rgba[offset + 1],
        image.rgba[offset + 2],
    ]
}

fn text_mask_x_spans_by_row(
    width_px: u32,
    height_px: u32,
    page: PdfBounds,
    masks: &[PdfBounds],
) -> Vec<Vec<TextMaskXSpan>> {
    let mut rows = vec![Vec::new(); height_px as usize];
    let page_width = page.right - page.left;
    let page_height = page.top - page.bottom;
    if page_width <= 0.0 || page_height <= 0.0 {
        return rows;
    }
    for mask in masks {
        let Some(x) = horizontal_pixel_center_span(
            mask.left - TEXT_MASK_PADDING_PT,
            mask.right + TEXT_MASK_PADDING_PT,
            page,
            width_px,
        ) else {
            continue;
        };
        let Some(y) = vertical_pixel_center_span(
            mask.bottom - TEXT_MASK_PADDING_PT,
            mask.top + TEXT_MASK_PADDING_PT,
            page,
            height_px,
        ) else {
            continue;
        };
        for row in &mut rows[y.start as usize..y.end as usize] {
            row.push(x);
        }
    }
    for row in &mut rows {
        row.sort_unstable_by_key(|span| span.start);
        if row.len() < 2 {
            continue;
        }
        let mut merged = 0usize;
        for index in 1..row.len() {
            if row[index].start <= row[merged].end {
                row[merged].end = row[merged].end.max(row[index].end);
            } else {
                merged += 1;
                row[merged] = row[index];
            }
        }
        row.truncate(merged + 1);
    }
    rows
}

fn write_failure_page_artifacts(
    artifact_dir: &Path,
    page_index: usize,
    candidate: &RenderedPageImage,
    golden: &RenderedPageImage,
) -> Result<()> {
    write_png(
        &artifact_dir.join(format!("page-{page_index}-candidate.png")),
        candidate.width_px,
        candidate.height_px,
        &candidate.rgba,
    )?;
    write_png(
        &artifact_dir.join(format!("page-{page_index}-golden.png")),
        golden.width_px,
        golden.height_px,
        &golden.rgba,
    )?;
    let comparison_height_px = candidate.height_px.min(golden.height_px);
    let diff = candidate
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(golden.rgba.as_chunks::<4>().0.iter())
        .flat_map(|(candidate_pixel, golden_pixel)| {
            let delta = (0..3)
                .map(|channel| candidate_pixel[channel].abs_diff(golden_pixel[channel]))
                .max()
                .unwrap_or(0);
            [delta, 0, 0, 255]
        })
        .collect::<Vec<_>>();
    write_png(
        &artifact_dir.join(format!("page-{page_index}-diff.png")),
        candidate.width_px,
        comparison_height_px,
        &diff,
    )?;
    Ok(())
}

fn format_page_ranges(page_indices: &[usize]) -> String {
    let Some((&first, rest)) = page_indices.split_first() else {
        return "none".to_string();
    };
    let mut ranges = Vec::new();
    let mut start = first;
    let mut end = first;
    for &page_index in rest {
        if page_index == end + 1 {
            end = page_index;
            continue;
        }
        ranges.push(format_page_range(start, end));
        start = page_index;
        end = page_index;
    }
    ranges.push(format_page_range(start, end));
    ranges.join(",")
}

fn format_page_range(start: usize, end: usize) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

enum CandidateDiagnosticsState {
    Uncollected,
    Collected(PdfConversionDiagnostics),
    Failed(String),
}

fn validate_candidate_font_contract(candidate_pdf: &[u8], audit: &PdfFontAudit) -> Result<()> {
    if !audit.issues.is_empty() {
        let samples = audit
            .issues
            .iter()
            .take(8)
            .map(|issue| {
                format!(
                    "{}@page:{}/run:{}/portion:{:?}/glyph:{:?}: {}",
                    issue.kind.as_str(),
                    issue.page_index,
                    issue.text_run_index,
                    issue.portion_index,
                    issue.glyph_index,
                    issue.detail
                )
            })
            .collect::<Vec<_>>()
            .join("; ");
        return Err(CalibrationError::OfficeGolden(format!(
            "candidate font audit found {} issue(s): {samples}",
            audit.issues.len()
        )));
    }

    let structure = pdf_font_structure(candidate_pdf).map_err(|error| {
        CalibrationError::OfficeGolden(format!(
            "candidate PDF font structure could not be read: {error}"
        ))
    })?;
    if structure.actual_text_span_count < audit.actual_text_cluster_count {
        return Err(CalibrationError::OfficeGolden(format!(
            "candidate has {} multi-glyph text cluster(s) but only {} ActualText span(s)",
            audit.actual_text_cluster_count, structure.actual_text_span_count
        )));
    }
    let fonts = structure
        .pages
        .iter()
        .flat_map(|page| &page.fonts)
        .collect::<Vec<_>>();

    let mut issues = Vec::new();
    for font in fonts {
        if font.subtype.as_deref() == Some("Type0") && font.descendant_subtype.is_none() {
            issues.push(format!(
                "{} Type0 font has no descendant font",
                font.resource_path
            ));
        }
        if font.subtype.as_deref() == Some("Type0")
            && let (Some(base), Some(descendant)) = (&font.base_font, &font.descendant_base_font)
            && !type0_base_font_matches_descendant(
                base,
                descendant,
                font.descendant_subtype.as_deref(),
                font.encoding.as_deref(),
            )
        {
            issues.push(format!(
                "{} Type0 BaseFont is incompatible with its descendant: {base:?}, descendant={descendant:?}, subtype={:?}, encoding={:?}",
                font.resource_path, font.descendant_subtype, font.encoding
            ));
        }
        // Krilla represents color/bitmap glyphs through Type3 char procedures;
        // other font resources are expected to carry an embedded font stream.
        if font.subtype.as_deref() != Some("Type3") && font.embedded_font_kind.is_none() {
            issues.push(format!(
                "{} {:?} font has no embedded font stream",
                font.resource_path, font.subtype
            ));
        }
        if font.subtype.as_deref() != Some("Type3") {
            for (name, missing) in [
                ("Flags", font.descriptor_flags.is_none()),
                ("FontBBox", font.font_bounds.is_none()),
                ("Ascent", font.ascent.is_none()),
                ("Descent", font.descent.is_none()),
            ] {
                if missing {
                    issues.push(format!(
                        "{} {:?} font descriptor has no {name}",
                        font.resource_path, font.subtype
                    ));
                }
            }
        }
        if !font.has_to_unicode {
            issues.push(format!(
                "{} {:?} font has no ToUnicode map",
                font.resource_path, font.subtype
            ));
        } else if let Some(error) = &font.to_unicode_error {
            issues.push(format!(
                "{} {:?} font has invalid ToUnicode map: {error}",
                font.resource_path, font.subtype
            ));
        } else if font
            .to_unicode_mapping_count
            .is_none_or(|mapping_count| mapping_count == 0)
        {
            issues.push(format!(
                "{} {:?} font has an empty ToUnicode map",
                font.resource_path, font.subtype
            ));
        }
        if issues.len() >= 16 {
            break;
        }
    }
    if issues.is_empty() {
        Ok(())
    } else {
        Err(CalibrationError::OfficeGolden(format!(
            "candidate PDF font integrity failed: {}",
            issues.join("; ")
        )))
    }
}

fn type0_base_font_matches_descendant(
    base_font: &str,
    descendant_base_font: &str,
    descendant_subtype: Option<&str>,
    encoding: Option<&str>,
) -> bool {
    match descendant_subtype {
        // ISO 32000-1:2008, 9.7.6.1: a CIDFontType0 root name is the
        // descendant BaseFont followed by a hyphen and the CMap name.
        Some("CIDFontType0") => encoding
            .is_some_and(|encoding| base_font == format!("{descendant_base_font}-{encoding}")),
        // The same clause requires a CIDFontType2 root name to equal the
        // descendant BaseFont name.
        Some("CIDFontType2") | None => base_font == descendant_base_font,
        Some(_) => false,
    }
}

fn collect_candidate_diagnostics(
    source_path: &Path,
    options: &ooxmlsdk_pdf::PdfOptions,
    state: &mut CandidateDiagnosticsState,
) {
    if !matches!(state, CandidateDiagnosticsState::Uncollected) {
        return;
    }
    *state = match crate::render::render_fixture_pdf_with_diagnostics(source_path, options.clone())
    {
        Ok(output) => CandidateDiagnosticsState::Collected(output.diagnostics),
        Err(error) => CandidateDiagnosticsState::Failed(error.to_string()),
    };
}

fn write_candidate_artifact(
    case_id: &str,
    candidate_pdf: &[u8],
    golden_pdf: &[u8],
    font_audit: &PdfFontAudit,
    diagnostics: &CandidateDiagnosticsState,
    diagnostic_pages: &[usize],
) -> Result<PathBuf> {
    let artifact_dir = workspace_root().join("target/office-golden").join(case_id);
    fs::create_dir_all(&artifact_dir)?;
    fs::write(artifact_dir.join("candidate.pdf"), candidate_pdf)?;
    write_pretty_json(
        &artifact_dir.join("candidate-font-audit.json"),
        &font_audit_json(font_audit),
    )?;
    let font_structure = json!({
        "schema_version": 1,
        "candidate": font_structure_json(candidate_pdf),
        "golden": font_structure_json(golden_pdf),
    });
    write_pretty_json(
        &artifact_dir.join("pdf-font-structure.json"),
        &font_structure,
    )?;
    if let CandidateDiagnosticsState::Collected(diagnostics) = diagnostics {
        // Keep the semantic text passed from layout to the PDF writer by page.
        // Comparing this with extraction isolates writer transport problems
        // from layout/import problems without trusting the reference CMap.
        let pages = diagnostics
            .pages
            .iter()
            .map(|page| {
                json!({
                    "page_index": page.page_index,
                    "text": page.text_runs.iter().map(|run| run.pdf_text.as_str()).collect::<String>(),
                })
            })
            .collect::<Vec<_>>();
        write_pretty_json(
            &artifact_dir.join("candidate-layout-text.json"),
            &json!({ "schema_version": 1, "pages": pages }),
        )?;
        let fonts = diagnostics
            .fonts
            .iter()
            .enumerate()
            .map(|(font_index, font)| {
                json!({
                    "font_index": font_index,
                    "font_id": font.font_id,
                    "face_index": font.face_index,
                    "data_len": font.data_len,
                    "parse_error": font.parse_error,
                    "checksum_adjustment": font.checksum_adjustment,
                    "postscript_name": font.postscript_name,
                    "family_names": font.family_names,
                    "style_name": font.style_name,
                    "units_per_em": font.units_per_em,
                    "glyph_count": font.glyph_count,
                    "ascender_em": font.ascender_em,
                    "descender_em": font.descender_em,
                    "cap_height_em": font.cap_height_em,
                    "global_bounds_em": glyph_bounds_json(font.global_bounds_em),
                    "monospaced": font.monospaced,
                })
            })
            .collect::<Vec<_>>();
        write_pretty_json(
            &artifact_dir.join("candidate-font-selection.json"),
            &json!({ "schema_version": 1, "status": "ok", "fonts": fonts }),
        )?;
    } else if let CandidateDiagnosticsState::Failed(error) = diagnostics {
        write_pretty_json(
            &artifact_dir.join("candidate-font-selection.json"),
            &json!({ "schema_version": 1, "status": "error", "error": error }),
        )?;
    }
    write_candidate_glyph_pages(&artifact_dir, diagnostics, diagnostic_pages)?;
    Ok(artifact_dir)
}

fn write_painted_glyph_diagnostic_artifact(
    artifact_dir: &Path,
    candidate_pdf: &[u8],
    golden_pdf: &[u8],
) -> Result<()> {
    let diagnostic = match compare_painted_glyphs(candidate_pdf, golden_pdf) {
        Ok(report) => json!({
            "schema_version": 1,
            "status": "ok",
            "purpose": "diagnostic only; does not change golden acceptance",
            "report": report,
        }),
        Err(error) => json!({
            "schema_version": 1,
            "status": "unavailable",
            "error": error,
        }),
    };
    write_pretty_json(
        &artifact_dir.join("painted-glyph-diagnostic.json"),
        &diagnostic,
    )
}

fn font_audit_json(audit: &PdfFontAudit) -> Value {
    let issues = audit
        .issues
        .iter()
        .map(|issue| {
            json!({
                "kind": issue.kind.as_str(),
                "page_index": issue.page_index,
                "text_run_index": issue.text_run_index,
                "portion_index": issue.portion_index,
                "glyph_run_index": issue.glyph_run_index,
                "glyph_index": issue.glyph_index,
                "detail": issue.detail,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "schema_version": 1,
        "status": if issues.is_empty() { "ok" } else { "error" },
        "font_count": audit.fonts.len(),
        "text_portion_count": audit.text_portion_count,
        "painted_text_portion_count": audit.painted_text_portion_count,
        "explicit_glyph_portion_count": audit.explicit_glyph_portion_count,
        "glyph_run_count": audit.glyph_run_count,
        "glyph_count": audit.glyph_count,
        "explicit_symbol_notdef_glyph_count": audit.explicit_symbol_notdef_glyph_count,
        "actual_text_cluster_count": audit.actual_text_cluster_count,
        "issues": issues,
    })
}

fn font_structure_json(pdf: &[u8]) -> Value {
    match pdf_font_structure(pdf) {
        Ok(summary) => json!({ "status": "ok", "summary": summary }),
        Err(error) => json!({ "status": "error", "error": error }),
    }
}

fn write_candidate_glyph_pages(
    artifact_dir: &Path,
    diagnostics: &CandidateDiagnosticsState,
    diagnostic_pages: &[usize],
) -> Result<()> {
    let CandidateDiagnosticsState::Collected(diagnostics) = diagnostics else {
        return Ok(());
    };
    let selected = diagnostic_pages
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<_>>();
    let trace_dir = artifact_dir.join("candidate-glyph-trace");
    fs::create_dir_all(&trace_dir)?;
    let mut written_pages = Vec::new();
    for page_index in selected {
        let Some(page) = diagnostics.pages.get(page_index) else {
            continue;
        };
        written_pages.push(page_index);
        write_pretty_json(
            &trace_dir.join(format!("page-{page_index}.json")),
            &glyph_page_json(page),
        )?;
    }
    write_pretty_json(
        &trace_dir.join("index.json"),
        &json!({
            "schema_version": 1,
            "page_count": diagnostics.pages.len(),
            "written_pages": written_pages,
        }),
    )
}

fn glyph_page_json(page: &ooxmlsdk_pdf::PdfPageDiagnostics) -> Value {
    let text_runs = page
        .text_runs
        .iter()
        .map(|text| {
            let portions = text
                .portions
                .iter()
                .map(|portion| {
                    let glyph_runs = portion
                        .glyph_runs
                        .iter()
                        .map(|run| {
                            let glyphs = run
                                .glyphs
                                .iter()
                                .map(|glyph| {
                                    json!({
                                        "glyph_id": glyph.glyph_id,
                                        "text_range": [glyph.text_range_start, glyph.text_range_end],
                                        "x_advance_em": glyph.x_advance_em,
                                        "x_offset_em": glyph.x_offset_em,
                                        "y_offset_em": glyph.y_offset_em,
                                        "y_advance_em": glyph.y_advance_em,
                                        "bounds_em": glyph.bounds_em.map(glyph_bounds_json),
                                    })
                                })
                                .collect::<Vec<_>>();
                            json!({
                                "font_index": run.font_index,
                                "x_offset_pt": run.x_offset_pt,
                                "synthetic_bold": run.synthetic_bold,
                                "synthetic_italic": run.synthetic_italic,
                                "glyphs": glyphs,
                            })
                        })
                        .collect::<Vec<_>>();
                    json!({
                        "kind": format!("{:?}", portion.kind).to_ascii_lowercase(),
                        "text_range": [portion.text_range_start, portion.text_range_end],
                        "x_pt": portion.x_pt,
                        "baseline_y_pt": portion.baseline_y_pt,
                        "width_pt": portion.width_pt,
                        "has_explicit_glyphs": portion.has_explicit_glyphs,
                        "glyph_runs": glyph_runs,
                    })
                })
                .collect::<Vec<_>>();
            json!({
                "text": text.text,
                "source_frame_index": text.source_frame_index,
                "source_line_index": text.source_line_index,
                "source_path": text.source_path,
                "x_pt": text.x_pt,
                "y_pt": text.y_pt,
                "baseline_y_pt": text.baseline_y_pt,
                "line_height_pt": text.line_height_pt,
                "width_pt": text.width_pt,
                "font_size_pt": text.font_size_pt,
                "character_spacing_pt": text.character_spacing_pt,
                "baseline_shift_pt": text.baseline_shift_pt,
                "requested_font_family": text.requested_font_family,
                "requested_east_asia_font_family": text.requested_east_asia_font_family,
                "requested_complex_font_family": text.requested_complex_font_family,
                "bold": text.bold,
                "italic": text.italic,
                "small_caps": text.small_caps,
                "portions": portions,
            })
        })
        .collect::<Vec<_>>();
    json!({
        "schema_version": 1,
        "page_index": page.page_index,
        "width_pt": page.width_pt,
        "height_pt": page.height_pt,
        "text_runs": text_runs,
    })
}

fn glyph_bounds_json(bounds: ooxmlsdk_pdf::PdfGlyphBoundsDiagnostics) -> Value {
    json!({
        "x_min_em": bounds.x_min_em,
        "y_min_em": bounds.y_min_em,
        "x_max_em": bounds.x_max_em,
        "y_max_em": bounds.y_max_em,
    })
}

fn write_pretty_json(path: &Path, value: &Value) -> Result<()> {
    let data = serde_json::to_vec_pretty(value).map_err(|error| {
        CalibrationError::OfficeGolden(format!(
            "could not serialize diagnostic artifact {}: {error}",
            path.display()
        ))
    })?;
    fs::write(path, data)?;
    Ok(())
}

fn write_png(path: &Path, width_px: u32, height_px: u32, rgba: &[u8]) -> Result<()> {
    image::save_buffer_with_format(
        path,
        rgba,
        width_px,
        height_px,
        image::ColorType::Rgba8,
        ImageFormat::Png,
    )
    .map_err(|error| {
        CalibrationError::OfficeGolden(format!("could not write {}: {error}", path.display()))
    })
}

#[cfg(test)]
mod tests {
    use lopdf::{Document, Object, Stream, dictionary};
    use ooxmlsdk_pdf::PdfFontAudit;

    use super::{
        LocalizedGraphicRegion, LocalizedGraphicsComparison, PdfBounds, PdfTextScope, PixelRect,
        RenderedPageImage, TEXT_MASK_PADDING_PT, TextCharacterContract, TextFontRunContract,
        TextLineContract, TextLineGeometry, TextWritingDirection, VisualTolerance,
        canonical_pdf_base_font_name, describe_text_mismatch, extracted_text_content_key,
        extracted_text_line_content_equivalent, extracted_text_line_content_key,
        font_assignment_character_bag, format_page_ranges,
        image_placement_matches_at_comparison_grid, legacy_symbol_ordered_text_equivalent,
        legacy_symbol_semantic_text, legacy_symbol_unordered_text_equivalent,
        localized_stencil_diff_metrics, localized_visual_diff_metrics, normalize_extracted_text,
        normalized_page_text_from_parts, parse_utc_datetime_in_reference_time_zone,
        pdf_style_colors_equivalent, reference_join_padding_equivalent, same_text_line,
        same_writing_axis, text_characters_share_line, text_edge_tolerance_pt,
        text_line_topology_differs, text_mask_x_spans_by_row, type0_base_font_matches_descendant,
        unmatched_image_requires_localized_comparison, unordered_extracted_text_content,
        validate_candidate_font_contract, visual_diff_metrics,
    };

    #[test]
    fn marked_lam_alef_transport_preserves_the_rest_of_the_page() {
        let canonical = "فضلا\u{0651} عن العلم";
        assert!(super::marked_lam_alef_transport_matches(
            "فض\u{0651}ال عن العلم",
            "فضل\u{0651}ا عن العلم",
        ));
        assert!(!super::marked_lam_alef_transport_matches(
            canonical,
            "فضلا عن العلم"
        ));
        assert!(!super::marked_lam_alef_transport_matches(
            canonical,
            "فضلا\u{0651} العلم عن"
        ));
    }

    #[test]
    fn text_mismatch_reports_first_page_context_and_bounded_character_delta() {
        let candidate = format!("{}abc", "x".repeat(500));
        let golden = format!("{}adc", "x".repeat(500));
        let diagnostic = describe_text_mismatch(&candidate, &golden, "abc", "adc");
        assert!(diagnostic.contains("first_ordered_difference_at=501"));
        assert!(diagnostic.contains("U+0062 'b' x1"));
        assert!(diagnostic.contains("U+0064 'd' x1"));
        assert!(diagnostic.len() < 500);
    }

    #[test]
    fn office_conversion_timestamp_uses_the_recorded_reference_time_zone() {
        assert_eq!(
            parse_utc_datetime_in_reference_time_zone(
                "2026-07-12T12:19:54.5613645Z",
                "China Standard Time",
                "zh-CN",
            )
            .unwrap(),
            ooxmlsdk_pdf::FieldUpdateDateTime {
                year: 2026,
                month: 7,
                day: 12,
                hour: 20,
                minute: 19,
                second: 54,
            }
        );
        assert_eq!(
            parse_utc_datetime_in_reference_time_zone(
                "2026-12-31T20:30:00Z",
                "China Standard Time",
                "zh-CN",
            )
            .unwrap(),
            ooxmlsdk_pdf::FieldUpdateDateTime {
                year: 2027,
                month: 1,
                day: 1,
                hour: 4,
                minute: 30,
                second: 0,
            }
        );
        assert_eq!(
            parse_utc_datetime_in_reference_time_zone(
                "2026-01-15T12:00:00Z",
                "Eastern Standard Time",
                "en-US",
            )
            .unwrap()
            .hour,
            7
        );
        assert_eq!(
            parse_utc_datetime_in_reference_time_zone(
                "2026-07-15T12:00:00Z",
                "Eastern Standard Time",
                "en-US",
            )
            .unwrap()
            .hour,
            8
        );
    }

    fn blank_pdf() -> Vec<u8> {
        let mut document = Document::with_version("1.7");
        let pages_id = document.new_object_id();
        let content_id = document.add_object(Stream::new(dictionary! {}, Vec::new()));
        let page_id = document.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 200.into(), 100.into()],
            "Contents" => content_id,
            "Resources" => dictionary! {},
        });
        document.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = document.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        document.trailer.set("Root", catalog_id);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();
        bytes
    }

    fn masked_image_summary(alpha: Option<[u8; 4]>) -> crate::PdfSummary {
        let mut document = Document::load_mem(&blank_pdf()).unwrap();
        let mut image = dictionary! {
            "Type" => "XObject", "Subtype" => "Image",
            "Width" => 2, "Height" => 2,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        };
        if let Some(alpha) = alpha {
            let mask = document.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => 2, "Height" => 2,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
                },
                alpha.to_vec(),
            ));
            image.set("SMask", mask);
        }
        let image = document.add_object(Stream::new(image, vec![0; 12]));
        let content = document.add_object(Stream::new(
            dictionary! {},
            b"q 20 0 0 20 10 10 cm /Im0 Do Q".to_vec(),
        ));
        let page_id = document.get_pages()[&1];
        let page = document
            .get_object_mut(page_id)
            .unwrap()
            .as_dict_mut()
            .unwrap();
        page.set("Contents", content);
        page.set(
            "Resources",
            dictionary! { "XObject" => dictionary! { "Im0" => image } },
        );
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();
        crate::PdfSummary::from_bytes_for_golden(&bytes, PdfTextScope::AllObjects).unwrap()
    }

    #[test]
    fn large_page_background_requires_identical_decoded_samples() {
        let background = |modified| {
            let mut document = Document::load_mem(&blank_pdf()).unwrap();
            let dimension = 513;
            let mut pixels = vec![96; dimension * dimension * 3];
            if modified {
                *pixels.last_mut().unwrap() = 95;
            }
            let mut image = Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image",
                    "Width" => dimension as i64, "Height" => dimension as i64,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
                },
                pixels,
            );
            image.compress().unwrap();
            let image = document.add_object(image);
            let content = document.add_object(Stream::new(
                dictionary! {},
                b"q 200 0 0 100 0 0 cm /Im0 Do Q".to_vec(),
            ));
            let page_id = document.get_pages()[&1];
            let page = document.get_dictionary_mut(page_id).unwrap();
            page.set("Contents", content);
            page.set(
                "Resources",
                dictionary! { "XObject" => dictionary! { "Im0" => image } },
            );
            let mut bytes = Vec::new();
            document.save_to(&mut bytes).unwrap();
            crate::PdfSummary::from_bytes_for_golden(&bytes, PdfTextScope::AllObjects).unwrap()
        };
        let reference = background(false);
        let matches = |candidate: &crate::PdfSummary| {
            super::exact_decoded_image_match(
                candidate,
                &reference,
                &candidate.images[0],
                &reference.images[0],
                PdfBounds {
                    left: 0.0,
                    bottom: 0.0,
                    right: 200.0,
                    top: 100.0,
                },
                200,
                100,
            )
        };
        assert!(matches(&background(false)));
        assert!(!matches(&background(true)));
    }

    #[test]
    fn fully_transparent_office_image_does_not_create_a_localized_graphics_region() {
        let transparent = masked_image_summary(Some([0; 4]));
        let visible = masked_image_summary(Some([0, 64, 128, 255]));
        let mut unknown = transparent.clone();
        unknown.raw_pages[0].xobjects[0].semantic_soft_mask_image = None;
        let page_bounds = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 200.0,
            top: 100.0,
        };
        let regions = |golden: &crate::PdfSummary| {
            super::localized_graphics_bounds(
                &masked_image_summary(None),
                golden,
                0,
                page_bounds,
                1333,
                667,
            )
            .unwrap()
        };
        assert!(regions(&transparent).is_empty());
        assert_eq!(regions(&visible).len(), 1);
        assert_eq!(regions(&unknown).len(), 1);
    }

    #[test]
    fn exact_image_identity_does_not_bypass_a_different_or_unknown_soft_mask() {
        let reference = masked_image_summary(Some([0, 64, 128, 255]));
        let different = masked_image_summary(Some([255, 128, 64, 0]));
        let opaque = masked_image_summary(None);
        let matches = |candidate: &crate::PdfSummary, golden: &crate::PdfSummary| {
            super::exact_decoded_image_match(
                candidate,
                golden,
                &candidate.images[0],
                &golden.images[0],
                PdfBounds {
                    left: 0.0,
                    bottom: 0.0,
                    right: 200.0,
                    top: 100.0,
                },
                1333,
                667,
            )
        };
        assert_eq!(
            reference.images[0].decoded_pixel_sha256,
            different.images[0].decoded_pixel_sha256
        );
        assert!(matches(&reference, &reference));
        assert!(matches(&opaque, &opaque));
        let opaque_mask = masked_image_summary(Some([255; 4]));
        assert!(matches(&opaque_mask, &opaque));
        assert!(matches(&opaque, &opaque_mask));
        assert!(!matches(&different, &reference));
        assert!(!matches(&opaque, &reference));
        assert!(!matches(&reference, &opaque));
        let mut unknown = reference.clone();
        for page in &mut unknown.raw_pages {
            for image in &mut page.xobjects {
                image.semantic_soft_mask_image = None;
            }
        }
        assert!(!matches(&unknown, &reference));
        let mut non_axis_aligned = reference.clone();
        non_axis_aligned.images[0].axis_aligned_orientation = None;
        assert!(!matches(&non_axis_aligned, &non_axis_aligned));
    }

    #[test]
    fn affine_image_identity_checks_samples_corners_and_visible_clipping() {
        fn summary(matrix: &str, clip: &str, alpha: [u8; 4]) -> crate::PdfSummary {
            let mut document = Document::load_mem(&blank_pdf()).unwrap();
            let mask = document.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
                },
                alpha.to_vec(),
            ));
            let image = document.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
                    "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "SMask" => mask,
                },
                vec![0; 12],
            ));
            let content = document.add_object(Stream::new(
                dictionary! {},
                format!("q {clip} {matrix} cm /Im0 Do Q").into_bytes(),
            ));
            let page_id = document.get_pages()[&1];
            let page = document
                .get_object_mut(page_id)
                .unwrap()
                .as_dict_mut()
                .unwrap();
            page.set("Contents", content);
            page.set(
                "Resources",
                dictionary! {"XObject" => dictionary! {"Im0" => image}},
            );
            let mut bytes = Vec::new();
            document.save_to(&mut bytes).unwrap();
            crate::PdfSummary::from_bytes_for_golden(&bytes, PdfTextScope::AllObjects).unwrap()
        }
        let original = summary("20 20 -20 20 50 50", "", [0, 64, 128, 255]);
        let matches = |candidate: &crate::PdfSummary| {
            super::exact_decoded_image_match(
                candidate,
                &original,
                &candidate.images[0],
                &original.images[0],
                PdfBounds {
                    left: 0.0,
                    bottom: 0.0,
                    right: 200.0,
                    top: 100.0,
                },
                1333,
                667,
            )
        };
        assert!(matches(&original));
        assert!(matches(&summary(
            "20 20 -20 20 50 50",
            "0 0 200 100 re W n",
            [0, 64, 128, 255]
        )));
        assert!(matches(&summary(
            "20 20 -20 20 50 50",
            "40 0 160 100 re W n",
            [0, 64, 128, 255]
        )));
        assert!(!matches(&summary(
            "20 20 -20 20 50 50",
            "50 0 150 100 re W n",
            [0, 64, 128, 255]
        )));
        assert!(!matches(&summary(
            "-20 20 -20 -20 70 70",
            "",
            [0, 64, 128, 255]
        )));
        assert!(!matches(&summary(
            "-20 -20 -20 20 70 70",
            "",
            [0, 64, 128, 255]
        )));
        assert!(!matches(&summary(
            "20 20 -20 20 51 50",
            "",
            [0, 64, 128, 255]
        )));
        assert!(!matches(&summary(
            "20 20 -20 20 50 50",
            "",
            [0, 64, 129, 255]
        )));
        assert!(matches(&summary(
            "20 20 20 -20 30 70",
            "",
            [128, 255, 0, 64]
        )));
        assert!(!matches(&summary(
            "20 20 20 -20 30 70",
            "",
            [0, 64, 128, 255]
        )));
        let mut unknown = original.clone();
        unknown.images[0].affine_geometry = None;
        assert!(!matches(&unknown));

        for degrees in [15.0_f64, 45.0, 80.0, 105.0, 135.0, 180.0, 225.0, 315.0] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            for shear in [0.0, 0.3] {
                for reflect in [-1.0, 1.0] {
                    let matrix = format!(
                        "{} {} {} {} 100 50",
                        20.0 * cos,
                        20.0 * sin,
                        reflect * 10.0 * (-sin + shear * cos),
                        reflect * 10.0 * (cos + shear * sin)
                    );
                    let reference = summary(&matrix, "", [0, 64, 128, 255]);
                    let different = summary(&matrix, "", [0, 64, 129, 255]);
                    let check = |c: &crate::PdfSummary| {
                        super::exact_decoded_image_match(
                            c,
                            &reference,
                            &c.images[0],
                            &reference.images[0],
                            PdfBounds {
                                left: 0.0,
                                bottom: 0.0,
                                right: 200.0,
                                top: 100.0,
                            },
                            1333,
                            667,
                        )
                    };
                    assert!(check(&reference), "{matrix}");
                    assert!(!check(&different), "different alpha, {matrix}");
                }
            }
        }
    }

    #[test]
    fn exact_image_identity_preserves_soft_mask_a16_precision() {
        let first = crate::pdf_extract::SemanticSoftMaskImage {
            alpha: vec![0, 43981, 65535],
            black_matte_rgb: vec![0; 9],
        };
        let mut different = first.clone();
        different.alpha[1] += 1;
        assert!(!super::semantic_soft_mask_samples_match(&first, &different));
        assert!(!super::vertically_flipped_semantic_soft_mask_samples_match(
            &first, &different, 3
        ));
    }

    #[test]
    fn exact_image_identity_requires_matching_orientation() {
        let image = crate::pdf_extract::ImageSummary {
            page_index: 0,
            page_image_index: 0,
            width: Some("2".into()),
            height: Some("2".into()),
            bounds: None,
            decoded_pixel_sha256: Some("original".into()),
            decoded_vertical_flip_sha256: Some("vertical".into()),
            axis_aligned_orientation: Some((1, 1)),
            affine_geometry: None,
        };
        assert!(super::decoded_image_samples_match(&image, &image));
        let mut changed = image.clone();
        changed.axis_aligned_orientation = Some((-1, 1));
        assert!(!super::decoded_image_samples_match(&changed, &image));
        changed.axis_aligned_orientation = None;
        assert!(!super::decoded_image_samples_match(&changed, &image));
        changed.axis_aligned_orientation = Some((1, -1));
        assert!(!super::decoded_image_samples_match(&changed, &image));
        changed.decoded_pixel_sha256 = Some("vertical".into());
        assert!(super::decoded_image_samples_match(&changed, &image));
    }

    #[test]
    fn off_page_paint_intent_without_pdf_fonts_is_not_a_font_integrity_error() {
        let audit = PdfFontAudit {
            text_portion_count: 1,
            painted_text_portion_count: 1,
            ..PdfFontAudit::default()
        };

        validate_candidate_font_contract(&blank_pdf(), &audit).unwrap();
    }

    #[test]
    fn type0_base_font_names_follow_cidfont_subtype_rules() {
        assert!(type0_base_font_matches_descendant(
            "NotoSansCJKjp-Regular-Identity-H",
            "NotoSansCJKjp-Regular",
            Some("CIDFontType0"),
            Some("Identity-H")
        ));
        assert!(type0_base_font_matches_descendant(
            "SimSun",
            "SimSun",
            Some("CIDFontType2"),
            Some("Identity-H")
        ));
        assert!(!type0_base_font_matches_descendant(
            "NotoSansCJKjp-Regular",
            "NotoSansCJKjp-Regular",
            Some("CIDFontType0"),
            Some("Identity-H")
        ));
        assert!(!type0_base_font_matches_descendant(
            "SimSun-Identity-H",
            "SimSun",
            Some("CIDFontType2"),
            Some("Identity-H")
        ));
    }

    #[test]
    fn extracted_text_normalization_ignores_pdf_object_spacing_around_punctuation() {
        assert_eq!(
            normalize_extracted_text("slideMaster .  Two shapes ( one )"),
            "slideMaster. Two shapes (one)"
        );
        assert_eq!(
            normalize_extracted_text("slideMaster. Two shapes (one)"),
            "slideMaster. Two shapes (one)"
        );
        assert_eq!(
            normalize_extracted_text("\u{f061}\u{f064}\u{f064}\u{f020}\u{f074}"),
            "\u{f061}\u{f064}\u{f064} \u{f074}"
        );
    }

    #[test]
    fn page_text_prefers_characters_over_overlapping_segments() {
        let pages = normalized_page_text_from_parts(
            1,
            [(0, "\u{f045}"), (0, "\u{f04a}"), (0, "\u{f049}")],
            [
                (0, "\u{f045}\u{f04a}"),
                (0, "\u{f045}\u{f04a}"),
                (0, "\u{f049}"),
            ],
        );

        assert_eq!(pages, ["\u{f045}\u{f04a}\u{f049}"]);
    }

    #[test]
    fn page_text_falls_back_to_segments_without_character_data() {
        let pages =
            normalized_page_text_from_parts(1, std::iter::empty(), [(0, "Hello"), (0, "world")]);

        assert_eq!(pages, ["Hello world"]);
    }

    #[test]
    fn text_content_key_ignores_pdf_whitespace_segmentation_but_not_content() {
        assert_eq!(
            extracted_text_content_key("professionally produced"),
            extracted_text_content_key("pro fessionally\nproduced")
        );
        assert_ne!(
            extracted_text_content_key("Page 1 of 1"),
            extracted_text_content_key("Page 1 of 2")
        );
        assert_ne!(
            extracted_text_content_key("End Date"),
            extracted_text_content_key("End Date ate")
        );
    }

    #[test]
    fn legacy_symbol_semantics_are_font_specific() {
        assert_eq!(
            legacy_symbol_semantic_text("\u{f0a3}", "symbol"),
            "\u{2264}"
        );
        assert_eq!(
            legacy_symbol_semantic_text("\u{f0a3}", "wingdings"),
            "\u{1f788}"
        );
        assert_eq!(
            legacy_symbol_semantic_text("\u{f0a3}", "wingdings2"),
            "\u{25a1}"
        );
        assert_eq!(
            legacy_symbol_semantic_text("\u{f0a3}", "calibri"),
            "\u{f0a3}"
        );
        assert_eq!(
            legacy_symbol_semantic_text("\u{f07f}\u{f081}", "symbol"),
            "\u{25a1}\u{25a1}"
        );
        assert_eq!(
            legacy_symbol_semantic_text("\u{f081}", "calibri"),
            "\u{f081}"
        );
        assert_eq!(
            legacy_symbol_semantic_text("\u{f04c}\u{f04d}\u{f04f}", "mtextra"),
            "\u{22ef}\u{22ee}\u{22f1}"
        );
        assert_eq!(
            legacy_symbol_semantic_text(
                "\u{f0e6}\u{f0e7}\u{f0e8}\u{f0f6}\u{f0f7}\u{f0f8}",
                "symbol"
            ),
            "\u{239b}\u{239c}\u{239d}\u{239e}\u{239f}\u{23a0}"
        );
    }

    #[test]
    fn poppler_symbol_equivalence_preserves_order_and_multiplicity() {
        assert!(legacy_symbol_ordered_text_equivalent(
            "A\u{1f878}B",
            "A\u{f0e7}B"
        ));
        assert!(legacy_symbol_unordered_text_equivalent(
            "\u{2208}\u{2209}\u{2282}\u{2283}\u{2284}\u{2286}\u{2287}",
            "\u{f0c9}\u{f0ca}\u{f0cb}\u{f0cc}\u{f0cd}\u{f0ce}\u{f0cf}"
        ));
        assert!(!legacy_symbol_ordered_text_equivalent(
            "A\u{1f878}B",
            "B\u{f0e7}A"
        ));
        assert!(!legacy_symbol_unordered_text_equivalent(
            "\u{1f878}\u{1f878}",
            "\u{f0e7}"
        ));
        assert!(!legacy_symbol_unordered_text_equivalent(
            "\u{2192}", "\u{f0e7}"
        ));
    }

    #[test]
    fn reference_join_padding_keeps_every_candidate_character_in_order() {
        assert!(reference_join_padding_equivalent(
            "A\u{202b}أ\u{202c} B",
            "A\u{202b}\u{200c}أ\u{202c}\nB"
        ));
        assert!(reference_join_padding_equivalent(
            "A\u{200c}B",
            "A\u{200c}\u{200c}B"
        ));
        for (candidate, golden) in [
            ("AأB", "A\u{200c}بB"),
            ("AأB", "B\u{200c}أA"),
            ("AأB", "A\u{200c}أأB"),
            ("A\u{200c}B", "AB"),
            ("A\u{200c}B", "AB\u{200c}"),
            ("AأB", "A\u{200d}أB"),
            ("AأB", "A\u{200f}أB"),
            ("Aأ]", "A\u{200c}أ["),
        ] {
            assert!(!reference_join_padding_equivalent(candidate, golden));
        }
    }

    #[test]
    fn independently_confirmed_rtl_text_tolerates_only_bidi_mirror_identity() {
        let candidate = "=defined)ةعقوتمةجيتن)11";
        let golden = "=defined)ةعقوتمةجيتن(11";
        assert_ne!(
            extracted_text_line_content_key(candidate, false, false),
            extracted_text_line_content_key(golden, false, false)
        );
        assert_eq!(
            extracted_text_line_content_key(candidate, true, false),
            extracted_text_line_content_key(golden, true, false)
        );
        assert_ne!(
            extracted_text_line_content_key("LTR ) text", true, false),
            extracted_text_line_content_key("LTR ( text", true, false)
        );
        assert_ne!(
            extracted_text_line_content_key("ن)", true, false),
            extracted_text_line_content_key("ن()", true, false)
        );
    }

    #[test]
    fn independently_confirmed_ordered_text_tolerates_only_known_pdfium_substitutions() {
        assert!(legacy_symbol_ordered_text_equivalent(
            "  [Type text]\n\nnext line  \n",
            "[Type text] next line"
        ));
        assert!(!legacy_symbol_ordered_text_equivalent(
            "[Type text[ next line",
            "[Type text] next line"
        ));
        assert!(!legacy_symbol_ordered_text_equivalent(
            "first second",
            "second first"
        ));
        assert!(!legacy_symbol_ordered_text_equivalent(
            "Comments...",
            "Comments…"
        ));
        assert_eq!(
            extracted_text_line_content_key("[Type text[", true, true),
            extracted_text_line_content_key("[Type text]", true, true)
        );
        assert_ne!(
            extracted_text_line_content_key("[Type text[", true, true),
            extracted_text_line_content_key("[Type texts]", true, true)
        );
        assert_ne!(
            extracted_text_line_content_key("Comments...", true, false),
            extracted_text_line_content_key("Comments…", true, false)
        );
        assert_eq!(
            extracted_text_line_content_key("Comments...", true, true),
            extracted_text_line_content_key("Comments…", true, true)
        );
        assert_ne!(
            extracted_text_line_content_key("Comments..", true, true),
            extracted_text_line_content_key("Comments…", true, true)
        );
        assert_ne!(
            extracted_text_line_content_key("５行目=110", true, false),
            extracted_text_line_content_key("５行目＝110", true, false)
        );
        assert_eq!(
            extracted_text_line_content_key("５行目=110", true, true),
            extracted_text_line_content_key("５行目＝110", true, true)
        );
        assert_ne!(
            extracted_text_line_content_key("５行目=110", true, true),
            extracted_text_line_content_key("５行目＝120", true, true)
        );
        assert_ne!(
            extracted_text_line_content_key("giving them fish“", false, false),
            extracted_text_line_content_key("giving them fish”", false, false)
        );
        assert_eq!(
            extracted_text_line_content_key("giving them fish“", false, true),
            extracted_text_line_content_key("giving them fish”", false, true)
        );
    }

    #[test]
    fn independently_confirmed_ordered_text_allows_pdfium_overlap_interleaving_within_one_line() {
        let candidate = "abcdefghijklmnopqrstuvwxyzabcd2e0f2g0h/i1jk2lm/2n4";
        let golden = "abcdefghijklmnopqrstuvwxyzabcd2e0f2g0h/i1jk2l/m2n4";
        assert!(!extracted_text_line_content_equivalent(
            candidate, golden, false, false
        ));
        assert!(extracted_text_line_content_equivalent(
            candidate, golden, false, true
        ));
        assert!(!extracted_text_line_content_equivalent(
            candidate,
            &golden[1..],
            false,
            true
        ));
    }

    #[test]
    fn font_assignment_bag_ignores_overlap_interleaving_after_poppler_confirmation() {
        let runs = |parts: &[(&str, &str)]| {
            parts
                .iter()
                .map(|(font_name, text)| TextFontRunContract {
                    font_name: (*font_name).to_string(),
                    text: (*text).to_string(),
                })
                .collect::<Vec<_>>()
        };
        let candidate = runs(&[("times", "Spa"), ("arialbolditalic", "n"), ("times", "ce")]);
        let golden = runs(&[("times", "Sp"), ("arialbolditalic", "n"), ("times", "ace")]);

        assert_eq!(
            font_assignment_character_bag(&candidate, false, true),
            font_assignment_character_bag(&golden, false, true)
        );
    }

    #[test]
    fn font_assignment_resolves_overlapping_baselines_and_rejects_swapped_faces() {
        use super::{
            OfficeGoldenDiagnosticKind, assert_text_contract, assert_text_font_assignment_contract,
        };
        use crate::{PdfSummary, pdf_extract::TextCharSummary};

        let pdf = blank_pdf();
        let character = |x: f32, y: f32, font: &str| TextCharSummary {
            page_index: 0,
            text: "i".to_owned(),
            font_name: font.to_owned(),
            bounds: format!("[{x} {} {} {}]", y - 2., x + 3., y + 10.),
            ink_bounds: format!("[{x} {y} {} {}]", x + 2., y + 8.),
            font_metric_bounds: None,
            origin_x: x.to_string(),
            origin_y: y.to_string(),
            angle_degrees: "0".to_owned(),
        };
        let mut golden = PdfSummary::from_bytes_for_golden(&pdf, PdfTextScope::AllObjects).unwrap();
        golden.text_chars = vec![
            character(20., 40., "Calibri"),
            character(20.125, 39.6, "Calibri-Bold"),
        ];
        let mut candidate = golden.clone();
        candidate.text_chars[0] = character(20.25, 40., "Calibri");

        let compare = |candidate: &PdfSummary| {
            let contract =
                assert_text_contract("overlapping-fonts", candidate, &golden, &pdf, &pdf).unwrap();
            assert_eq!(contract.candidate_lines[0].len(), 1);
            assert_ne!(
                contract.candidate_lines[0][0].font_runs,
                contract.golden_lines[0][0].font_runs
            );
            assert_text_font_assignment_contract("overlapping-fonts", candidate, &golden, &contract)
        };
        compare(&candidate).unwrap();

        candidate.text_chars = vec![
            character(20., 40., "Calibri-Bold"),
            character(20.125, 39.6, "Calibri"),
        ];
        let failure = compare(&candidate).unwrap_err();
        assert_eq!(
            failure.diagnostic_kind,
            OfficeGoldenDiagnosticKind::FontAssignment
        );
    }

    #[test]
    fn independent_ordered_text_confirmation_does_not_relax_line_topology() {
        let line = |text: &str| TextLineContract {
            text: text.to_string(),
            font_runs: Vec::new(),
            bounds: PdfBounds {
                left: 0.0,
                bottom: 0.0,
                right: 0.0,
                top: 0.0,
            },
            ink_bounds: PdfBounds {
                left: 0.0,
                bottom: 0.0,
                right: 0.0,
                top: 0.0,
            },
            origin_x: 0.0,
            origin_y: 0.0,
            writing_direction: TextWritingDirection::from_degrees(0.0),
        };
        let candidate = [line("[Type text]"), line("next line")];
        let golden = [line("[Type text] next line")];

        assert!(legacy_symbol_ordered_text_equivalent(
            "[Type text]\nnext line",
            "[Type text] next line"
        ));
        assert!(text_line_topology_differs(&candidate, &golden, true, true));
    }

    #[test]
    fn base_font_name_ignores_foundry_syntax_but_preserves_style() {
        assert_eq!(canonical_pdf_base_font_name("宋体"), "simsun");
        for different in ["NSimSun", "Arial", "SimSun,Bold", "SimSun,Italic", "新宋体"] {
            assert_ne!(
                canonical_pdf_base_font_name("宋体"),
                canonical_pdf_base_font_name(different)
            );
        }
        assert_eq!(canonical_pdf_base_font_name("ArialMT"), "arial");
        assert_eq!(canonical_pdf_base_font_name("Arial"), "arial");
        assert_eq!(canonical_pdf_base_font_name("Arial-BoldMT"), "arialbold");
        assert_eq!(canonical_pdf_base_font_name("Arial,Bold"), "arialbold");
        assert_eq!(canonical_pdf_base_font_name("OpenSans-Regular"), "opensans");
        assert_eq!(canonical_pdf_base_font_name("OpenSans"), "opensans");
        assert_eq!(canonical_pdf_base_font_name("TimesNewRoman"), "times");
        assert_eq!(
            canonical_pdf_base_font_name("TimesNewRomanPS-BoldMT"),
            "timesbold"
        );
        assert_eq!(
            canonical_pdf_base_font_name("TimesNewRomanPS-ItalicMT"),
            "timesitalic"
        );
        assert_eq!(
            canonical_pdf_base_font_name("Aptos Narrow,Italic"),
            "aptosnarrowitalic"
        );
        assert_ne!(
            canonical_pdf_base_font_name("Arial-BoldMT"),
            canonical_pdf_base_font_name("ArialMT")
        );
    }

    #[test]
    fn style_color_allows_one_rgb_quantization_step_but_keeps_alpha_exact() {
        let color = |value: &str| Some(value.to_string());
        assert!(pdf_style_colors_equivalent(
            &color("#b4c6e7@ff"),
            &color("#b4c7e7@ff")
        ));
        assert!(!pdf_style_colors_equivalent(
            &color("#b4c5e7@ff"),
            &color("#b4c7e7@ff")
        ));
        assert!(!pdf_style_colors_equivalent(
            &color("#b4c6e7@fe"),
            &color("#b4c7e7@ff")
        ));
    }

    #[test]
    fn unordered_text_content_ignores_pdf_object_order_but_preserves_multiplicity() {
        assert_eq!(
            unordered_extracted_text_content("header body footer"),
            unordered_extracted_text_content("body footer header")
        );
        assert_ne!(
            unordered_extracted_text_content("header body footer"),
            unordered_extracted_text_content("header body body footer")
        );
    }

    #[test]
    fn page_range_summary_coalesces_consecutive_failures() {
        assert_eq!(format_page_ranges(&[]), "none");
        assert_eq!(format_page_ranges(&[0]), "0");
        assert_eq!(format_page_ranges(&[0, 1, 2, 4, 7, 8]), "0-2,4,7-8");
    }

    #[test]
    fn text_edge_tolerance_represents_seven_fixed_raster_samples() {
        let a4 = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 595.32,
            top: 841.92,
        };
        let widescreen_slide = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 960.0,
            top: 540.0,
        };
        let narrow_custom_page = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 250.0,
            top: 500.0,
        };

        assert!((text_edge_tolerance_pt(a4) - 3.13).abs() < 0.01);
        assert!((text_edge_tolerance_pt(widescreen_slide) - 5.04).abs() < 0.01);
        assert_eq!(text_edge_tolerance_pt(narrow_custom_page), 2.5);
    }

    #[test]
    fn text_geometry_compares_ink_without_relaxing_placement_or_size() {
        use super::{OfficeGoldenDiagnosticKind, assert_text_contract};
        use crate::PdfSummary;

        let pdf = blank_pdf();
        let mut golden = PdfSummary::from_bytes_for_golden(&pdf, PdfTextScope::AllObjects).unwrap();
        golden.text_chars.push(crate::pdf_extract::TextCharSummary {
            page_index: 0,
            text: "å".to_owned(),
            font_name: "Georgia".to_owned(),
            // The embedded outline ends at x=25; a bad /Widths entry
            // extends only the loose font box to x=31.
            bounds: "[20 18 31 31]".to_owned(),
            ink_bounds: "[20.4 20 25 29]".to_owned(),
            font_metric_bounds: None,
            origin_x: "20".to_owned(),
            origin_y: "20".to_owned(),
            angle_degrees: "0".to_owned(),
        });
        let mut candidate = golden.clone();
        candidate.text_chars[0].bounds = "[20 18 25.5 31]".to_owned();
        let compare = |candidate: &PdfSummary| {
            assert_text_contract("ink-control", candidate, &golden, &pdf, &pdf)
        };
        let contract = compare(&candidate).expect("identical painted glyphs must match");
        // Raster masks still include the complete original font boxes.
        assert_eq!(contract.masks[0][0].right, 31.0);

        for (ink, origin_x, origin_y, kind) in [
            (
                "[25.4 20 30 29]",
                "25",
                "20",
                OfficeGoldenDiagnosticKind::TextHorizontalBounds,
            ),
            (
                "[20.4 20 30 29]",
                "20",
                "20",
                OfficeGoldenDiagnosticKind::TextHorizontalBounds,
            ),
            (
                "[20.4 25 25 34]",
                "20",
                "25",
                OfficeGoldenDiagnosticKind::TextBaseline,
            ),
        ] {
            let mut changed = candidate.clone();
            let character = &mut changed.text_chars[0];
            character.ink_bounds = ink.to_owned();
            character.origin_x = origin_x.to_owned();
            character.origin_y = origin_y.to_owned();
            let failure = compare(&changed).err().expect("visible changes must fail");
            assert_eq!(failure.diagnostic_kind, kind);
        }
    }

    #[test]
    fn text_lines_use_baseline_identity_instead_of_overlapping_extents() {
        assert!(same_text_line(100.0, 100.2));
        assert!(!same_text_line(100.0, 100.3));
    }

    #[test]
    fn text_lines_follow_the_extracted_writing_axis_at_content_crossings() {
        let character = |text: &str, bounds: PdfBounds, origin_x, origin_y, angle_degrees| {
            TextCharacterContract {
                text: text.to_owned(),
                font_name: "arial".to_owned(),
                bounds,
                ink_bounds: bounds,
                origin_x,
                origin_y,
                writing_direction: TextWritingDirection::from_degrees(angle_degrees),
            }
        };
        let vertical_y = character(
            "y",
            PdfBounds {
                left: 84.9,
                bottom: 684.0,
                right: 97.6,
                top: 693.0,
            },
            87.3,
            686.7,
            270.0,
        );
        let vertical_next = character(
            "z",
            PdfBounds {
                left: 84.9,
                bottom: 674.0,
                right: 97.6,
                top: 683.0,
            },
            87.4,
            676.7,
            270.0,
        );
        let horizontal_endnote = character(
            "i",
            PdfBounds {
                left: 164.0,
                bottom: 685.5,
                right: 169.0,
                top: 691.0,
            },
            164.0,
            687.2,
            0.0,
        );

        assert!(same_writing_axis(
            vertical_y.writing_direction,
            TextWritingDirection::from_degrees(90.0)
        ));
        assert!(text_characters_share_line(
            &vertical_y,
            &vertical_next,
            TextLineGeometry::Pdfium
        ));
        assert!(text_characters_share_line(
            &vertical_y,
            &vertical_next,
            TextLineGeometry::EmbeddedFont
        ));
        assert!(!text_characters_share_line(
            &vertical_y,
            &horizontal_endnote,
            TextLineGeometry::Pdfium
        ));
        assert!(!text_characters_share_line(
            &vertical_y,
            &horizontal_endnote,
            TextLineGeometry::EmbeddedFont
        ));
    }

    #[test]
    fn row_text_mask_spans_preserve_pixel_center_membership() {
        let width = 37u32;
        let height = 53u32;
        let page = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 612.0,
            top: 792.0,
        };
        let masks = [
            PdfBounds {
                left: 72.25,
                bottom: 700.5,
                right: 210.75,
                top: 724.25,
            },
            PdfBounds {
                left: 180.0,
                bottom: 699.0,
                right: 420.0,
                top: 716.0,
            },
            PdfBounds {
                left: 90.0,
                bottom: 95.0,
                right: 540.0,
                top: 114.0,
            },
        ];
        let rows = text_mask_x_spans_by_row(width, height, page, &masks);

        for (pixel_y, spans) in rows.iter().enumerate().take(height as usize) {
            let y = page.top - (pixel_y as f32 + 0.5) / height as f32 * (page.top - page.bottom);
            for pixel_x in 0..width as usize {
                let x =
                    page.left + (pixel_x as f32 + 0.5) / width as f32 * (page.right - page.left);
                let expected = masks.iter().any(|mask| {
                    x >= mask.left - TEXT_MASK_PADDING_PT
                        && x <= mask.right + TEXT_MASK_PADDING_PT
                        && y >= mask.bottom - TEXT_MASK_PADDING_PT
                        && y <= mask.top + TEXT_MASK_PADDING_PT
                });
                let actual = spans
                    .iter()
                    .any(|span| pixel_x as u32 >= span.start && (pixel_x as u32) < span.end);
                assert_eq!(actual, expected, "pixel ({pixel_x}, {pixel_y})");
            }
        }
    }

    fn white_page(width: u32, height: u32) -> RenderedPageImage {
        let mut rgba = vec![255; width as usize * height as usize * 4];
        for alpha in rgba.iter_mut().skip(3).step_by(4) {
            *alpha = 255;
        }
        RenderedPageImage {
            page_index: 0,
            width_px: width,
            height_px: height,
            page_width_pt: width as f32,
            page_height_pt: height as f32,
            rgba_crc32: String::new(),
            rgba,
        }
    }

    fn fill_black(image: &mut RenderedPageImage, left: u32, top: u32, width: u32, height: u32) {
        fill_rgb(image, left, top, width, height, [0, 0, 0]);
    }

    fn fill_rgb(
        image: &mut RenderedPageImage,
        left: u32,
        top: u32,
        width: u32,
        height: u32,
        rgb: [u8; 3],
    ) {
        for y in top..top + height {
            for x in left..left + width {
                let offset = ((y * image.width_px + x) * 4) as usize;
                image.rgba[offset..offset + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
    }

    #[test]
    fn visual_diff_counts_equal_runs_and_compares_rgb_between_masks() {
        let mut candidate = white_page(13, 2);
        let mut golden = white_page(13, 3);
        let page = PdfBounds {
            left: 0.0,
            right: 13.0,
            bottom: 0.0,
            top: 3.0,
        };
        // Including the one-point padding, the masks cover [1, 4) and [7, 11).
        let masks = [
            PdfBounds {
                left: 8.0,
                right: 10.0,
                ..page
            },
            PdfBounds {
                left: 2.0,
                right: 3.0,
                ..page
            },
        ];
        fill_black(&mut golden, 0, 2, 13, 1);
        fill_black(&mut candidate, 1, 1, 3, 1);
        fill_black(&mut candidate, 7, 1, 4, 1);
        fill_rgb(&mut candidate, 0, 1, 1, 1, [239, 254, 255]);
        fill_rgb(&mut candidate, 4, 1, 1, 1, [238, 253, 254]);
        fill_rgb(&mut candidate, 12, 1, 1, 1, [233, 235, 236]);
        candidate.rgba[(13 + 6) * 4 + 3] = 0;

        let metrics = visual_diff_metrics(&candidate, &golden, 16, &masks, &[], page).unwrap();
        assert_eq!(metrics.page_pixels, 26);
        assert_eq!(metrics.masked_pixels, 14);
        assert_eq!(metrics.total_pixels, 12);
        assert_eq!(metrics.significant_pixels, 2);
        assert_eq!(metrics.significant_pixel_fraction, 2.0 / 12.0);
        assert_eq!(metrics.mean_absolute_channel_delta, 98.0 / 36.0);
        assert_eq!(metrics.max_channel_delta, 22);
    }

    #[test]
    fn localized_pixels_accept_global_phase_but_reject_missing_or_displaced_layers() {
        let width = 100;
        let height = 100;
        let mut golden = white_page(width, height);
        let mut one_pixel_shift = white_page(width, height);
        let mut missing_gray = white_page(width, height);
        let mut displaced = white_page(width, height);
        fill_rgb(&mut golden, 40, 40, 20, 20, [217, 217, 217]);
        fill_black(&mut golden, 40, 40, 5, 20);
        fill_rgb(&mut one_pixel_shift, 41, 40, 20, 20, [217, 217, 217]);
        fill_black(&mut one_pixel_shift, 41, 40, 5, 20);
        fill_black(&mut missing_gray, 40, 40, 5, 20);
        fill_rgb(&mut displaced, 44, 40, 20, 20, [217, 217, 217]);
        fill_black(&mut displaced, 44, 40, 5, 20);
        let rect = PixelRect {
            left: 35,
            top: 35,
            width: 35,
            height: 30,
        };
        let compare = |candidate| {
            localized_visual_diff_metrics(
                candidate,
                &golden,
                rect,
                VisualTolerance::OFFICE_FIXED_OUTPUT.significant_channel_delta,
                height,
            )
        };

        assert_eq!(compare(&one_pixel_shift).significant_pixel_fraction, 0.0);
        assert!(
            compare(&missing_gray).significant_pixel_fraction
                > VisualTolerance::OFFICE_FIXED_OUTPUT.max_significant_pixel_fraction
        );
        assert!(
            compare(&displaced).significant_pixel_fraction
                > VisualTolerance::OFFICE_FIXED_OUTPUT.max_significant_pixel_fraction
        );
    }

    #[test]
    fn localized_pixels_keep_broad_low_contrast_errors_observable() {
        let width = 100;
        let height = 100;
        let rect = PixelRect {
            left: 34,
            top: 34,
            width: 32,
            height: 32,
        };
        let mut golden = white_page(width, height);
        let mut one_step = white_page(width, height);
        let mut four_steps = white_page(width, height);
        fill_rgb(&mut golden, 34, 34, 32, 32, [120, 100, 80]);
        fill_rgb(&mut one_step, 34, 34, 32, 32, [121, 101, 81]);
        fill_rgb(&mut four_steps, 34, 34, 32, 32, [124, 104, 84]);
        let compare = |candidate| {
            localized_visual_diff_metrics(
                candidate,
                &golden,
                rect,
                VisualTolerance::OFFICE_FIXED_OUTPUT.significant_channel_delta,
                height,
            )
        };

        let one_step = compare(&one_step);
        let four_steps = compare(&four_steps);
        assert_eq!(one_step.significant_pixel_fraction, 0.0, "{one_step:?}");
        assert!(
            one_step.mean_absolute_channel_delta
                <= VisualTolerance::OFFICE_FIXED_OUTPUT.max_mean_absolute_channel_delta,
            "{one_step:?}"
        );
        assert_eq!(four_steps.significant_pixel_fraction, 0.0, "{four_steps:?}");
        assert!(
            four_steps.mean_absolute_channel_delta
                > VisualTolerance::OFFICE_FIXED_OUTPUT.max_mean_absolute_channel_delta,
            "{four_steps:?}"
        );
    }

    #[test]
    fn localized_pixels_do_not_amplify_sparse_low_contrast_edges() {
        let width = 100;
        let height = 100;
        let rect = PixelRect {
            left: 34,
            top: 34,
            width: 32,
            height: 32,
        };
        let candidate = white_page(width, height);
        let mut golden = white_page(width, height);
        // One resolved 4x4 block differs by less than the significant-channel
        // threshold. It is a sparse edge phase, not a broad low-contrast
        // change across the localized image bounds.
        fill_rgb(&mut golden, 46, 46, 4, 4, [243, 243, 243]);
        let metrics = localized_visual_diff_metrics(
            &candidate,
            &golden,
            rect,
            VisualTolerance::OFFICE_FIXED_OUTPUT.significant_channel_delta,
            height,
        );

        assert_eq!(metrics.significant_pixel_fraction, 0.0, "{metrics:?}");
        assert!(
            metrics.mean_absolute_channel_delta
                <= VisualTolerance::OFFICE_FIXED_OUTPUT.max_mean_absolute_channel_delta,
            "{metrics:?}"
        );
    }

    fn pixel_region(bounds: PdfBounds) -> LocalizedGraphicRegion {
        LocalizedGraphicRegion {
            bounds,
            comparison: LocalizedGraphicsComparison::Pixels,
        }
    }

    #[test]
    fn localized_solid_soft_mask_accepts_edge_phase_but_rejects_missing_core() {
        let width = 100;
        let height = 100;
        let mut golden = white_page(width, height);
        let mut shifted = white_page(width, height);
        let missing = white_page(width, height);
        fill_black(&mut golden, 40, 40, 20, 20);
        fill_black(&mut shifted, 41, 40, 20, 20);
        let rect = PixelRect {
            left: 35,
            top: 35,
            width: 30,
            height: 30,
        };
        let compare = |candidate| {
            localized_stencil_diff_metrics(
                candidate,
                &golden,
                rect,
                [0, 0, 0],
                VisualTolerance::OFFICE_FIXED_OUTPUT.significant_channel_delta,
                height,
                1,
            )
        };

        assert_eq!(compare(&shifted).significant_pixel_fraction, 0.0);
        assert!(
            compare(&missing).significant_pixel_fraction
                > VisualTolerance::OFFICE_FIXED_OUTPUT.max_significant_pixel_fraction
        );
    }

    #[test]
    fn unmatched_large_images_keep_a_localized_visible_output_contract() {
        let page = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 1_000.0,
            top: 1_000.0,
        };
        let fifteen_percent_of_page = PdfBounds {
            left: 100.0,
            bottom: 100.0,
            right: 600.0,
            top: 400.0,
        };
        let empty = PdfBounds {
            left: 100.0,
            bottom: 100.0,
            right: 100.0,
            top: 400.0,
        };

        assert!(unmatched_image_requires_localized_comparison(
            page,
            fifteen_percent_of_page,
        ));
        assert!(!unmatched_image_requires_localized_comparison(page, empty));
    }

    #[test]
    fn localized_graphics_reject_missing_patch_hidden_by_page_average() {
        let width = 1_333;
        let height = 1_885;
        let candidate = white_page(width, height);
        let mut golden = white_page(width, height);
        fill_black(&mut golden, 100, 100, 120, 120);
        let page = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: width as f32,
            top: height as f32,
        };
        let graphic = PdfBounds {
            left: 100.0,
            bottom: height as f32 - 220.0,
            right: 220.0,
            top: height as f32 - 100.0,
        };
        let tolerance = VisualTolerance::OFFICE_FIXED_OUTPUT;
        let metrics = visual_diff_metrics(
            &candidate,
            &golden,
            tolerance.significant_channel_delta,
            &[],
            &[pixel_region(graphic)],
            page,
        )
        .unwrap();

        assert!(
            metrics.significant_pixel_fraction <= tolerance.max_significant_pixel_fraction,
            "the legacy page fraction should demonstrate the leak: {metrics:?}"
        );
        assert!(
            metrics.mean_absolute_channel_delta <= tolerance.max_mean_absolute_channel_delta,
            "the legacy page mean should demonstrate the leak: {metrics:?}"
        );
        assert!(
            metrics.max_localized_graphics_significant_pixel_fraction > 0.98,
            "{metrics:?}"
        );
        assert!(
            metrics.max_localized_graphics_mean_absolute_channel_delta > 250.0,
            "{metrics:?}"
        );
    }

    #[test]
    fn localized_graphics_accept_one_raster_pixel_phase_but_reject_larger_displacement() {
        let width = 100;
        let height = 100;
        let mut golden = white_page(width, height);
        let mut one_pixel_shift = white_page(width, height);
        let mut four_pixel_shift = white_page(width, height);
        fill_black(&mut golden, 40, 40, 20, 20);
        fill_black(&mut one_pixel_shift, 41, 40, 20, 20);
        fill_black(&mut four_pixel_shift, 44, 40, 20, 20);
        let rect = PixelRect {
            left: 40,
            top: 40,
            width: 20,
            height: 20,
        };
        let significant_channel_delta =
            VisualTolerance::OFFICE_FIXED_OUTPUT.significant_channel_delta;

        let aligned = localized_visual_diff_metrics(
            &one_pixel_shift,
            &golden,
            rect,
            significant_channel_delta,
            height,
        );
        let displaced = localized_visual_diff_metrics(
            &four_pixel_shift,
            &golden,
            rect,
            significant_channel_delta,
            height,
        );

        assert_eq!(aligned.significant_pixel_fraction, 0.0, "{aligned:?}");
        assert!(
            displaced.significant_pixel_fraction
                > VisualTolerance::OFFICE_FIXED_OUTPUT.max_significant_pixel_fraction,
            "{displaced:?}"
        );
    }

    #[test]
    fn exact_image_identity_uses_the_fixed_comparison_grid_for_placement() {
        let page = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: 595.32,
            top: 841.92,
        };
        assert!(image_placement_matches_at_comparison_grid(
            Some("[95.15 747.20 115.15 767.20]"),
            Some("[95.15 747.22 115.15 767.22]"),
            page,
            1_333,
            1_885,
        ));
        assert!(!image_placement_matches_at_comparison_grid(
            Some("[72.00 708.75 83.25 720.00]"),
            Some("[72.00 706.55 83.30 717.85]"),
            page,
            1_333,
            1_885,
        ));
    }

    #[test]
    fn localized_graphics_do_not_reassign_verified_text_differences() {
        let width = 200;
        let height = 200;
        let mut candidate = white_page(width, height);
        let mut golden = white_page(width, height);
        fill_rgb(&mut candidate, 20, 40, 160, 80, [242, 125, 43]);
        fill_rgb(&mut golden, 20, 40, 160, 80, [242, 125, 43]);
        fill_rgb(&mut candidate, 40, 60, 40, 30, [255, 255, 255]);
        fill_rgb(&mut golden, 40, 60, 40, 30, [190, 190, 190]);
        let page = PdfBounds {
            left: 0.0,
            bottom: 0.0,
            right: width as f32,
            top: height as f32,
        };
        let graphic = PdfBounds {
            left: 40.0,
            bottom: 110.0,
            right: 80.0,
            top: 140.0,
        };
        let metrics = visual_diff_metrics(
            &candidate,
            &golden,
            VisualTolerance::OFFICE_FIXED_OUTPUT.significant_channel_delta,
            &[graphic],
            &[pixel_region(graphic)],
            page,
        )
        .unwrap();

        assert_eq!(metrics.significant_pixels, 0);
        assert!(metrics.masked_pixels > 0);
        assert_eq!(
            metrics.max_localized_graphics_significant_pixel_fraction, 0.0,
            "the localized background comparison must not reassign a verified text difference: {metrics:?}"
        );
        assert_eq!(
            metrics.max_localized_graphics_mean_absolute_channel_delta, 0.0,
            "{metrics:?}"
        );
    }
}

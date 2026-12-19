use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use ooxmlsdk_pdf::{
    FieldUpdateDateTime, PdfAttachment, PdfAttachmentAssociation, PdfDateTime, PdfDocumentKind,
    PdfFormSubmitFormat, PdfImageOptimizationPolicy, PdfLinkDefaultAction, PdfOptimizeFor,
    PdfOptions, PdfPageLayout, PdfStandard, PdfViewerMagnification, PdfViewerPageMode,
    resolve_pdf_options,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::office_golden::compare_office_golden_detailed_with_prevalidated_options;
use crate::{OfficeGoldenCase, VisualTolerance};

mod recovery;
pub use recovery::import_reference_recoveries;

pub const CAMPAIGN_SCHEMA_VERSION: u32 = 2;
pub const CONVERSION_SCHEMA_VERSION: u32 = 4;
pub const CAMPAIGN_ID: &str = "office-ooxml-pdf-options-v2";
const BINARY_CAMPAIGN_ID: &str = "office-binary-pdf-options-v2";
pub const ASSIGNMENT_ALGORITHM: &str = "sha256-balanced-marginals-v1";
pub const CAMPAIGN_SEED: &str = "ooxmlsdk-office-pdf-environments-2026-09-11-v2";
pub const EXPECTED_ASSIGNMENT_COUNT: usize = 5_370;
pub const PILOT_PER_FAMILY: usize = 100;
pub const PILOT_ASSIGNMENT_COUNT: usize = 300;

const AUDIT_WORKER_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeSourceFormat {
    OpenXml,
    Binary,
}

impl OfficeSourceFormat {
    pub const fn directory(self) -> &'static str {
        match self {
            Self::OpenXml => "corpus_pdf_conv",
            Self::Binary => "corpus_legacy_pdf_conv",
        }
    }

    const fn campaign_id(self) -> &'static str {
        match self {
            Self::OpenXml => CAMPAIGN_ID,
            Self::Binary => BINARY_CAMPAIGN_ID,
        }
    }

    pub(crate) fn from_extension(extension: &str) -> Self {
        match extension {
            "doc" | "dot" | "xls" | "xlt" | "ppt" | "pps" | "pot" => Self::Binary,
            _ => Self::OpenXml,
        }
    }

    pub(crate) fn from_path(path: &Path) -> Self {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        Self::from_extension(&extension.to_ascii_lowercase())
    }

    fn from_assignments(assignments: &[CampaignAssignment]) -> Result<Self, String> {
        match assignments
            .first()
            .map(|assignment| assignment.campaign_id.as_str())
        {
            Some(CAMPAIGN_ID) => Ok(Self::OpenXml),
            Some(BINARY_CAMPAIGN_ID) => Ok(Self::Binary),
            Some(id) => Err(format!("unknown Office PDF campaign {id}")),
            None => Err("Office PDF campaign has no assignments".into()),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OfficeFamily {
    Word,
    Excel,
    PowerPoint,
}

impl OfficeFamily {
    pub const ALL: [Self; 3] = [Self::Word, Self::Excel, Self::PowerPoint];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Excel => "excel",
            Self::PowerPoint => "powerpoint",
        }
    }

    pub const fn document_kind(self) -> PdfDocumentKind {
        match self {
            Self::Word => PdfDocumentKind::Docx,
            Self::Excel => PdfDocumentKind::Xlsx,
            Self::PowerPoint => PdfDocumentKind::Pptx,
        }
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.to_ascii_lowercase().as_str() {
            "doc" | "dot" | "docx" | "docm" | "dotx" | "dotm" => Some(Self::Word),
            "xls" | "xlt" | "xlsx" | "xlsm" | "xltx" | "xltm" => Some(Self::Excel),
            "ppt" | "pps" | "pot" | "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" => {
                Some(Self::PowerPoint)
            }
            _ => None,
        }
    }
}

impl std::fmt::Display for OfficeFamily {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignPdfStandard {
    Pdf14,
    Pdf15,
    Pdf16,
    Pdf17,
    Pdf20,
    PdfA3a,
    PdfUa1,
}

impl CampaignPdfStandard {
    fn into_pdf(self) -> PdfStandard {
        match self {
            Self::Pdf14 => PdfStandard::Pdf14,
            Self::Pdf15 => PdfStandard::Pdf15,
            Self::Pdf16 => PdfStandard::Pdf16,
            Self::Pdf17 => PdfStandard::Pdf17,
            Self::Pdf20 => PdfStandard::Pdf20,
            Self::PdfA3a => PdfStandard::PdfA3a,
            Self::PdfUa1 => PdfStandard::PdfUa1,
        }
    }

    fn from_pdf(value: PdfStandard) -> Result<Self, String> {
        match value {
            PdfStandard::Pdf14 => Ok(Self::Pdf14),
            PdfStandard::Pdf15 => Ok(Self::Pdf15),
            PdfStandard::Pdf16 => Ok(Self::Pdf16),
            PdfStandard::Pdf17 => Ok(Self::Pdf17),
            PdfStandard::Pdf20 => Ok(Self::Pdf20),
            PdfStandard::PdfA3a => Ok(Self::PdfA3a),
            PdfStandard::PdfUa1 => Ok(Self::PdfUa1),
            other => Err(format!(
                "campaign model cannot encode effective standard {other:?}"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignLinkAction {
    Uri,
    RemoveExternalLinks,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignViewerPageMode {
    Default,
    UseOutlines,
    UseThumbs,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignPageLayout {
    Default,
    SinglePage,
    Continuous,
    ContinuousFacing,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CampaignMagnification {
    Default,
    FitInWindow,
    FitWidth,
    FitVisible,
    Zoom125,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignFieldUpdate {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub time_zone: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub utc_offset_hour: i8,
    pub utc_offset_minute: u8,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignImageOptions {
    pub use_lossless_compression: bool,
    pub jpeg_quality: Option<u8>,
    pub reduce_resolution: bool,
    pub max_resolution_dpi: Option<u32>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignViewerOptions {
    pub page_mode: CampaignViewerPageMode,
    pub page_layout: CampaignPageLayout,
    pub magnification: CampaignMagnification,
    pub initial_page: u32,
    pub hide_toolbar: bool,
    pub hide_menubar: bool,
    pub hide_window_controls: bool,
    pub fit_window: bool,
    pub center_window: bool,
    pub display_document_title: bool,
    pub full_screen: bool,
    pub first_page_left: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignMetadataOptions {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    pub creation_date: Option<CampaignDateTime>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignPdfOptions {
    pub standards: Vec<CampaignPdfStandard>,
    pub compress_content_streams: bool,
    pub ui_language: String,
    pub format_locale: String,
    pub document_language: String,
    pub field_update: Option<CampaignFieldUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_fields_at_print: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_hidden_text: Option<bool>,
    pub tagged_pdf: bool,
    pub pdf_ua_compliance: bool,
    pub export_bookmarks: bool,
    pub open_bookmark_levels: Option<i32>,
    pub page_range: Option<String>,
    pub images: CampaignImageOptions,
    pub link_action: CampaignLinkAction,
    pub export_form_fields: bool,
    pub viewer: CampaignViewerOptions,
    pub metadata: CampaignMetadataOptions,
    pub embed_campaign_attachment: bool,
}

impl CampaignPdfOptions {
    fn baseline(source_key: &str) -> Self {
        Self {
            standards: vec![CampaignPdfStandard::Pdf17],
            compress_content_streams: true,
            ui_language: "zh-CN".to_string(),
            format_locale: "zh-CN".to_string(),
            document_language: "zh-CN".to_string(),
            field_update: None,
            update_fields_at_print: None,
            print_hidden_text: None,
            tagged_pdf: false,
            pdf_ua_compliance: false,
            export_bookmarks: true,
            open_bookmark_levels: None,
            page_range: None,
            images: CampaignImageOptions {
                use_lossless_compression: false,
                jpeg_quality: Some(75),
                reduce_resolution: false,
                max_resolution_dpi: Some(300),
            },
            link_action: CampaignLinkAction::Uri,
            export_form_fields: false,
            viewer: CampaignViewerOptions {
                page_mode: CampaignViewerPageMode::Default,
                page_layout: CampaignPageLayout::Default,
                magnification: CampaignMagnification::Default,
                initial_page: 1,
                hide_toolbar: false,
                hide_menubar: false,
                hide_window_controls: false,
                fit_window: false,
                center_window: false,
                display_document_title: true,
                full_screen: false,
                first_page_left: false,
            },
            metadata: CampaignMetadataOptions {
                title: Some(format!("OOXMLSDK configured golden: {source_key}")),
                ..Default::default()
            },
            embed_campaign_attachment: false,
        }
    }

    pub fn to_pdf_options(&self, source_key: &str, source_file_name: &str) -> PdfOptions {
        let mut options = PdfOptions {
            standards: self
                .standards
                .iter()
                .copied()
                .map(CampaignPdfStandard::into_pdf)
                .collect(),
            compress_content_streams: self.compress_content_streams,
            source_file_name: Some(source_file_name.to_string()),
            ui_language: Some(self.ui_language.clone()),
            format_locale: Some(self.format_locale.clone()),
            default_document_language: Some(self.document_language.clone()),
            update_fields_at_print: self.update_fields_at_print,
            print_hidden_text: self.print_hidden_text,
            field_update_datetime: self.field_update.as_ref().map(|value| FieldUpdateDateTime {
                year: value.year,
                month: value.month,
                day: value.day,
                hour: value.hour,
                minute: value.minute,
                second: value.second,
            }),
            field_update_time_zone: self
                .field_update
                .as_ref()
                .map(|value| value.time_zone.clone()),
            ..Default::default()
        };
        options.general.tagged_pdf = self.tagged_pdf;
        options.general.pdf_ua_compliance = self.pdf_ua_compliance;
        options.general.export_bookmarks = self.export_bookmarks;
        options.general.open_bookmark_levels = self.open_bookmark_levels;
        options.general.page_range = self.page_range.clone();
        options.images.use_lossless_compression = self.images.use_lossless_compression;
        options.images.jpeg_quality = self.images.jpeg_quality;
        options.images.reduce_resolution = self.images.reduce_resolution;
        options.images.max_resolution_dpi = self.images.max_resolution_dpi;
        options.links.default_action = match self.link_action {
            CampaignLinkAction::Uri => PdfLinkDefaultAction::Uri,
            CampaignLinkAction::RemoveExternalLinks => PdfLinkDefaultAction::RemoveExternalLinks,
        };
        options.forms.export_form_fields = self.export_form_fields;
        options.forms.submit_format = PdfFormSubmitFormat::Pdf;
        options.viewer.page_mode = match self.viewer.page_mode {
            CampaignViewerPageMode::Default => PdfViewerPageMode::Default,
            CampaignViewerPageMode::UseOutlines => PdfViewerPageMode::UseOutlines,
            CampaignViewerPageMode::UseThumbs => PdfViewerPageMode::UseThumbs,
        };
        options.viewer.page_layout = match self.viewer.page_layout {
            CampaignPageLayout::Default => PdfPageLayout::Default,
            CampaignPageLayout::SinglePage => PdfPageLayout::SinglePage,
            CampaignPageLayout::Continuous => PdfPageLayout::Continuous,
            CampaignPageLayout::ContinuousFacing => PdfPageLayout::ContinuousFacing,
        };
        options.viewer.magnification = match self.viewer.magnification {
            CampaignMagnification::Default => PdfViewerMagnification::Default,
            CampaignMagnification::FitInWindow => PdfViewerMagnification::FitInWindow,
            CampaignMagnification::FitWidth => PdfViewerMagnification::FitWidth,
            CampaignMagnification::FitVisible => PdfViewerMagnification::FitVisible,
            CampaignMagnification::Zoom125 => PdfViewerMagnification::Zoom(1.25),
        };
        options.viewer.initial_page = self.viewer.initial_page;
        options.viewer.hide_toolbar = self.viewer.hide_toolbar;
        options.viewer.hide_menubar = self.viewer.hide_menubar;
        options.viewer.hide_window_controls = self.viewer.hide_window_controls;
        options.viewer.fit_window = self.viewer.fit_window;
        options.viewer.center_window = self.viewer.center_window;
        options.viewer.display_document_title = self.viewer.display_document_title;
        options.viewer.full_screen = self.viewer.full_screen;
        options.viewer.first_page_left = self.viewer.first_page_left;
        options.metadata.title = self.metadata.title.clone();
        options.metadata.author = self.metadata.author.clone();
        options.metadata.subject = self.metadata.subject.clone();
        options.metadata.keywords = self.metadata.keywords.clone();
        options.metadata.creator = self.metadata.creator.clone();
        options.metadata.producer = self.metadata.producer.clone();
        options.metadata.creation_date = self.metadata.creation_date.map(pdf_date_time);
        if self.embed_campaign_attachment {
            let campaign_id =
                OfficeSourceFormat::from_path(Path::new(source_file_name)).campaign_id();
            options.attachments.push(PdfAttachment {
                path: "ooxmlsdk-campaign.txt".to_string(),
                mime_type: "text/plain".to_string(),
                description: "OOXMLSDK configured golden assignment identity".to_string(),
                association: PdfAttachmentAssociation::Data,
                data: Arc::from(format!("{campaign_id}\n{source_key}\n").into_bytes()),
                modification_date: self.metadata.creation_date.map(pdf_date_time),
                compress: Some(true),
            });
        }
        options
    }

    fn from_effective(options: &PdfOptions) -> Result<Self, String> {
        Ok(Self {
            standards: options
                .standards
                .iter()
                .copied()
                .map(CampaignPdfStandard::from_pdf)
                .collect::<Result<Vec<_>, _>>()?,
            compress_content_streams: options.compress_content_streams,
            ui_language: options.ui_language.clone().unwrap_or_default(),
            format_locale: options.format_locale.clone().unwrap_or_default(),
            document_language: options
                .default_document_language
                .clone()
                .unwrap_or_default(),
            field_update: match (
                options.field_update_datetime,
                options.field_update_time_zone.as_deref(),
            ) {
                (Some(value), Some(time_zone)) => Some(CampaignFieldUpdate {
                    year: value.year,
                    month: value.month,
                    day: value.day,
                    hour: value.hour,
                    minute: value.minute,
                    second: value.second,
                    time_zone: campaign_time_zone(time_zone)?.to_string(),
                }),
                (None, None) => None,
                state => {
                    return Err(format!(
                        "campaign cannot encode field update state {state:?}"
                    ));
                }
            },
            update_fields_at_print: options.update_fields_at_print,
            print_hidden_text: options.print_hidden_text,
            tagged_pdf: options.general.tagged_pdf,
            pdf_ua_compliance: options.general.pdf_ua_compliance,
            export_bookmarks: options.general.export_bookmarks,
            open_bookmark_levels: options.general.open_bookmark_levels,
            page_range: options.general.page_range.clone(),
            images: CampaignImageOptions {
                use_lossless_compression: options.images.use_lossless_compression,
                jpeg_quality: options.images.jpeg_quality,
                reduce_resolution: options.images.reduce_resolution,
                max_resolution_dpi: options.images.max_resolution_dpi,
            },
            link_action: match options.links.default_action {
                PdfLinkDefaultAction::Uri => CampaignLinkAction::Uri,
                PdfLinkDefaultAction::RemoveExternalLinks => {
                    CampaignLinkAction::RemoveExternalLinks
                }
                action => return Err(format!("campaign cannot encode link action {action:?}")),
            },
            export_form_fields: options.forms.export_form_fields,
            viewer: CampaignViewerOptions {
                page_mode: match options.viewer.page_mode {
                    PdfViewerPageMode::Default => CampaignViewerPageMode::Default,
                    PdfViewerPageMode::UseOutlines => CampaignViewerPageMode::UseOutlines,
                    PdfViewerPageMode::UseThumbs => CampaignViewerPageMode::UseThumbs,
                },
                page_layout: match options.viewer.page_layout {
                    PdfPageLayout::Default => CampaignPageLayout::Default,
                    PdfPageLayout::SinglePage => CampaignPageLayout::SinglePage,
                    PdfPageLayout::Continuous => CampaignPageLayout::Continuous,
                    PdfPageLayout::ContinuousFacing => CampaignPageLayout::ContinuousFacing,
                },
                magnification: match options.viewer.magnification {
                    PdfViewerMagnification::Default => CampaignMagnification::Default,
                    PdfViewerMagnification::FitInWindow => CampaignMagnification::FitInWindow,
                    PdfViewerMagnification::FitWidth => CampaignMagnification::FitWidth,
                    PdfViewerMagnification::FitVisible => CampaignMagnification::FitVisible,
                    PdfViewerMagnification::Zoom(1.25) => CampaignMagnification::Zoom125,
                    value => {
                        return Err(format!("campaign cannot encode magnification {value:?}"));
                    }
                },
                initial_page: options.viewer.initial_page,
                hide_toolbar: options.viewer.hide_toolbar,
                hide_menubar: options.viewer.hide_menubar,
                hide_window_controls: options.viewer.hide_window_controls,
                fit_window: options.viewer.fit_window,
                center_window: options.viewer.center_window,
                display_document_title: options.viewer.display_document_title,
                full_screen: options.viewer.full_screen,
                first_page_left: options.viewer.first_page_left,
            },
            metadata: CampaignMetadataOptions {
                title: options.metadata.title.clone(),
                author: options.metadata.author.clone(),
                subject: options.metadata.subject.clone(),
                keywords: options.metadata.keywords.clone(),
                creator: options.metadata.creator.clone(),
                producer: options.metadata.producer.clone(),
                creation_date: options.metadata.creation_date.map(campaign_date_time),
            },
            embed_campaign_attachment: !options.attachments.is_empty(),
        })
    }
}

fn pdf_date_time(value: CampaignDateTime) -> PdfDateTime {
    PdfDateTime {
        year: value.year,
        month: Some(value.month),
        day: Some(value.day),
        hour: Some(value.hour),
        minute: Some(value.minute),
        second: Some(value.second),
        utc_offset_hour: Some(value.utc_offset_hour),
        utc_offset_minute: Some(value.utc_offset_minute),
    }
}

fn campaign_date_time(value: PdfDateTime) -> CampaignDateTime {
    CampaignDateTime {
        year: value.year,
        month: value.month.expect("campaign emits a complete PDF date"),
        day: value.day.expect("campaign emits a complete PDF date"),
        hour: value.hour.expect("campaign emits a complete PDF date"),
        minute: value.minute.expect("campaign emits a complete PDF date"),
        second: value.second.expect("campaign emits a complete PDF date"),
        utc_offset_hour: value
            .utc_offset_hour
            .expect("campaign emits a complete PDF UTC offset"),
        utc_offset_minute: value
            .utc_offset_minute
            .expect("campaign emits a complete PDF UTC offset"),
    }
}

fn campaign_time_zone(value: &str) -> Result<&'static str, String> {
    match value {
        "Asia/Shanghai" => Ok("Asia/Shanghai"),
        "Asia/Tokyo" => Ok("Asia/Tokyo"),
        "Europe/Berlin" => Ok("Europe/Berlin"),
        "America/New_York" => Ok("America/New_York"),
        value => Err(format!("campaign cannot encode time zone {value:?}")),
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignAdjustment {
    pub feature: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OfficeExportOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_fields_at_print: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub print_hidden_text: Option<bool>,
    pub quality: String,
    pub include_document_properties: bool,
    pub page_from: Option<u32>,
    pub page_to: Option<u32>,
    pub tagged_pdf: bool,
    pub bookmarks: String,
    pub pdf_a_1: bool,
    pub bitmap_missing_fonts: bool,
    pub print_hidden_slides: bool,
}

impl OfficeExportOptions {
    fn candidate_optimize_for(&self) -> Option<PdfOptimizeFor> {
        match self.quality.as_str() {
            "print" => Some(PdfOptimizeFor::Print),
            "screen" => Some(PdfOptimizeFor::Screen),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CampaignAssignment {
    pub schema_version: u32,
    pub campaign_id: String,
    pub assignment_algorithm: String,
    pub seed: String,
    pub corpus: String,
    pub file: String,
    pub family: OfficeFamily,
    pub source_extension: String,
    pub source_bytes: u64,
    pub source_sha256: String,
    pub configuration_id: String,
    pub reference_environment_id: String,
    pub reference_time_zone: String,
    pub pilot_300: bool,
    pub requested: CampaignPdfOptions,
    pub effective: CampaignPdfOptions,
    pub adjustments: Vec<CampaignAdjustment>,
    pub office: OfficeExportOptions,
}

impl CampaignAssignment {
    pub fn source_key(&self) -> String {
        format!("{}/{}", self.corpus, self.file)
    }

    pub fn source_path(&self, root: &Path) -> PathBuf {
        root.join("corpus").join(&self.corpus).join(&self.file)
    }

    pub fn requested_pdf_options(&self) -> Result<PdfOptions, String> {
        let mut options = self.requested.to_pdf_options(
            &self.source_key(),
            Path::new(&self.file)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&self.file),
        );
        options.optimize_for = self
            .office
            .candidate_optimize_for()
            .ok_or_else(|| format!("invalid Office quality for {}", self.source_key()))?;
        options.bitmap_missing_fonts = self.office.bitmap_missing_fonts;
        options.images.optimization_policy =
            PdfImageOptimizationPolicy::MicrosoftOfficeFixedOutput(match self.family {
                OfficeFamily::Word => PdfDocumentKind::Docx,
                OfficeFamily::Excel => PdfDocumentKind::Xlsx,
                OfficeFamily::PowerPoint => PdfDocumentKind::Pptx,
            });
        // This configured Office installation exposes MSHY7EN/GE/FR/IT/ES
        // through Language.ActiveHyphenationDictionary. Other source languages
        // have no automatic dictionary here; they still honor w:softHyphen.
        // See the entry point's proofing-resource observations and commands.
        options.automatic_hyphenation_languages = Some(
            ["en", "de", "fr", "it", "es"]
                .into_iter()
                .map(str::to_string)
                .collect(),
        );
        Ok(options)
    }

    fn environment_request(&self) -> OfficeEnvironmentRequest {
        OfficeEnvironmentRequest {
            ui_language: self.requested.ui_language.clone(),
            format_locale: self.requested.format_locale.clone(),
            document_language: self.requested.document_language.clone(),
            time_zone: self.reference_time_zone.clone(),
        }
    }

    fn reference_pdf_options(
        &self,
        record: &CampaignConversionRecord,
    ) -> Result<PdfOptions, String> {
        let observed = record.render_environment.as_ref().ok_or_else(|| {
            "converted reference has no observed rendering environment".to_string()
        })?;
        observed.validate(&self.environment_request())?;
        let mut options = self.requested_pdf_options()?;
        let reference_environment =
            crate::office_reference_environment::ReferenceEnvironments::registered_for(
                OfficeSourceFormat::from_extension(&self.source_extension),
            )?
            .get(
                &record.environment_id,
                &record.configuration_id,
                &record.source_sha256,
                &record.output_sha256,
            )?;
        options.windows_ansi_code_page = reference_environment.windows_ansi_code_page;
        apply_reference_excel_calculation(&mut options, self.family, record, observed)?;
        if self.office.update_fields_at_print.is_some()
            && observed.update_fields_at_print != self.office.update_fields_at_print
        {
            return Err("Office did not apply the requested print-time field update option".into());
        }
        options.update_fields_at_print = observed
            .update_fields_at_print
            .or(options.update_fields_at_print);
        if self.office.print_hidden_text.is_some()
            && observed.print_hidden_text != self.office.print_hidden_text
        {
            return Err("Office did not apply the requested hidden text print option".into());
        }
        if observed.print_hidden_text.is_some() && self.family != OfficeFamily::Word {
            return Err("the hidden text print option applies only to Word".into());
        }
        options.print_hidden_text = observed.print_hidden_text.or(options.print_hidden_text);
        options.field_update_datetime = Some(
            crate::office_golden::parse_utc_datetime_in_reference_time_zone(
                &observed.clock.refresh_started_at_utc,
                &observed.time_zone,
                &observed.format_locale,
            )?,
        );
        options.field_update_time_zone = Some(observed.time_zone.clone());
        if self.family == OfficeFamily::PowerPoint
            && OfficeSourceFormat::from_extension(&self.source_extension)
                == OfficeSourceFormat::Binary
        {
            // Repeated exports of the same open presentation keep slide fields
            // fixed but refresh master fields during ExportAsFixedFormat.
            options.field_open_datetime = options.field_update_datetime;
            options.field_update_datetime = Some(observed.export_midpoint()?);
        } else if self.family == OfficeFamily::Word {
            // Word DATE/TIME retain the opening snapshot throughout this
            // headless transaction. Preserve the independent print clock.
            options.field_open_datetime = Some(
                crate::office_golden::parse_utc_datetime_in_reference_time_zone(
                    &observed.clock.opened_at_utc,
                    &observed.time_zone,
                    &observed.format_locale,
                )?,
            );
        }
        options.include_hidden_slides = self.office.print_hidden_slides;
        if let Some(input) = reference_opened_input(&crate::workspace_root(), self, record)? {
            options.source_file_name = Some(input.file_name);
            options.excel_repair_pivot_captions =
                self.family == OfficeFamily::Excel && input.open_and_repair;
        }
        options.source_file_path = reference_opened_file_path(
            &crate::workspace_root(),
            self,
            record,
            &mut options.source_file_name,
        )?;
        validate_reference_user_profile(&crate::workspace_root(), self, record)?;
        options.field_user_name = observed.user_name.clone();
        options.field_user_initials = observed.user_initials.clone();
        validate_reference_attached_template(&crate::workspace_root(), self, record)?;
        options.field_template_path = observed.attached_template_path.clone();
        options.linked_styles_template =
            reference_linked_styles_template(&crate::workspace_root(), self, record)?;
        options.english_hyphenation_dictionary =
            reference_english_hyphenation_dictionary(&crate::workspace_root(), self, record)?;
        if let Some(context) = reference_input_context(
            &crate::workspace_root(),
            self,
            record,
            "reference-powerpoint-font-substitutions",
        )? {
            let substitutions: BTreeMap<String, String> =
                serde_json::from_value(context["powerpoint_shape_font_substitutions"].clone())
                    .map_err(|error| format!("invalid PowerPoint font substitutions: {error}"))?;
            if self.family != OfficeFamily::PowerPoint
                || substitutions.is_empty()
                || substitutions.iter().any(|(requested, resolved)| {
                    requested.trim().is_empty() || resolved.trim().is_empty()
                })
            {
                return Err("invalid reference PowerPoint font substitutions".into());
            }
            options.powerpoint_shape_font_substitutions = Some(Arc::new(substitutions));
        }
        Ok(options)
    }
}

fn apply_reference_excel_calculation(
    options: &mut PdfOptions,
    family: OfficeFamily,
    record: &CampaignConversionRecord,
    observed: &OfficeRenderEnvironment,
) -> Result<(), String> {
    // A single-case revision keeps large snapshots in its native receipt.
    // Its manifest stays readable by the earlier binary used for paired timing.
    let archived;
    let (cells_by_sheet, clock_millis) = if let Some(hash) = record
        .annotations
        .iter()
        .find_map(|a| a.get("random_values_receipt_sha256"))
    {
        let path = crate::workspace_root()
            .join("corpus_pdf_conv/reference-revisions")
            .join(&record.configuration_id)
            .join("receipt.json");
        let bytes = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut receipt: ProbeResult = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        archived = std::mem::take(&mut receipt.environment.excel_random_values);
        let clock = receipt.environment.excel_now_serial_millis.take();
        if hash.as_str() != Some(sha256_bytes(&bytes).as_str())
            || (archived.is_empty() && clock.is_none())
            || receipt.source_sha256 != record.source_sha256
            || receipt.output_sha256 != record.output_sha256
            || receipt.options != record.office_options
            || &receipt.environment != observed
        {
            return Err("Excel random draws differ from their native export receipt".into());
        }
        (&archived, clock)
    } else {
        (
            &observed.excel_random_values,
            observed.excel_now_serial_millis,
        )
    };
    if cells_by_sheet.is_empty() && clock_millis.is_none() {
        return Ok(());
    }
    if family != OfficeFamily::Excel {
        return Err("Excel calculation inputs require an Excel reference".into());
    }
    let mut draws = ooxmlsdk_layout::options::RecordedRandomValues::default();
    for (sheet, cells) in cells_by_sheet {
        for (address, value) in cells {
            match value {
                ExcelRandomDraws::Scalar(value) => draws.insert(sheet, address, *value)?,
                ExcelRandomDraws::Calls(calls) => draws.insert_calls(sheet, address, calls)?,
            }
        }
    }
    options.excel_now_serial_millis = clock_millis;
    options.excel_random_values = (!cells_by_sheet.is_empty()).then(|| Arc::new(draws));
    Ok(())
}

// Storage location is input context, like the observed refresh clock. Replay
// only a recorded native location; never derive it from the candidate or read
// expected PDF text while evaluating a golden case.
fn reference_opened_file_path(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
    source_name: &mut Option<String>,
) -> Result<Option<String>, String> {
    let path = record
        .render_environment
        .as_ref()
        .and_then(|environment| environment.opened_file_path.as_deref());
    let context = reference_input_context(root, assignment, record, "reference-input-context")?;
    let Some(path) = path else {
        if context.is_some() {
            return Err("reference input context has no recorded storage path".into());
        }
        return Ok(None);
    };
    let expected_name = source_name.as_deref().unwrap_or_default();
    if context.is_none()
        && assignment.family == OfficeFamily::Excel
        && OfficeSourceFormat::from_extension(&assignment.source_extension)
            == OfficeSourceFormat::Binary
    {
        // Excel can return an empty FullName immediately after Workbooks.Open.
        // A BIFF TEMPLATE instead opens as an unsaved workbook. Its FullName
        // is the generated display name (stem plus serial) and Path is empty.
        if path.is_empty() {
            return Ok(None);
        }
        if let Some((stem, _)) = expected_name.rsplit_once('.')
            && !stem.is_empty()
            && !path.contains(['/', '\\', ':', '\0'])
            && path.strip_prefix(stem).is_some_and(|serial| {
                matches!(serial.as_bytes().first(), Some(b'1'..=b'9'))
                    && serial.bytes().all(|b| b.is_ascii_digit())
            })
        {
            *source_name = Some(path.to_owned());
            return Ok(None);
        }
    }
    validate_reference_opened_file_path(path, expected_name)?;
    if context.is_some_and(|context| context["opened_file_path"] != path) {
        return Err("reference input context storage path drift".into());
    }
    Ok(Some(path.to_string()))
}

fn validate_reference_attached_template(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> Result<(), String> {
    let context = reference_input_context(root, assignment, record, "reference-attached-template")?;
    let path = record
        .render_environment
        .as_ref()
        .and_then(|environment| environment.attached_template_path.as_deref());
    if let Some(path) = path {
        let name = path.rsplit(['\\', '/']).next().unwrap_or_default();
        validate_reference_opened_file_path(path, name)?;
    }
    if context.is_some_and(|context| {
        path.is_none() || context["attached_template_path"] != serde_json::json!(path)
    }) {
        return Err("reference input context attached template drift".into());
    }
    Ok(())
}

fn validate_reference_user_profile(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> Result<(), String> {
    let Some(context) =
        reference_input_context(root, assignment, record, "reference-user-profile")?
    else {
        return Ok(());
    };
    let observed = record
        .render_environment
        .as_ref()
        .ok_or("reference user profile has no rendering environment")?;
    if (observed.user_name.is_none() && observed.user_initials.is_none())
        || context["user_name"] != serde_json::json!(observed.user_name)
        || context["user_initials"] != serde_json::json!(observed.user_initials)
    {
        return Err("reference input context user profile drift".into());
    }
    Ok(())
}

// Template packages are application input, independent of the expected PDF.
// Freeze both the package and its source/output-bound provenance; never read
// Normal.dotm from the current rendering host during a golden comparison.
fn reference_linked_styles_template(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> Result<Option<std::sync::Arc<[u8]>>, String> {
    let Some(context) =
        reference_input_context(root, assignment, record, "reference-linked-styles-template")?
    else {
        return Ok(None);
    };
    let template = &context["linked_styles_template"];
    let hash = template["sha256"]
        .as_str()
        .filter(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
        .ok_or("invalid reference template identity")?;
    let relative = format!("reference-input-context/templates/{hash}.dotx");
    if template["path"] != relative {
        return Err("reference template path drift".into());
    }
    let bytes = fs::read(root.join("corpus_pdf_conv").join(relative))
        .map_err(|error| format!("could not read reference template: {error}"))?;
    if sha256_bytes(&bytes) != hash {
        return Err("reference template package drift".into());
    }
    Ok(Some(bytes.into()))
}

fn reference_english_hyphenation_dictionary(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> Result<
    Option<std::sync::Arc<ooxmlsdk_layout::hyphenation::EnglishHyphenationDictionary>>,
    String,
> {
    let Some(context) =
        reference_input_context(root, assignment, record, "reference-linked-styles-template")?
    else {
        return Ok(None);
    };
    let Some(dictionary) = context.get("english_hyphenation_dictionary") else {
        return Ok(None);
    };
    let hash = dictionary["sha256"]
        .as_str()
        .filter(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
        .ok_or("invalid reference English dictionary identity")?;
    let relative = format!("reference-input-context/proofing/{hash}.prm");
    if dictionary["path"] != relative || dictionary["format"] != "mshy7en-resource-prm" {
        return Err("reference English dictionary path/format drift".into());
    }
    let data = fs::read(root.join("corpus_pdf_conv").join(relative))
        .map_err(|error| format!("could not read reference English dictionary: {error}"))?;
    if sha256_bytes(&data) != hash {
        return Err("reference English dictionary data drift".into());
    }
    let dictionary =
        ooxmlsdk_layout::hyphenation::EnglishHyphenationDictionary::from_microsoft_resource(
            data.into(),
        )
        .ok_or("unsupported reference English dictionary resource")?;
    Ok(Some(std::sync::Arc::new(dictionary)))
}

// Historical environment observations may be backfilled only with frozen,
// source/output-bound evidence. Runtime replay never extracts expected text.
fn reference_input_context(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
    kind: &str,
) -> Result<Option<serde_json::Value>, String> {
    let mut context_annotations = record
        .annotations
        .iter()
        .filter(|annotation| annotation["kind"] == kind);
    let annotation = context_annotations.next();
    if context_annotations.next().is_some() {
        return Err("ambiguous reference input context".into());
    }
    if let Some(annotation) = annotation {
        let relative = format!(
            "reference-input-context/{}.json",
            assignment.configuration_id
        );
        let bytes = fs::read(root.join("corpus_pdf_conv").join(&relative))
            .map_err(|error| format!("could not read reference input context: {error}"))?;
        let context: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid reference input context: {error}"))?;
        if annotation["path"] != relative
            || annotation["sha256"] != sha256_bytes(&bytes)
            || context["schema_version"] != 1
            || context["configuration_id"] != assignment.configuration_id
            || context["source_sha256"] != record.source_sha256
            || context["output_sha256"] != record.output_sha256
        {
            return Err("reference input context provenance drift".into());
        }
        return Ok(Some(context));
    }
    Ok(None)
}

fn validate_reference_opened_file_path(path: &str, expected_name: &str) -> Result<(), String> {
    let bytes = path.as_bytes();
    let absolute = path.starts_with(r"\\")
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'));
    if !absolute
        || path.contains('\0')
        || path.rsplit(['\\', '/']).next() != Some(expected_name)
        || expected_name.is_empty()
    {
        return Err("reference storage path does not match the opened filename".into());
    }
    Ok(())
}

// A recovery adapter may change only the temporary open filename to match the
// package content type. That observed name owns fields such as Excel's &F;
// the corpus path and source/configuration identities remain unchanged.
#[derive(Deserialize)]
struct ReferenceRecoveryHistory {
    original_assignment: CampaignAssignment,
    recovered_assignment: CampaignAssignment,
    probe_receipt: ProbeResult,
    stages: String,
}

#[derive(Debug, PartialEq, Eq)]
struct ReferenceOpenedInput {
    file_name: String,
    open_and_repair: bool,
}

fn reference_opened_input(
    root: &Path,
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> Result<Option<ReferenceOpenedInput>, String> {
    let mut recovery_ids = record
        .annotations
        .iter()
        .filter(|annotation| {
            annotation.get("kind").and_then(serde_json::Value::as_str) == Some("reference-recovery")
        })
        .map(|annotation| {
            annotation
                .get("previous_configuration_id")
                .and_then(serde_json::Value::as_str)
        });
    let Some(previous_id) = recovery_ids.next() else {
        return Ok(None);
    };
    let previous_id =
        previous_id.ok_or("reference recovery has no previous configuration identity")?;
    if recovery_ids.next().is_some()
        || previous_id.len() != 64
        || !previous_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("invalid or ambiguous reference recovery identity".into());
    }
    let path = root
        .join("corpus_pdf_conv/reference-recovery-history")
        .join(format!("{previous_id}.json"));
    let bytes = fs::read(&path).map_err(|error| {
        format!(
            "could not read reference recovery {}: {error}",
            path.display()
        )
    })?;
    let history: ReferenceRecoveryHistory = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid reference recovery {}: {error}", path.display()))?;
    validate_recovery_opened_input(assignment, record, previous_id, &history).map(Some)
}

fn validate_recovery_opened_input(
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
    previous_id: &str,
    history: &ReferenceRecoveryHistory,
) -> Result<ReferenceOpenedInput, String> {
    let original = &history.original_assignment;
    let probe = &history.probe_receipt;
    if original.configuration_id != previous_id
        || original.corpus != assignment.corpus
        || original.file != assignment.file
        || original.family != assignment.family
        || original.source_bytes != assignment.source_bytes
        || original.source_sha256 != assignment.source_sha256
        || history.recovered_assignment != *assignment
        || probe.schema_version != CAMPAIGN_SCHEMA_VERSION
        || probe.file != assignment.source_key()
        || probe.source_sha256 != record.source_sha256
        || probe.output_bytes != record.output_bytes
        || probe.output_sha256 != record.output_sha256
        || probe.options != record.office_options
        || serde_json::to_value(&probe.environment).map_err(|error| error.to_string())?
            != serde_json::to_value(&record.render_environment)
                .map_err(|error| error.to_string())?
    {
        return Err(format!(
            "reference recovery identity drift for {}",
            assignment.source_key()
        ));
    }
    let mut opened_input = None;
    for line in history
        .stages
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let stage: serde_json::Value = serde_json::from_str(line)
            .map_err(|error| format!("invalid reference recovery stage: {error}"))?;
        if stage.get("stage").and_then(serde_json::Value::as_str) != Some("stage-input") {
            continue;
        }
        let original_name = stage
            .pointer("/detail/original")
            .and_then(serde_json::Value::as_str);
        let staged_name = stage
            .pointer("/detail/staged")
            .and_then(serde_json::Value::as_str)
            .ok_or("reference recovery input stage has no opened filename")?;
        if opened_input.is_some()
            || original_name
                != Path::new(&assignment.file)
                    .file_name()
                    .and_then(|name| name.to_str())
            || staged_name.is_empty()
            || staged_name.contains(['/', '\\', ':', '\0'])
            || Path::new(staged_name).file_stem()
                != Path::new(original_name.unwrap_or_default()).file_stem()
        {
            return Err("invalid or ambiguous reference recovery opened filename".into());
        }
        let open_and_repair = stage
            .pointer("/detail/open_and_repair")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or("reference recovery input has an invalid repair flag")
            })
            .transpose()?
            .unwrap_or(false);
        opened_input = Some(ReferenceOpenedInput {
            file_name: staged_name.to_string(),
            open_and_repair,
        });
    }
    opened_input.ok_or_else(|| "reference recovery has no input stage".into())
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct OfficeEnvironmentRequest {
    ui_language: String,
    format_locale: String,
    document_language: String,
    time_zone: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OfficeReferenceClock {
    opened_at_utc: String,
    refresh_started_at_utc: String,
    refresh_completed_at_utc: String,
    export_started_at_utc: String,
    export_completed_at_utc: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
enum ExcelRandomDraws {
    Scalar(f64),
    Calls(Vec<Option<f64>>),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OfficeRenderEnvironment {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    excel_random_values: BTreeMap<String, BTreeMap<String, ExcelRandomDraws>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    excel_now_serial_millis: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    update_fields_at_print: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    print_hidden_text: Option<bool>,
    ui_language: String,
    format_locale: String,
    document_language: String,
    time_zone: String,
    windows_time_zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opened_file_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_initials: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attached_template_path: Option<String>,
    clock: OfficeReferenceClock,
}

impl OfficeRenderEnvironment {
    // The receipt brackets the export call. Its midpoint minimizes worst-case
    // clock error when the exact instant of field evaluation was not recorded.
    fn export_midpoint(&self) -> Result<FieldUpdateDateTime, String> {
        let nanos = |value: &str| {
            value
                .parse::<jiff::Timestamp>()
                .map(|time| time.as_nanosecond())
                .map_err(|e| e.to_string())
        };
        let start = nanos(&self.clock.export_started_at_utc)?;
        let end = nanos(&self.clock.export_completed_at_utc)?;
        let time =
            jiff::Timestamp::from_nanosecond(start.midpoint(end)).map_err(|e| e.to_string())?;
        crate::office_golden::field_update_datetime_in_reference_time_zone(
            time,
            &self.time_zone,
            &self.format_locale,
        )
    }

    fn validate(&self, request: &OfficeEnvironmentRequest) -> Result<(), String> {
        if self.ui_language != request.ui_language
            || self.format_locale != request.format_locale
            || self.document_language != request.document_language
            || self.time_zone != request.time_zone
            || self.windows_time_zone.is_empty()
        {
            return Err("Office did not apply the requested rendering environment".into());
        }
        let times = [
            &self.clock.opened_at_utc,
            &self.clock.refresh_started_at_utc,
            &self.clock.refresh_completed_at_utc,
            &self.clock.export_started_at_utc,
            &self.clock.export_completed_at_utc,
        ]
        .into_iter()
        .map(|s| s.parse::<jiff::Timestamp>().map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
        if times.windows(2).any(|pair| pair[0] > pair[1]) {
            return Err("Office reference clock boundaries are out of order".into());
        }
        crate::office_golden::parse_utc_datetime_in_reference_time_zone(
            &self.clock.refresh_started_at_utc,
            &self.time_zone,
            &self.format_locale,
        )?;
        Ok(())
    }
}

struct CampaignHostProfile {
    id: String,
    ui_languages: Vec<String>,
    format_locale: String,
    document_language: String,
    time_zone: String,
}

impl CampaignHostProfile {
    fn load(root: &Path, format: OfficeSourceFormat) -> Result<Self, String> {
        let path = root.join(format.directory()).join("environment.json");
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).map_err(|e| {
            format!("capture the Office environment before generating a plan: {e}")
        })?)
        .map_err(|e| e.to_string())?;
        let string = |pointer: &str| {
            value
                .pointer(pointer)
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("missing captured Office environment property {pointer}"))
        };
        if value
            .pointer("/environment/converter_version")
            .and_then(|v| v.as_u64())
            != Some(2)
        {
            return Err("the plan requires a version-2 Office environment capture".into());
        }
        let ui_languages: Vec<String> = serde_json::from_value(
            value
                .pointer("/environment/office/ui_languages")
                .cloned()
                .unwrap_or_default(),
        )
        .map_err(|e| format!("invalid captured Office UI languages: {e}"))?;
        if ui_languages.is_empty()
            || ui_languages.iter().any(|s| s.is_empty())
            || ui_languages.iter().collect::<BTreeSet<_>>().len() != ui_languages.len()
        {
            return Err("captured Office UI languages must be nonempty and unique".into());
        }
        Ok(Self {
            id: string("/environment_id")?,
            ui_languages,
            format_locale: string("/environment/locale/culture")?,
            document_language: string("/environment/locale/document_language")?,
            time_zone: string("/environment/locale/iana_time_zone")?,
        })
    }
}

#[derive(Clone, Debug)]
struct SourceIdentity {
    corpus: String,
    file: String,
    family: OfficeFamily,
    source_extension: String,
    source_bytes: u64,
    source_sha256: String,
}

impl SourceIdentity {
    fn key(&self) -> String {
        format!("{}/{}", self.corpus, self.file)
    }
}

#[derive(Clone, Debug)]
struct AssignmentDraft {
    source: SourceIdentity,
    requested: CampaignPdfOptions,
    office: OfficeExportOptions,
    office_bookmark_kind: usize,
    pilot_300: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FunctionalCoverage {
    source: String,
    source_sha256: String,
    expected_source_pages: u32,
    feature: String,
    page_range: Option<String>,
    quality: Option<String>,
    print_hidden_slides: Option<bool>,
}

fn functional_coverage() -> Result<Vec<FunctionalCoverage>, String> {
    serde_json::from_str(include_str!("../data/office-functional-coverage.json"))
        .map_err(|error| format!("invalid functional coverage manifest: {error}"))
}

fn apply_functional_coverage(drafts: &mut [AssignmentDraft]) -> Result<(), String> {
    let mut seen = BTreeSet::new();
    for case in functional_coverage()? {
        if !seen.insert(case.source.clone())
            || case.feature.is_empty()
            || case.expected_source_pages < 2
        {
            return Err(format!(
                "invalid functional coverage identity: {}",
                case.source
            ));
        }
        let draft = drafts
            .iter_mut()
            .find(|draft| draft.source.key() == case.source)
            .ok_or_else(|| {
                format!(
                    "functional source is outside the round-trip set: {}",
                    case.source
                )
            })?;
        if draft.source.source_sha256 != case.source_sha256 || draft.pilot_300 {
            return Err(format!(
                "functional source changed or overlaps the frozen pilot: {}",
                case.source
            ));
        }
        let (_, to) = office_page_range(case.page_range.as_deref())?;
        if to.is_some_and(|to| to > case.expected_source_pages) {
            return Err(format!(
                "functional range exceeds verified source pages: {}",
                case.source
            ));
        }
        draft.requested.page_range = case.page_range;
        if let Some(quality) = case.quality {
            draft.office.quality = quality;
        }
        if let Some(include) = case.print_hidden_slides {
            draft.office.print_hidden_slides = include;
        }
    }
    Ok(())
}

fn office_page_range(range: Option<&str>) -> Result<(Option<u32>, Option<u32>), String> {
    let Some(range) = range else {
        return Ok((None, None));
    };
    let (from, to) = range.split_once('-').unwrap_or((range, range));
    let parse = |value: &str| {
        value
            .parse::<u32>()
            .map_err(|_| format!("Office requires a contiguous page range: {range}"))
    };
    let (from, to) = (parse(from)?, parse(to)?);
    if from == 0 || to < from {
        return Err(format!("invalid Office page range: {range}"));
    }
    Ok((Some(from), Some(to)))
}

pub fn generate_campaign_assignments(root: &Path) -> Result<Vec<CampaignAssignment>, String> {
    generate_campaign_assignments_for(root, OfficeSourceFormat::OpenXml)
}

pub fn generate_campaign_assignments_for(
    root: &Path,
    format: OfficeSourceFormat,
) -> Result<Vec<CampaignAssignment>, String> {
    let host = CampaignHostProfile::load(root, format)?;
    let sources = collect_campaign_sources(root, format)?;
    if format == OfficeSourceFormat::OpenXml && sources.len() != EXPECTED_ASSIGNMENT_COUNT {
        return Err(format!(
            "campaign source count drifted: got {}, expected {EXPECTED_ASSIGNMENT_COUNT}",
            sources.len()
        ));
    }
    let mut drafts = sources
        .into_iter()
        .map(|source| {
            let source_key = source.key();
            AssignmentDraft {
                source,
                requested: CampaignPdfOptions::baseline(&source_key),
                office: OfficeExportOptions {
                    update_fields_at_print: None,
                    print_hidden_text: None,
                    quality: "print".to_string(),
                    include_document_properties: false,
                    page_from: None,
                    page_to: None,
                    tagged_pdf: false,
                    bookmarks: "none".to_string(),
                    pdf_a_1: false,
                    bitmap_missing_fonts: true,
                    print_hidden_slides: false,
                },
                office_bookmark_kind: 0,
                pilot_300: false,
            }
        })
        .collect::<Vec<_>>();

    assign_balanced(&mut drafts, "standards", 8, |draft, value| {
        draft.requested.standards = match value {
            0 => vec![CampaignPdfStandard::Pdf14],
            1 => vec![CampaignPdfStandard::Pdf15],
            2 => vec![CampaignPdfStandard::Pdf16],
            3 => vec![CampaignPdfStandard::Pdf17],
            4 => vec![CampaignPdfStandard::Pdf20],
            5 => vec![CampaignPdfStandard::PdfA3a],
            6 => vec![CampaignPdfStandard::Pdf17, CampaignPdfStandard::PdfUa1],
            7 => vec![CampaignPdfStandard::PdfA3a, CampaignPdfStandard::PdfUa1],
            _ => unreachable!(),
        };
    });
    assign_balanced(&mut drafts, "content-compression", 2, |draft, value| {
        draft.requested.compress_content_streams = value == 0;
    });
    assign_balanced(
        &mut drafts,
        "ui-language",
        host.ui_languages.len(),
        |draft, value| {
            draft.requested.ui_language = host.ui_languages[value].clone();
        },
    );
    for draft in &mut drafts {
        draft.requested.format_locale = host.format_locale.clone();
        draft.requested.document_language = host.document_language.clone();
        // The successful Office receipt supplies the live clock, not a fictional date.
        draft.requested.field_update = None;
    }
    assign_balanced(&mut drafts, "tagged-pdf", 2, |draft, value| {
        draft.requested.tagged_pdf = value == 0;
    });
    assign_balanced(&mut drafts, "bookmarks", 2, |draft, value| {
        draft.requested.export_bookmarks = value == 0;
    });
    assign_balanced(&mut drafts, "open-bookmark-levels", 3, |draft, value| {
        draft.requested.open_bookmark_levels = match value {
            0 => None,
            1 => Some(0),
            2 => Some(2),
            _ => unreachable!(),
        };
    });
    assign_balanced(&mut drafts, "page-range", 2, |draft, value| {
        draft.requested.page_range = (value == 0).then(|| "1".to_string());
    });
    assign_balanced(&mut drafts, "image-compression", 4, |draft, value| {
        let (lossless, quality) = match value {
            0 => (false, Some(60)),
            1 => (false, Some(75)),
            2 => (false, Some(90)),
            3 => (true, Some(90)),
            _ => unreachable!(),
        };
        draft.requested.images.use_lossless_compression = lossless;
        draft.requested.images.jpeg_quality = quality;
    });
    assign_balanced(&mut drafts, "image-downsampling", 4, |draft, value| {
        let (reduce, dpi) = match value {
            0 => (false, Some(600)),
            1 => (true, Some(96)),
            2 => (true, Some(150)),
            3 => (true, Some(300)),
            _ => unreachable!(),
        };
        draft.requested.images.reduce_resolution = reduce;
        draft.requested.images.max_resolution_dpi = dpi;
    });
    assign_balanced(&mut drafts, "link-action", 2, |draft, value| {
        draft.requested.link_action = if value == 0 {
            CampaignLinkAction::Uri
        } else {
            CampaignLinkAction::RemoveExternalLinks
        };
    });
    assign_balanced_for_family(
        &mut drafts,
        OfficeFamily::Word,
        "form-fields",
        2,
        |draft, value| draft.requested.export_form_fields = value == 0,
    );
    assign_balanced(&mut drafts, "viewer-page-mode", 3, |draft, value| {
        draft.requested.viewer.page_mode = match value {
            0 => CampaignViewerPageMode::Default,
            1 => CampaignViewerPageMode::UseOutlines,
            2 => CampaignViewerPageMode::UseThumbs,
            _ => unreachable!(),
        };
    });
    assign_balanced(&mut drafts, "viewer-layout", 4, |draft, value| {
        draft.requested.viewer.page_layout = match value {
            0 => CampaignPageLayout::Default,
            1 => CampaignPageLayout::SinglePage,
            2 => CampaignPageLayout::Continuous,
            3 => CampaignPageLayout::ContinuousFacing,
            _ => unreachable!(),
        };
        draft.requested.viewer.first_page_left = value == 3;
    });
    assign_balanced(&mut drafts, "viewer-magnification", 5, |draft, value| {
        draft.requested.viewer.magnification = match value {
            0 => CampaignMagnification::Default,
            1 => CampaignMagnification::FitInWindow,
            2 => CampaignMagnification::FitWidth,
            3 => CampaignMagnification::FitVisible,
            4 => CampaignMagnification::Zoom125,
            _ => unreachable!(),
        };
    });
    assign_balanced(&mut drafts, "viewer-flags", 8, |draft, value| {
        draft.requested.viewer.hide_toolbar = value & 1 != 0;
        draft.requested.viewer.hide_menubar = value & 2 != 0;
        draft.requested.viewer.center_window = value & 4 != 0;
        draft.requested.viewer.hide_window_controls = value % 3 == 0;
        draft.requested.viewer.fit_window = value % 3 == 1;
        draft.requested.viewer.display_document_title = value % 4 != 0;
        draft.requested.viewer.full_screen = value == 7;
    });
    assign_balanced(&mut drafts, "metadata", 4, |draft, value| {
        let source_key = draft.source.key();
        draft.requested.metadata = match value {
            0 => CampaignMetadataOptions::default(),
            1 => CampaignMetadataOptions {
                title: Some(format!("OOXMLSDK configured golden: {source_key}")),
                ..Default::default()
            },
            2 => CampaignMetadataOptions {
                title: Some(format!("OOXMLSDK configured golden: {source_key}")),
                author: Some("ooxmlsdk-test-suite".to_string()),
                subject: Some("Configured Office PDF fidelity".to_string()),
                keywords: Some("ooxmlsdk,office,golden".to_string()),
                ..Default::default()
            },
            3 => CampaignMetadataOptions {
                creator: Some("ooxmlsdk-pdf".to_string()),
                producer: Some("ooxmlsdk-pdf configured campaign".to_string()),
                ..Default::default()
            },
            _ => unreachable!(),
        };
    });
    assign_balanced(&mut drafts, "attachments", 2, |draft, value| {
        draft.requested.embed_campaign_attachment = value == 0;
    });
    assign_balanced(&mut drafts, "office-quality", 2, |draft, value| {
        draft.office.quality = if value == 0 { "print" } else { "screen" }.to_string();
    });
    assign_balanced(
        &mut drafts,
        "office-document-properties",
        2,
        |draft, value| draft.office.include_document_properties = value == 0,
    );
    assign_balanced(&mut drafts, "office-bitmap-fonts", 2, |draft, value| {
        draft.office.bitmap_missing_fonts = value == 0;
    });
    assign_balanced_for_family(
        &mut drafts,
        OfficeFamily::Word,
        "office-bookmarks",
        2,
        |draft, value| draft.office_bookmark_kind = value,
    );
    assign_balanced_for_family(
        &mut drafts,
        OfficeFamily::PowerPoint,
        "office-hidden-slides",
        2,
        |draft, value| draft.office.print_hidden_slides = value == 0,
    );

    for family in OfficeFamily::ALL {
        for wants_page_range in [true, false] {
            let mut indices = drafts
                .iter()
                .enumerate()
                .filter(|(_, draft)| {
                    draft.source.family == family
                        && draft.requested.page_range.is_some() == wants_page_range
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            indices.sort_by_key(|index| {
                assignment_digest("pilot-selection", &drafts[*index].source.key())
            });
            for index in indices.into_iter().take(PILOT_PER_FAMILY / 2) {
                drafts[index].pilot_300 = true;
            }
        }
    }

    // Target rare content after random pilot selection so the completed pilot
    // remains unchanged. The rest of the campaign retains balanced assignment.
    // Render full documents outside the frozen pilot. Page selection is a small
    // directed feature lane, not a reason to omit half the corpus's later pages.
    for draft in &mut drafts {
        if !draft.pilot_300 {
            draft.requested.page_range = None;
        }
    }
    if format == OfficeSourceFormat::OpenXml {
        apply_functional_coverage(&mut drafts)?;
    }
    let mut assignments = Vec::with_capacity(drafts.len());
    for mut draft in drafts {
        if draft
            .requested
            .standards
            .contains(&CampaignPdfStandard::PdfA3a)
        {
            draft.requested.metadata.creation_date = Some(fixed_creation_date());
        }
        let source_key = draft.source.key();
        let source_file_name = Path::new(&draft.source.file)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("source has no UTF-8 file name: {source_key}"))?;
        let requested_options = draft
            .requested
            .to_pdf_options(&source_key, source_file_name);
        let resolved = resolve_pdf_options(draft.source.family.document_kind(), &requested_options)
            .map_err(|error| format!("could not resolve assignment for {source_key}: {error}"))?;
        let effective = CampaignPdfOptions::from_effective(&resolved.effective)?;
        let adjustments = resolved
            .adjustments
            .iter()
            .map(|adjustment| CampaignAdjustment {
                feature: adjustment.feature.to_string(),
                reason: adjustment.reason.to_string(),
            })
            .collect::<Vec<_>>();

        (draft.office.page_from, draft.office.page_to) =
            office_page_range(effective.page_range.as_deref())?;
        draft.office.tagged_pdf = match draft.source.family {
            OfficeFamily::Excel => true,
            _ => effective.tagged_pdf,
        };
        draft.office.pdf_a_1 = draft.source.family != OfficeFamily::Excel
            && effective.standards.contains(&CampaignPdfStandard::PdfA3a);
        draft.office.bookmarks =
            if draft.source.family == OfficeFamily::Word && effective.export_bookmarks {
                if draft.office_bookmark_kind == 0 {
                    "headings"
                } else {
                    "word-bookmarks"
                }
                .to_string()
            } else {
                "none".to_string()
            };
        if draft.source.family == OfficeFamily::Excel {
            draft.office.bitmap_missing_fonts = true;
        }

        let configuration_id = configuration_id(
            &draft.source,
            &draft.requested,
            &effective,
            &adjustments,
            &draft.office,
            &host.id,
            &host.time_zone,
        )?;
        assignments.push(CampaignAssignment {
            schema_version: CAMPAIGN_SCHEMA_VERSION,
            campaign_id: format.campaign_id().to_owned(),
            assignment_algorithm: ASSIGNMENT_ALGORITHM.to_string(),
            seed: CAMPAIGN_SEED.to_string(),
            corpus: draft.source.corpus,
            file: draft.source.file,
            family: draft.source.family,
            source_extension: draft.source.source_extension,
            source_bytes: draft.source.source_bytes,
            source_sha256: draft.source.source_sha256,
            configuration_id,
            reference_environment_id: host.id.clone(),
            reference_time_zone: host.time_zone.clone(),
            pilot_300: draft.pilot_300,
            requested: draft.requested,
            effective,
            adjustments,
            office: draft.office,
        });
    }
    if format == OfficeSourceFormat::OpenXml {
        recovery::apply_overrides(root, &mut assignments)?;
    }
    assignments.sort_by(|left, right| {
        (&left.family, &left.corpus, &left.file).cmp(&(&right.family, &right.corpus, &right.file))
    });
    validate_assignments(root, &assignments)?;
    Ok(assignments)
}

fn fixed_creation_date() -> CampaignDateTime {
    CampaignDateTime {
        year: 2026,
        month: 8,
        day: 18,
        hour: 12,
        minute: 0,
        second: 0,
        utc_offset_hour: 8,
        utc_offset_minute: 0,
    }
}

fn assign_balanced(
    drafts: &mut [AssignmentDraft],
    feature: &str,
    cardinality: usize,
    mut assign: impl FnMut(&mut AssignmentDraft, usize),
) {
    for family in OfficeFamily::ALL {
        let mut indices = drafts
            .iter()
            .enumerate()
            .filter(|(_, draft)| draft.source.family == family)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        indices.sort_by_key(|index| assignment_digest(feature, &drafts[*index].source.key()));
        for (position, index) in indices.into_iter().enumerate() {
            assign(&mut drafts[index], position % cardinality);
        }
    }
}

fn assign_balanced_for_family(
    drafts: &mut [AssignmentDraft],
    family: OfficeFamily,
    feature: &str,
    cardinality: usize,
    mut assign: impl FnMut(&mut AssignmentDraft, usize),
) {
    let mut indices = drafts
        .iter()
        .enumerate()
        .filter(|(_, draft)| draft.source.family == family)
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    indices.sort_by_key(|index| assignment_digest(feature, &drafts[*index].source.key()));
    for (position, index) in indices.into_iter().enumerate() {
        assign(&mut drafts[index], position % cardinality);
    }
}

fn assignment_digest(feature: &str, source_key: &str) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(CAMPAIGN_SEED.as_bytes());
    digest.update(b"\0");
    digest.update(feature.as_bytes());
    digest.update(b"\0");
    digest.update(source_key.as_bytes());
    digest.finalize().into()
}

fn configuration_id(
    source: &SourceIdentity,
    requested: &CampaignPdfOptions,
    effective: &CampaignPdfOptions,
    adjustments: &[CampaignAdjustment],
    office: &OfficeExportOptions,
    reference_environment_id: &str,
    reference_time_zone: &str,
) -> Result<String, String> {
    #[derive(Serialize)]
    struct ConfigurationIdentity<'a> {
        campaign_id: &'static str,
        source: &'a str,
        source_sha256: &'a str,
        requested: &'a CampaignPdfOptions,
        effective: &'a CampaignPdfOptions,
        adjustments: &'a [CampaignAdjustment],
        office: &'a OfficeExportOptions,
        reference_environment_id: &'a str,
        reference_time_zone: &'a str,
    }
    let source_key = source.key();
    let json = serde_json::to_vec(&ConfigurationIdentity {
        campaign_id: OfficeSourceFormat::from_extension(&source.source_extension).campaign_id(),
        source: &source_key,
        source_sha256: &source.source_sha256,
        requested,
        effective,
        adjustments,
        office,
        reference_environment_id,
        reference_time_zone,
    })
    .map_err(|error| format!("could not serialize configuration identity: {error}"))?;
    Ok(sha256_bytes(&json))
}

#[derive(Deserialize)]
struct WorkspaceManifest {
    #[serde(default)]
    corpus: Vec<WorkspaceCorpus>,
}

#[derive(Deserialize)]
struct WorkspaceCorpus {
    path: String,
    manifest: String,
}

#[derive(Deserialize)]
struct LocalCorpusManifest {
    #[serde(default)]
    expectation: Vec<LocalExpectation>,
}

#[derive(Deserialize)]
struct LocalExpectation {
    file: String,
    test: String,
    mode: String,
}

fn collect_campaign_sources(
    root: &Path,
    format: OfficeSourceFormat,
) -> Result<Vec<SourceIdentity>, String> {
    let recovered_sources = if format == OfficeSourceFormat::OpenXml {
        recovery::overrides(root)?
            .into_iter()
            .map(|assignment| assignment.source_key())
            .collect::<BTreeSet<_>>()
    } else {
        BTreeSet::new()
    };
    let workspace_manifest_path = root.join("corpus-manifest.toml");
    let raw = fs::read_to_string(&workspace_manifest_path).map_err(|error| {
        format!(
            "could not read workspace corpus manifest {}: {error}",
            workspace_manifest_path.display()
        )
    })?;
    let workspace_manifest: WorkspaceManifest = toml::from_str(&raw).map_err(|error| {
        format!(
            "could not parse workspace corpus manifest {}: {error}",
            workspace_manifest_path.display()
        )
    })?;
    let mut sources = Vec::new();
    for corpus in workspace_manifest.corpus {
        let corpus_dir = root.join(&corpus.path);
        let corpus_name = corpus_dir
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("invalid corpus directory {}", corpus_dir.display()))?
            .to_string();
        let manifest_path = root.join(&corpus.manifest);
        let raw = fs::read_to_string(&manifest_path)
            .map_err(|error| format!("could not read {}: {error}", manifest_path.display()))?;
        let manifest: LocalCorpusManifest = toml::from_str(&raw)
            .map_err(|error| format!("could not parse {}: {error}", manifest_path.display()))?;
        let expectations = manifest
            .expectation
            .into_iter()
            .filter(|expectation| expectation.test == "roundtrip")
            .map(|expectation| (expectation.file, expectation.mode))
            .collect::<BTreeMap<_, _>>();
        if !corpus_dir.is_dir() {
            continue;
        }
        for entry in WalkDir::new(&corpus_dir)
            .sort_by_file_name()
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
        {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy();
            if file_name.starts_with("~$") {
                continue;
            }
            let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
                continue;
            };
            let extension = extension.to_ascii_lowercase();
            if OfficeSourceFormat::from_extension(&extension) != format {
                continue;
            }
            let Some(family) = OfficeFamily::from_extension(&extension) else {
                continue;
            };
            let relative = path
                .strip_prefix(&corpus_dir)
                .map_err(|error| format!("could not relativize {}: {error}", path.display()))?
                .to_string_lossy()
                .replace('\\', "/");
            let mode = expectations
                .get(&relative)
                .map(String::as_str)
                .unwrap_or("round_trip");
            // Approved Office recoveries also cover import-only packages. Their
            // exact source identity is checked when recovery overrides are applied.
            let recovered_open_only = mode == "open_only"
                && recovered_sources.contains(&format!("{corpus_name}/{relative}"));
            if format == OfficeSourceFormat::OpenXml && mode != "round_trip" && !recovered_open_only
            {
                continue;
            }
            let metadata = fs::metadata(path)
                .map_err(|error| format!("could not stat {}: {error}", path.display()))?;
            sources.push(SourceIdentity {
                corpus: corpus_name.clone(),
                file: relative,
                family,
                source_extension: extension,
                source_bytes: metadata.len(),
                source_sha256: sha256_file(path)?,
            });
        }
    }
    sources.sort_by(|left, right| {
        (&left.family, &left.corpus, &left.file).cmp(&(&right.family, &right.corpus, &right.file))
    });
    Ok(sources)
}

pub fn write_plan(path: &Path, assignments: &[CampaignAssignment]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let temporary = path.with_extension("jsonl.tmp");
    let file = File::create(&temporary)
        .map_err(|error| format!("could not create {}: {error}", temporary.display()))?;
    let mut writer = BufWriter::new(file);
    for assignment in assignments {
        serde_json::to_writer(&mut writer, assignment)
            .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
        writer
            .write_all(b"\n")
            .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
    }
    writer
        .flush()
        .map_err(|error| format!("could not flush {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path).map_err(|error| {
        format!(
            "could not promote {} to {}: {error}",
            temporary.display(),
            path.display()
        )
    })
}

pub fn read_plan(path: &Path) -> Result<Vec<CampaignAssignment>, String> {
    let file = File::open(path)
        .map_err(|error| format!("could not open plan {}: {error}", path.display()))?;
    let mut assignments = Vec::new();
    for (line_index, line) in BufReader::new(file).lines().enumerate() {
        let line = line.map_err(|error| format!("could not read {}: {error}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        assignments.push(serde_json::from_str(&line).map_err(|error| {
            format!(
                "invalid assignment JSON at {}:{}: {error}",
                path.display(),
                line_index + 1
            )
        })?);
    }
    Ok(assignments)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PlanValidationSummary {
    pub assignments: usize,
    pub pilot_assignments: usize,
    pub family_assignments: BTreeMap<String, usize>,
    pub pilot_family_assignments: BTreeMap<String, usize>,
}

pub fn validate_assignments(
    root: &Path,
    assignments: &[CampaignAssignment],
) -> Result<PlanValidationSummary, String> {
    let format = OfficeSourceFormat::from_assignments(assignments)?;
    if format == OfficeSourceFormat::OpenXml && assignments.len() != EXPECTED_ASSIGNMENT_COUNT {
        return Err(format!(
            "plan contains {} assignments, expected {EXPECTED_ASSIGNMENT_COUNT}",
            assignments.len()
        ));
    }
    let host = CampaignHostProfile::load(root, format)?;
    let mut sources = BTreeSet::new();
    let mut configurations = BTreeSet::new();
    let mut family_assignments = BTreeMap::new();
    let mut pilot_family_assignments = BTreeMap::new();
    let mut previous = None;
    for assignment in assignments {
        if assignment.schema_version != CAMPAIGN_SCHEMA_VERSION
            || assignment.campaign_id != format.campaign_id()
            || assignment.assignment_algorithm != ASSIGNMENT_ALGORITHM
            || assignment.seed != CAMPAIGN_SEED
            || OfficeSourceFormat::from_extension(&assignment.source_extension) != format
            || OfficeFamily::from_extension(&assignment.source_extension) != Some(assignment.family)
        {
            return Err(format!(
                "campaign metadata drift for {}",
                assignment.source_key()
            ));
        }
        if format == OfficeSourceFormat::OpenXml {
            recovery::validate_assignment_environment(root, assignment, &host.id)?;
        } else if assignment.reference_environment_id != host.id {
            return Err(format!(
                "binary Office environment drift for {}",
                assignment.source_key()
            ));
        }
        if assignment.reference_time_zone != host.time_zone
            || assignment.requested.format_locale != host.format_locale
            || assignment.requested.document_language != host.document_language
            || !host
                .ui_languages
                .contains(&assignment.requested.ui_language)
            || assignment.requested.field_update.is_some()
        {
            return Err(
                "assignment requests an environment not represented by the captured host".into(),
            );
        }
        let key = assignment.source_key();
        if !sources.insert(key.clone()) {
            return Err(format!("duplicate source identity in campaign plan: {key}"));
        }
        if !configurations.insert(assignment.configuration_id.clone()) {
            return Err(format!(
                "duplicate configuration identity in campaign plan: {}",
                assignment.configuration_id
            ));
        }
        let order_key = (&assignment.family, &assignment.corpus, &assignment.file);
        if previous
            .as_ref()
            .is_some_and(|previous| previous >= &order_key)
        {
            return Err(format!("campaign plan is not strictly sorted at {key}"));
        }
        previous = Some(order_key);
        let source_path = assignment.source_path(root);
        let metadata = fs::metadata(&source_path)
            .map_err(|error| format!("could not stat {}: {error}", source_path.display()))?;
        if metadata.len() != assignment.source_bytes {
            return Err(format!("source byte length drift for {key}"));
        }
        let source_sha256 = sha256_file(&source_path)?;
        if source_sha256 != assignment.source_sha256 {
            return Err(format!("source SHA-256 drift for {key}"));
        }
        let source = SourceIdentity {
            corpus: assignment.corpus.clone(),
            file: assignment.file.clone(),
            family: assignment.family,
            source_extension: assignment.source_extension.clone(),
            source_bytes: assignment.source_bytes,
            source_sha256: assignment.source_sha256.clone(),
        };
        let source_file_name = source_path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| format!("source has no UTF-8 file name: {key}"))?;
        let requested = assignment.requested.to_pdf_options(&key, source_file_name);
        let resolved = resolve_pdf_options(assignment.family.document_kind(), &requested).map_err(
            |error| format!("requested configuration no longer resolves for {key}: {error}"),
        )?;
        let effective = CampaignPdfOptions::from_effective(&resolved.effective)?;
        let adjustments = resolved
            .adjustments
            .iter()
            .map(|adjustment| CampaignAdjustment {
                feature: adjustment.feature.to_string(),
                reason: adjustment.reason.to_string(),
            })
            .collect::<Vec<_>>();
        if effective != assignment.effective || adjustments != assignment.adjustments {
            return Err(format!("resolved configuration drift for {key}"));
        }
        let expected_configuration = configuration_id(
            &source,
            &assignment.requested,
            &assignment.effective,
            &assignment.adjustments,
            &assignment.office,
            &assignment.reference_environment_id,
            &assignment.reference_time_zone,
        )?;
        if expected_configuration != assignment.configuration_id {
            return Err(format!("configuration identity drift for {key}"));
        }
        validate_office_options(assignment)?;
        *family_assignments
            .entry(assignment.family.as_str().to_string())
            .or_insert(0) += 1;
        if assignment.pilot_300 {
            *pilot_family_assignments
                .entry(assignment.family.as_str().to_string())
                .or_insert(0) += 1;
        }
    }
    if format == OfficeSourceFormat::Binary {
        let expected = collect_campaign_sources(root, format)?
            .into_iter()
            .map(|source| source.key())
            .collect::<BTreeSet<_>>();
        if sources != expected {
            return Err("binary Office plan differs from the corpus inventory".into());
        }
    }
    for family in OfficeFamily::ALL {
        let pilot = pilot_family_assignments
            .get(family.as_str())
            .copied()
            .unwrap_or_default();
        if pilot != PILOT_PER_FAMILY {
            return Err(format!(
                "pilot selection has {pilot} {} assignments, expected {PILOT_PER_FAMILY}",
                family.as_str()
            ));
        }
    }
    Ok(PlanValidationSummary {
        assignments: assignments.len(),
        pilot_assignments: assignments
            .iter()
            .filter(|assignment| assignment.pilot_300)
            .count(),
        family_assignments,
        pilot_family_assignments,
    })
}

fn validate_office_options(assignment: &CampaignAssignment) -> Result<(), String> {
    let options = &assignment.office;
    if options.update_fields_at_print != assignment.effective.update_fields_at_print
        || (assignment.family != OfficeFamily::Word && options.update_fields_at_print.is_some())
    {
        return Err(format!(
            "Office/candidate print field update mismatch for {}",
            assignment.source_key()
        ));
    }
    if options.print_hidden_text != assignment.effective.print_hidden_text
        || (assignment.family != OfficeFamily::Word && options.print_hidden_text.is_some())
    {
        return Err(format!(
            "Office/candidate hidden text print option mismatch for {}",
            assignment.source_key()
        ));
    }
    if (options.page_from, options.page_to)
        != office_page_range(assignment.effective.page_range.as_deref())?
    {
        return Err(format!(
            "Office/candidate page range mismatch for {}",
            assignment.source_key()
        ));
    }
    if options.candidate_optimize_for().is_none() {
        return Err(format!(
            "invalid Office quality for {}",
            assignment.source_key()
        ));
    }
    if options.page_from.is_some() != options.page_to.is_some()
        || options
            .page_from
            .zip(options.page_to)
            .is_some_and(|(from, to)| from == 0 || to < from)
    {
        return Err(format!(
            "invalid Office page range for {}",
            assignment.source_key()
        ));
    }
    match assignment.family {
        OfficeFamily::Word => {
            if !matches!(
                options.bookmarks.as_str(),
                "none" | "headings" | "word-bookmarks"
            ) || options.print_hidden_slides
            {
                return Err(format!(
                    "invalid Word Office options for {}",
                    assignment.source_key()
                ));
            }
        }
        OfficeFamily::Excel => {
            if options.bookmarks != "none"
                || options.pdf_a_1
                || !options.tagged_pdf
                || !options.bitmap_missing_fonts
                || options.print_hidden_slides
            {
                return Err(format!(
                    "invalid Excel Office options for {}",
                    assignment.source_key()
                ));
            }
        }
        OfficeFamily::PowerPoint => {
            if options.bookmarks != "none" {
                return Err(format!(
                    "invalid PowerPoint Office options for {}",
                    assignment.source_key()
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ObservedPdfFacts {
    pub header_version: String,
    pub page_count: u32,
    pub tagged_pdf: bool,
    pub has_outlines: bool,
    pub pdf_a_part: Option<u32>,
    pub pdf_a_conformance: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CampaignConversionRecord {
    pub schema_version: u32,
    pub campaign_id: String,
    pub assignment_algorithm: String,
    pub file: String,
    pub family: OfficeFamily,
    pub source_extension: String,
    pub source_bytes: u64,
    pub source_sha256: String,
    pub configuration_id: String,
    pub requested: CampaignPdfOptions,
    pub effective: CampaignPdfOptions,
    pub adjustments: Vec<CampaignAdjustment>,
    pub office_options: OfficeExportOptions,
    pub status: String,
    pub reference_engine: String,
    pub environment_id: String,
    pub application: String,
    pub application_version: String,
    pub application_build: String,
    pub output: String,
    pub output_bytes: u64,
    pub output_sha256: String,
    pub observed_pdf: Option<ObservedPdfFacts>,
    pub render_environment: Option<OfficeRenderEnvironment>,
    pub converted_at_utc: String,
    pub elapsed_ms: u64,
    pub attempts: u32,
    #[serde(default)]
    pub annotations: Vec<serde_json::Value>,
    pub failure_class: String,
    pub error_code: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CampaignConversionSummary {
    pub selected: usize,
    pub converted: usize,
    pub failed: usize,
    pub timed_out: usize,
    pub skipped: usize,
    pub attempts: usize,
    pub family_statuses: BTreeMap<String, BTreeMap<String, usize>>,
    pub environment_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProbeResult {
    schema_version: u32,
    file: String,
    application: String,
    application_version: String,
    application_build: String,
    options: OfficeExportOptions,
    environment: OfficeRenderEnvironment,
    source_sha256: String,
    output: String,
    output_bytes: u64,
    output_sha256: String,
    elapsed_ms: u64,
}

#[derive(Serialize)]
struct ProbePlanRecord<'a> {
    schema_version: u32,
    file: String,
    options: &'a OfficeExportOptions,
    environment: OfficeEnvironmentRequest,
}

#[derive(Deserialize)]
struct EnvironmentDocument {
    environment_id: String,
}

struct PendingConversion {
    assignment: CampaignAssignment,
    attempt: u32,
    elapsed_ms: u64,
}

struct RunningConversion {
    child: Child,
    pending: PendingConversion,
    started: Instant,
    worker_root: PathBuf,
    result_path: PathBuf,
    pdf_path: PathBuf,
    process_id_path: PathBuf,
}

enum ConversionAttempt {
    Converted(Box<ProbeResult>, Vec<u8>),
    Failed(String),
    TimedOut(String),
}

pub fn convert_campaign(
    root: &Path,
    plan_path: &Path,
    pwsh: &str,
    selection: &CampaignAuditSelection,
    jobs: usize,
    timeout: Duration,
    max_attempts: u32,
) -> Result<CampaignConversionSummary, String> {
    if jobs != 1 || max_attempts == 0 {
        return Err(
            "Office environment conversion requires --jobs 1 and positive max attempts".to_string(),
        );
    }
    let assignments = read_plan(plan_path)?;
    let format = OfficeSourceFormat::from_assignments(&assignments)?;
    validate_assignments(root, &assignments)?;
    let selected = select_audit_assignments(assignments, selection)?;

    let conversion_root = root.join(format.directory());
    fs::create_dir_all(&conversion_root).map_err(|error| {
        format!(
            "could not create conversion root {}: {error}",
            conversion_root.display()
        )
    })?;
    let probe_script = root.join("scripts/probe_office_pdf_options.ps1");
    let environment_script = root.join("scripts/probe_office_pdf_campaign_environment.ps1");
    let probe_sha256 = sha256_file(&probe_script)?;
    let work_root = PathBuf::from(format!(
        "/tmp/ooxmlsdk-office-pdf-campaign-{}",
        std::process::id()
    ));
    if work_root.exists() {
        let preserved = PathBuf::from(format!(
            "/tmp/ooxmlsdk-preserved-office-pdf-campaign-{}-{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        ));
        fs::rename(&work_root, &preserved).map_err(|error| {
            format!(
                "could not preserve stale work root {} as {}: {error}",
                work_root.display(),
                preserved.display()
            )
        })?;
    }
    fs::create_dir_all(&work_root)
        .map_err(|error| format!("could not create {}: {error}", work_root.display()))?;

    let environment_path = work_root.join("environment.json");
    probe_reference_environment(
        pwsh,
        &environment_script,
        &environment_path,
        &probe_sha256,
        format,
    )?;
    let environment_bytes = fs::read(&environment_path)
        .map_err(|error| format!("could not read {}: {error}", environment_path.display()))?;
    let environment: EnvironmentDocument = serde_json::from_slice(&environment_bytes)
        .map_err(|error| format!("invalid {}: {error}", environment_path.display()))?;
    if environment.environment_id.len() != 64 {
        return Err("reference environment id is not a SHA-256 value".to_string());
    }

    let mut records = read_conversion_records_from(&conversion_root)?;
    let registered_environments =
        crate::office_reference_environment::ReferenceEnvironments::load_for(root, format)?;
    let promoted_environment_path = conversion_root.join("environment.json");
    if promoted_environment_path.exists() {
        let promoted_environment_bytes = fs::read(&promoted_environment_path).map_err(|error| {
            format!(
                "could not read promoted environment {}: {error}",
                promoted_environment_path.display()
            )
        })?;
        let promoted_environment: EnvironmentDocument =
            serde_json::from_slice(&promoted_environment_bytes).map_err(|error| {
                format!(
                    "invalid promoted environment {}: {error}",
                    promoted_environment_path.display()
                )
            })?;
        if promoted_environment.environment_id != environment.environment_id {
            return Err(format!(
                "refusing to replace reference environment: existing={}, current={}",
                promoted_environment.environment_id, environment.environment_id
            ));
        }
    } else {
        promote_bytes(&promoted_environment_path, &environment_bytes)?;
    }

    let mut pending = VecDeque::new();
    let mut skipped = 0;
    for assignment in selected {
        let key = (assignment.corpus.clone(), assignment.file.clone());
        if let Some(record) = records.get(&key) {
            validate_conversion_record(&assignment, record)?;
            validate_audit_reference_environment(&registered_environments, record)?;
            if record.status == "converted" {
                let output = conversion_root
                    .join(&assignment.corpus)
                    .join(&record.output);
                let bytes = fs::read(&output).map_err(|error| {
                    format!(
                        "could not read existing golden {}: {error}",
                        output.display()
                    )
                })?;
                if bytes.len() as u64 != record.output_bytes
                    || sha256_bytes(&bytes) != record.output_sha256
                {
                    return Err(format!(
                        "existing golden identity drift for {}",
                        assignment.source_key()
                    ));
                }
            }
            skipped += 1;
            continue;
        }
        if assignment.reference_environment_id != environment.environment_id {
            return Err("pending assignment requires its registered recovery adapter".into());
        }
        pending.push_back(PendingConversion {
            assignment,
            attempt: 1,
            elapsed_ms: 0,
        });
    }

    let corpus_path = windows_path(&root.join("corpus"))?;
    let probe_script_path = windows_path(&root.join("scripts/invoke_office_pdf_worker.ps1"))?;
    let mut running = Vec::<RunningConversion>::new();
    let mut attempts = 0;
    while !pending.is_empty() || !running.is_empty() {
        let mut deferred = VecDeque::new();
        while running.len() < jobs {
            let Some(task) = pending.pop_front() else {
                break;
            };
            if running
                .iter()
                .any(|worker| worker.pending.assignment.family == task.assignment.family)
            {
                deferred.push_back(task);
                continue;
            }
            attempts += 1;
            running.push(spawn_conversion_worker(
                pwsh,
                &probe_script_path,
                &corpus_path,
                &work_root,
                task,
                timeout,
            )?);
        }
        pending.extend(deferred);
        if running.is_empty() {
            return Err("conversion scheduler made no progress".to_string());
        }

        let mut index = 0;
        while index < running.len() {
            let status = running[index]
                .child
                .try_wait()
                .map_err(|error| format!("could not poll Office worker: {error}"))?;
            let attempt = if let Some(status) = status {
                let worker = running.swap_remove(index);
                let success = status.success();
                if !success {
                    stop_office_process(pwsh, &worker.process_id_path);
                    restore_worker_environment(pwsh, &probe_script_path, &worker.worker_root)?;
                }
                finish_conversion_worker(worker, success, status.code() == Some(124))?
            } else if running[index].started.elapsed() >= timeout + Duration::from_secs(30) {
                let mut worker = running.swap_remove(index);
                let _ = worker.child.kill();
                let _ = worker.child.wait();
                stop_office_process(pwsh, &worker.process_id_path);
                let child_id = worker.worker_root.join("controller-child-process-id.txt");
                stop_office_process(pwsh, &child_id);
                restore_worker_environment(pwsh, &probe_script_path, &worker.worker_root)?;
                finish_conversion_worker(worker, false, true)?
            } else {
                index += 1;
                continue;
            };
            let (mut task, outcome) = attempt;
            match outcome {
                ConversionAttempt::Converted(result, pdf) => {
                    let record = converted_record(
                        root,
                        &task.assignment,
                        &environment.environment_id,
                        task.attempt,
                        task.elapsed_ms,
                        *result,
                        &pdf,
                    )?;
                    records.insert(
                        (task.assignment.corpus.clone(), task.assignment.file.clone()),
                        record,
                    );
                    write_conversion_manifests_to(&conversion_root, &records)?;
                    println!(
                        "converted|{}|{}|attempt={}",
                        task.assignment.family,
                        task.assignment.source_key(),
                        task.attempt
                    );
                }
                ConversionAttempt::Failed(message) | ConversionAttempt::TimedOut(message)
                    if task.attempt < max_attempts =>
                {
                    println!(
                        "retry|{}|{}|attempt={}|{}",
                        task.assignment.family,
                        task.assignment.source_key(),
                        task.attempt,
                        one_line(&message)
                    );
                    task.attempt += 1;
                    pending.push_back(task);
                }
                ConversionAttempt::Failed(message) => {
                    let failure_class = if message.starts_with("invalid Office PDF:") {
                        "invalid-pdf-output"
                    } else {
                        "office-conversion-error"
                    };
                    let record = failed_record(
                        &task.assignment,
                        &environment.environment_id,
                        "failed",
                        failure_class,
                        task.attempt,
                        task.elapsed_ms,
                        message,
                    );
                    records.insert(
                        (task.assignment.corpus.clone(), task.assignment.file.clone()),
                        record,
                    );
                    write_conversion_manifests_to(&conversion_root, &records)?;
                    println!(
                        "failed|{}|{}",
                        task.assignment.family,
                        task.assignment.source_key()
                    );
                }
                ConversionAttempt::TimedOut(message) => {
                    let record = failed_record(
                        &task.assignment,
                        &environment.environment_id,
                        "timeout",
                        "office-timeout",
                        task.attempt,
                        task.elapsed_ms,
                        message,
                    );
                    records.insert(
                        (task.assignment.corpus.clone(), task.assignment.file.clone()),
                        record,
                    );
                    write_conversion_manifests_to(&conversion_root, &records)?;
                    println!(
                        "timeout|{}|{}",
                        task.assignment.family,
                        task.assignment.source_key()
                    );
                }
            }
        }
        thread::sleep(Duration::from_millis(100));
    }

    summarize_conversions(
        root,
        plan_path,
        selection,
        skipped,
        attempts,
        environment.environment_id,
    )
}

pub fn capture_campaign_environment(root: &Path, pwsh: &str) -> Result<(), String> {
    capture_campaign_environment_for(root, pwsh, OfficeSourceFormat::OpenXml)
}

pub fn capture_campaign_environment_for(
    root: &Path,
    pwsh: &str,
    format: OfficeSourceFormat,
) -> Result<(), String> {
    let directory = root.join(format.directory());
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    if !read_conversion_records_from(&directory)?.is_empty() {
        return Err("cannot replace a host capture after conversion receipts exist".into());
    }
    probe_reference_environment(
        pwsh,
        &root.join("scripts/probe_office_pdf_campaign_environment.ps1"),
        &directory.join("environment.json"),
        &sha256_file(&root.join("scripts/probe_office_pdf_options.ps1"))?,
        format,
    )
}

fn restore_worker_environment(pwsh: &str, script: &str, worker_root: &Path) -> Result<(), String> {
    let snapshot = windows_path(&worker_root.join("office-language-snapshot.json"))?;
    let output = Command::new(pwsh)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script,
            "-RestoreSnapshot",
            &snapshot,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "Office environment restoration failed: {}",
            command_output_message(&output.stdout, &output.stderr)
        ));
    }
    Ok(())
}

fn probe_reference_environment(
    pwsh: &str,
    script: &Path,
    output_path: &Path,
    probe_script_sha256: &str,
    format: OfficeSourceFormat,
) -> Result<(), String> {
    let script = windows_path(script)?;
    let output_path = windows_path(output_path)?;
    let output = Command::new(pwsh)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            &script,
            "-OutputPath",
            &output_path,
            "-ProbeScriptSha256",
            probe_script_sha256,
            "-CampaignId",
            format.campaign_id(),
        ])
        .output()
        .map_err(|error| format!("could not start PowerShell environment probe: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "PowerShell environment probe failed: {}",
            command_output_message(&output.stdout, &output.stderr)
        ));
    }
    Ok(())
}

fn spawn_conversion_worker(
    pwsh: &str,
    probe_script_path: &str,
    corpus_path: &str,
    work_root: &Path,
    pending: PendingConversion,
    timeout: Duration,
) -> Result<RunningConversion, String> {
    let worker_root = work_root.join(format!(
        "{}-attempt-{}",
        pending.assignment.configuration_id, pending.attempt
    ));
    let output_root = worker_root.join("output");
    fs::create_dir_all(&output_root)
        .map_err(|error| format!("could not create {}: {error}", output_root.display()))?;
    let plan_path = worker_root.join("plan.jsonl");
    let process_id_path = worker_root.join("office-process-id.txt");
    write_json_lines(
        &plan_path,
        &[ProbePlanRecord {
            schema_version: 2,
            file: pending.assignment.source_key(),
            options: &pending.assignment.office,
            environment: pending.assignment.environment_request(),
        }],
    )?;
    let plan_path = windows_path(&plan_path)?;
    let output_root_path = windows_path(&output_root)?;
    let process_id_file = windows_path(&process_id_path)?;
    let child = Command::new(pwsh)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            probe_script_path,
            "-CorpusRoot",
            corpus_path,
            "-PlanFile",
            &plan_path,
            "-OutputRoot",
            &output_root_path,
            "-ProcessIdFile",
            &process_id_file,
            "-TimeoutSeconds",
            &timeout.as_secs().to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!(
                "could not start Office worker for {}: {error}",
                pending.assignment.source_key()
            )
        })?;
    Ok(RunningConversion {
        child,
        pending,
        started: Instant::now(),
        result_path: output_root.join("case-000.json"),
        pdf_path: output_root.join("case-000.pdf"),
        process_id_path,
        worker_root,
    })
}

fn finish_conversion_worker(
    worker: RunningConversion,
    success: bool,
    timed_out: bool,
) -> Result<(PendingConversion, ConversionAttempt), String> {
    let RunningConversion {
        child,
        mut pending,
        started,
        worker_root,
        result_path,
        pdf_path,
        process_id_path: _,
    } = worker;
    let output = child.wait_with_output().map_err(|error| {
        format!(
            "could not collect Office worker for {}: {error}",
            pending.assignment.source_key()
        )
    })?;
    pending.elapsed_ms = pending
        .elapsed_ms
        .saturating_add(started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64);
    let message = command_output_message(&output.stdout, &output.stderr);
    let attempt = if timed_out {
        ConversionAttempt::TimedOut(format!(
            "Office worker exceeded its per-source timeout; {message}"
        ))
    } else if !success {
        ConversionAttempt::Failed(message)
    } else {
        let result_bytes = fs::read(&result_path)
            .map_err(|error| format!("could not read {}: {error}", result_path.display()))?;
        let result: ProbeResult = serde_json::from_slice(&result_bytes)
            .map_err(|error| format!("invalid {}: {error}", result_path.display()))?;
        let pdf = fs::read(&pdf_path)
            .map_err(|error| format!("could not read {}: {error}", pdf_path.display()))?;
        match observe_pdf(&pdf) {
            Ok(_) => ConversionAttempt::Converted(Box::new(result), pdf),
            Err(error) => ConversionAttempt::Failed(format!("invalid Office PDF: {error}")),
        }
    };
    let _ = worker_root;
    Ok((pending, attempt))
}

fn converted_record(
    root: &Path,
    assignment: &CampaignAssignment,
    environment_id: &str,
    attempts: u32,
    elapsed_ms: u64,
    result: ProbeResult,
    pdf: &[u8],
) -> Result<CampaignConversionRecord, String> {
    let source_key = assignment.source_key();
    if result.schema_version != 2
        || result.file != source_key
        || result.application != office_application(assignment.family)
        || result.options != assignment.office
        || result.source_sha256 != assignment.source_sha256
        || result.output != "case-000.pdf"
        || result.output_bytes != pdf.len() as u64
        || result.output_sha256 != sha256_bytes(pdf)
        || result.elapsed_ms > elapsed_ms
    {
        return Err(format!("Office probe result drift for {source_key}"));
    }
    result
        .environment
        .validate(&assignment.environment_request())?;
    let observed_pdf = observe_pdf(pdf)?;
    let output = format!("{}.pdf", assignment.file);
    let destination = root
        .join(OfficeSourceFormat::from_extension(&assignment.source_extension).directory())
        .join(&assignment.corpus)
        .join(&output);
    promote_bytes(&destination, pdf)?;
    Ok(CampaignConversionRecord {
        schema_version: CONVERSION_SCHEMA_VERSION,
        campaign_id: assignment.campaign_id.clone(),
        assignment_algorithm: assignment.assignment_algorithm.clone(),
        file: assignment.file.clone(),
        family: assignment.family,
        source_extension: assignment.source_extension.clone(),
        source_bytes: assignment.source_bytes,
        source_sha256: assignment.source_sha256.clone(),
        configuration_id: assignment.configuration_id.clone(),
        requested: assignment.requested.clone(),
        effective: assignment.effective.clone(),
        adjustments: assignment.adjustments.clone(),
        office_options: assignment.office.clone(),
        status: "converted".to_string(),
        reference_engine: "Microsoft Office".to_string(),
        environment_id: environment_id.to_string(),
        application: result.application,
        application_version: result.application_version,
        application_build: result.application_build,
        output,
        output_bytes: pdf.len() as u64,
        output_sha256: sha256_bytes(pdf),
        observed_pdf: Some(observed_pdf),
        render_environment: Some(result.environment),
        converted_at_utc: jiff::Timestamp::now().to_string(),
        elapsed_ms,
        attempts,
        annotations: Vec::new(),
        failure_class: String::new(),
        error_code: String::new(),
        error: String::new(),
    })
}

fn failed_record(
    assignment: &CampaignAssignment,
    environment_id: &str,
    status: &str,
    failure_class: &str,
    attempts: u32,
    elapsed_ms: u64,
    error: String,
) -> CampaignConversionRecord {
    CampaignConversionRecord {
        schema_version: CONVERSION_SCHEMA_VERSION,
        campaign_id: assignment.campaign_id.clone(),
        assignment_algorithm: assignment.assignment_algorithm.clone(),
        file: assignment.file.clone(),
        family: assignment.family,
        source_extension: assignment.source_extension.clone(),
        source_bytes: assignment.source_bytes,
        source_sha256: assignment.source_sha256.clone(),
        configuration_id: assignment.configuration_id.clone(),
        requested: assignment.requested.clone(),
        effective: assignment.effective.clone(),
        adjustments: assignment.adjustments.clone(),
        office_options: assignment.office.clone(),
        status: status.to_string(),
        reference_engine: "Microsoft Office".to_string(),
        environment_id: environment_id.to_string(),
        application: office_application(assignment.family).to_string(),
        application_version: String::new(),
        application_build: String::new(),
        output: String::new(),
        output_bytes: 0,
        output_sha256: String::new(),
        observed_pdf: None,
        render_environment: None,
        converted_at_utc: jiff::Timestamp::now().to_string(),
        elapsed_ms,
        attempts,
        annotations: Vec::new(),
        failure_class: failure_class.to_string(),
        error_code: String::new(),
        error: truncate_message(error),
    }
}

fn observe_pdf(pdf: &[u8]) -> Result<ObservedPdfFacts, String> {
    let header = pdf
        .strip_prefix(b"%PDF-")
        .and_then(|rest| rest.split(|byte| matches!(byte, b'\r' | b'\n')).next())
        .and_then(|version| std::str::from_utf8(version).ok())
        .filter(|version| !version.is_empty())
        .ok_or_else(|| "Office output does not have a valid PDF header".to_string())?;
    let document = lopdf::Document::load_mem(pdf)
        .map_err(|error| format!("Office output is not a readable PDF: {error}"))?;
    let page_count = u32::try_from(document.get_pages().len())
        .map_err(|_| "Office PDF has too many pages".to_string())?;
    if page_count == 0 {
        return Err("Office exported a zero-page PDF".to_string());
    }
    let mut searchable = pdf.to_vec();
    for object in document.objects.values() {
        if let lopdf::Object::Stream(stream) = object
            && let Ok(content) = stream.decompressed_content()
        {
            searchable.extend_from_slice(&content);
        }
    }
    let text = String::from_utf8_lossy(&searchable);
    let tagged_pdf = text.contains("/Marked true") || text.contains("/Marked true/");
    let has_outlines = document
        .catalog()
        .is_ok_and(|catalog| catalog.get(b"Outlines").is_ok());
    let pdf_a_part = xmp_value(&text, "pdfaid:part").and_then(|value| value.parse().ok());
    let pdf_a_conformance = xmp_value(&text, "pdfaid:conformance");
    Ok(ObservedPdfFacts {
        header_version: header.to_string(),
        page_count,
        tagged_pdf,
        has_outlines,
        pdf_a_part,
        pdf_a_conformance,
    })
}

fn xmp_value(text: &str, name: &str) -> Option<String> {
    let start_tag = format!("<{name}>");
    let end_tag = format!("</{name}>");
    if let Some(rest) = text.split_once(&start_tag).map(|(_, rest)| rest)
        && let Some((value, _)) = rest.split_once(&end_tag)
    {
        return Some(value.trim().to_string());
    }
    let attribute = format!("{name}=\"");
    text.split_once(&attribute)
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(value, _)| value.trim().to_string())
}

fn summarize_conversions(
    root: &Path,
    plan_path: &Path,
    selection: &CampaignAuditSelection,
    skipped: usize,
    attempts: usize,
    environment_id: String,
) -> Result<CampaignConversionSummary, String> {
    let assignments = read_plan(plan_path)?;
    let format = OfficeSourceFormat::from_assignments(&assignments)?;
    let selected = select_audit_assignments(assignments, selection)?;
    let records = read_conversion_records_from(&root.join(format.directory()))?;
    let mut converted = 0;
    let mut failed = 0;
    let mut timed_out = 0;
    let mut family_statuses = BTreeMap::<String, BTreeMap<String, usize>>::new();
    for assignment in &selected {
        let key = (assignment.corpus.clone(), assignment.file.clone());
        let record = records
            .get(&key)
            .ok_or_else(|| format!("missing conversion record for {}", assignment.source_key()))?;
        validate_conversion_record(assignment, record)?;
        match record.status.as_str() {
            "converted" => converted += 1,
            "failed" => failed += 1,
            "timeout" => timed_out += 1,
            _ => unreachable!(),
        }
        *family_statuses
            .entry(assignment.family.as_str().to_string())
            .or_default()
            .entry(record.status.clone())
            .or_default() += 1;
    }
    Ok(CampaignConversionSummary {
        selected: selected.len(),
        converted,
        failed,
        timed_out,
        skipped,
        attempts,
        family_statuses,
        environment_id,
    })
}

fn write_conversion_manifests(
    root: &Path,
    records: &BTreeMap<(String, String), CampaignConversionRecord>,
) -> Result<(), String> {
    write_conversion_manifests_to(&root.join(OfficeSourceFormat::OpenXml.directory()), records)
}

fn write_conversion_manifests_to(
    conversion_root: &Path,
    records: &BTreeMap<(String, String), CampaignConversionRecord>,
) -> Result<(), String> {
    let mut corpora = BTreeMap::<String, Vec<&CampaignConversionRecord>>::new();
    for ((corpus, _), record) in records {
        corpora.entry(corpus.clone()).or_default().push(record);
    }
    for (corpus, records) in corpora {
        let path = conversion_root.join(corpus).join("manifest.jsonl");
        write_json_lines(&path, &records)?;
    }
    Ok(())
}

fn promote_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("output has no parent: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    let temporary = path.with_extension(format!(
        "{}.tmp",
        path.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("output")
    ));
    fs::write(&temporary, bytes)
        .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path).map_err(|error| {
        format!(
            "could not promote {} to {}: {error}",
            temporary.display(),
            path.display()
        )
    })
}

fn windows_path(path: &Path) -> Result<String, String> {
    let output = Command::new("wslpath")
        .arg("-w")
        .arg(path)
        .output()
        .map_err(|error| format!("could not run wslpath for {}: {error}", path.display()))?;
    if !output.status.success() {
        return Err(format!(
            "wslpath failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8(output.stdout)
        .map(|path| path.trim().to_string())
        .map_err(|error| format!("wslpath returned non-UTF-8 output: {error}"))
}

fn stop_office_process(pwsh: &str, process_id_path: &Path) {
    let Ok(process_id) = fs::read_to_string(process_id_path) else {
        return;
    };
    let Ok(process_id) = process_id.trim().parse::<u32>() else {
        return;
    };
    let command = format!("Stop-Process -Id {process_id} -Force -ErrorAction SilentlyContinue");
    let _ = Command::new(pwsh)
        .args(["-NoProfile", "-NonInteractive", "-Command", &command])
        .status();
}

fn office_application(family: OfficeFamily) -> &'static str {
    match family {
        OfficeFamily::Word => "Word",
        OfficeFamily::Excel => "Excel",
        OfficeFamily::PowerPoint => "PowerPoint",
    }
}

fn command_output_message(stdout: &[u8], stderr: &[u8]) -> String {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let message = format!("stdout={} stderr={}", stdout.trim(), stderr.trim());
    truncate_message(message)
}

fn truncate_message(mut message: String) -> String {
    const MAX_CHARS: usize = 4_000;
    if message.chars().count() > MAX_CHARS {
        message = message.chars().take(MAX_CHARS).collect();
        message.push('…');
    }
    message
}

fn one_line(message: &str) -> String {
    message.replace(['\r', '\n'], " ")
}

pub fn read_conversion_records(
    root: &Path,
) -> Result<BTreeMap<(String, String), CampaignConversionRecord>, String> {
    read_conversion_records_from(&root.join(OfficeSourceFormat::OpenXml.directory()))
}

fn read_conversion_records_from(
    conversion_root: &Path,
) -> Result<BTreeMap<(String, String), CampaignConversionRecord>, String> {
    let mut records = BTreeMap::new();
    if !conversion_root.is_dir() {
        return Err(format!(
            "configured conversion root does not exist: {}",
            conversion_root.display()
        ));
    }
    for entry in fs::read_dir(conversion_root)
        .map_err(|error| format!("could not scan {}: {error}", conversion_root.display()))?
    {
        let entry = entry.map_err(|error| {
            format!(
                "could not read entry below {}: {error}",
                conversion_root.display()
            )
        })?;
        let manifest_path = entry.path().join("manifest.jsonl");
        if !manifest_path.is_file() {
            continue;
        }
        let corpus = entry
            .file_name()
            .to_str()
            .ok_or_else(|| format!("non-UTF-8 corpus output path {}", entry.path().display()))?
            .to_string();
        let file = File::open(&manifest_path)
            .map_err(|error| format!("could not open {}: {error}", manifest_path.display()))?;
        for (line_index, line) in BufReader::new(file).lines().enumerate() {
            let line = line
                .map_err(|error| format!("could not read {}: {error}", manifest_path.display()))?;
            if line.trim().is_empty() {
                continue;
            }
            let record: CampaignConversionRecord =
                serde_json::from_str(&line).map_err(|error| {
                    format!(
                        "invalid conversion JSON at {}:{}: {error}",
                        manifest_path.display(),
                        line_index + 1
                    )
                })?;
            let key = (corpus.clone(), record.file.clone());
            if records.insert(key.clone(), record).is_some() {
                return Err(format!(
                    "duplicate conversion record for {}/{}",
                    key.0, key.1
                ));
            }
        }
    }
    Ok(records)
}

fn validate_conversion_record(
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> Result<(), String> {
    if record.schema_version != CONVERSION_SCHEMA_VERSION
        || record.campaign_id != assignment.campaign_id
        || record.assignment_algorithm != assignment.assignment_algorithm
        || record.file != assignment.file
        || record.family != assignment.family
        || record.source_extension != assignment.source_extension
        || record.source_bytes != assignment.source_bytes
        || record.source_sha256 != assignment.source_sha256
        || record.configuration_id != assignment.configuration_id
        || record.requested != assignment.requested
        || record.effective != assignment.effective
        || record.adjustments != assignment.adjustments
        || record.office_options != assignment.office
    {
        return Err(format!(
            "conversion record drift for {}",
            assignment.source_key()
        ));
    }
    if record.reference_engine != "Microsoft Office" || record.environment_id.is_empty() {
        return Err(format!(
            "conversion provenance is incomplete for {}",
            assignment.source_key()
        ));
    }
    if record.status == "converted" {
        if record.environment_id != assignment.reference_environment_id
            && !has_exact_reference_revision(assignment, record)
        {
            return Err("conversion host environment differs from its assignment".into());
        }
        record
            .render_environment
            .as_ref()
            .ok_or_else(|| {
                "converted reference lacks actual environment/clock evidence".to_string()
            })?
            .validate(&assignment.environment_request())?;
        if record.output != format!("{}.pdf", assignment.file)
            || record.output_bytes == 0
            || record.output_sha256.len() != 64
            || record.observed_pdf.is_none()
            || record.application_version.is_empty()
        {
            return Err(format!(
                "converted record is incomplete for {}",
                assignment.source_key()
            ));
        }
    } else if !matches!(record.status.as_str(), "failed" | "timeout") {
        return Err(format!(
            "unknown conversion status {:?} for {}",
            record.status,
            assignment.source_key()
        ));
    }
    Ok(())
}

fn has_exact_reference_revision(
    assignment: &CampaignAssignment,
    record: &CampaignConversionRecord,
) -> bool {
    // An explicitly reviewed reference can retain its original requested
    // configuration while recording a newer actual Office environment. The
    // registered environment must additionally approve the exact configuration,
    // source and PDF hashes in validate_audit_reference_environment(). This
    // annotation alone never authorizes an unregistered or different PDF.
    record.annotations.iter().any(|revision| {
        revision["kind"] == "reference-revision"
            && revision["configuration_id"] == assignment.configuration_id
            && revision["previous_environment_id"] == assignment.reference_environment_id
            && revision["environment_id"] == record.environment_id
            && revision["source_sha256"] == record.source_sha256
            && revision["output_sha256"] == record.output_sha256
            && revision["reason"]
                .as_str()
                .is_some_and(|reason| !reason.trim().is_empty())
    })
}

#[derive(Clone, Debug, Deserialize, Serialize)]
struct AuditTask {
    assignment: CampaignAssignment,
    conversion: CampaignConversionRecord,
}

#[derive(Debug, Deserialize, Serialize)]
struct AuditWorkerRequest {
    configuration_id: String,
    task_path: PathBuf,
    result_path: PathBuf,
}

#[derive(Debug, Deserialize, Serialize)]
struct AuditWorkerResponse {
    configuration_id: String,
    error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CampaignAuditRecord {
    pub corpus: String,
    pub file: String,
    pub family: OfficeFamily,
    pub configuration_id: String,
    pub reference_status: String,
    pub verdict: String,
    pub layer: Option<String>,
    pub diagnostic_kind: Option<String>,
    pub page_index: Option<usize>,
    pub line_index: Option<usize>,
    pub elapsed_ms: u128,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CampaignAuditSummary {
    pub assigned: usize,
    pub reference_converted: usize,
    pub reference_failed: usize,
    pub reference_timed_out: usize,
    pub audited: usize,
    pub passed: usize,
    pub failed: usize,
    pub infrastructure_errors: usize,
    pub verdicts: BTreeMap<String, usize>,
    pub layers: BTreeMap<String, usize>,
    pub report_path: String,
}

pub fn audit_campaign_pilot(
    executable: &Path,
    root: &Path,
    plan_path: &Path,
    jobs: usize,
    timeout: Duration,
) -> Result<CampaignAuditSummary, String> {
    audit_campaign(executable, root, plan_path, true, jobs, timeout)
}

pub fn audit_campaign(
    executable: &Path,
    root: &Path,
    plan_path: &Path,
    pilot_only: bool,
    jobs: usize,
    timeout: Duration,
) -> Result<CampaignAuditSummary, String> {
    audit_campaign_selection(
        executable,
        root,
        plan_path,
        if pilot_only {
            CampaignAuditSelection::Pilot
        } else {
            CampaignAuditSelection::Full
        },
        jobs,
        timeout,
    )
}

pub enum CampaignAuditSelection {
    Pilot,
    Full,
    ConfigurationIds(BTreeSet<String>),
}

pub fn read_audit_configuration_ids(path: &Path) -> Result<BTreeSet<String>, String> {
    let file =
        File::open(path).map_err(|error| format!("could not open {}: {error}", path.display()))?;
    parse_audit_configuration_ids(BufReader::new(file))
}

fn parse_audit_configuration_ids(reader: impl BufRead) -> Result<BTreeSet<String>, String> {
    #[derive(Deserialize)]
    struct Identity {
        configuration_id: String,
    }
    let mut ids = BTreeSet::new();
    for (index, line) in reader.lines().enumerate() {
        let line =
            line.map_err(|error| format!("could not read selection line {}: {error}", index + 1))?;
        if line.trim().is_empty() {
            continue;
        }
        let identity: Identity = serde_json::from_str(&line)
            .map_err(|error| format!("invalid selection line {}: {error}", index + 1))?;
        let id = identity.configuration_id;
        if id.len() != 64
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(format!(
                "invalid configuration ID on selection line {}",
                index + 1
            ));
        }
        if !ids.insert(id) {
            return Err(format!(
                "duplicate configuration ID on selection line {}",
                index + 1
            ));
        }
    }
    if ids.is_empty() {
        return Err("audit configuration selection is empty".to_string());
    }
    Ok(ids)
}

fn select_audit_assignments(
    assignments: Vec<CampaignAssignment>,
    selection: &CampaignAuditSelection,
) -> Result<Vec<CampaignAssignment>, String> {
    let expected = match selection {
        CampaignAuditSelection::Pilot => PILOT_ASSIGNMENT_COUNT,
        CampaignAuditSelection::Full => assignments.len(),
        CampaignAuditSelection::ConfigurationIds(ids) => {
            if ids.is_empty() {
                return Err("audit configuration selection is empty".to_string());
            }
            let known = assignments
                .iter()
                .map(|assignment| &assignment.configuration_id)
                .collect::<BTreeSet<_>>();
            if let Some(id) = ids.iter().find(|id| !known.contains(id)) {
                return Err(format!("unknown audit configuration ID: {id}"));
            }
            ids.len()
        }
    };
    let selected = assignments
        .into_iter()
        .filter(|assignment| match selection {
            CampaignAuditSelection::Pilot => assignment.pilot_300,
            CampaignAuditSelection::Full => true,
            CampaignAuditSelection::ConfigurationIds(ids) => {
                ids.contains(&assignment.configuration_id)
            }
        })
        .collect::<Vec<_>>();
    if selected.len() != expected {
        return Err(format!(
            "audit selection contains {} assignments, expected {expected}",
            selected.len()
        ));
    }
    Ok(selected)
}

pub fn audit_campaign_selection(
    executable: &Path,
    root: &Path,
    plan_path: &Path,
    selection: CampaignAuditSelection,
    jobs: usize,
    timeout: Duration,
) -> Result<CampaignAuditSummary, String> {
    if jobs == 0 {
        return Err("audit jobs must be positive".to_string());
    }
    let assignments = read_plan(plan_path)?;
    let format = OfficeSourceFormat::from_assignments(&assignments)?;
    validate_assignments(root, &assignments)?;
    let selected = select_audit_assignments(assignments, &selection)?;
    let expected = selected.len();
    let conversion_root = root.join(format.directory());
    let conversions = read_conversion_records_from(&conversion_root)?;
    let environments =
        crate::office_reference_environment::ReferenceEnvironments::load_for(root, format)?;
    let work_root = match format {
        OfficeSourceFormat::OpenXml => root.join("target/office-pdf-campaign"),
        OfficeSourceFormat::Binary => root.join("target/office-binary-pdf-campaign"),
    };
    let selection_name = match selection {
        CampaignAuditSelection::Pilot => "bootstrap",
        CampaignAuditSelection::Full => "full",
        CampaignAuditSelection::ConfigurationIds(_) => "selected",
    };
    let task_root = work_root.join(format!("{selection_name}-tasks"));
    let result_root = work_root.join(format!("{selection_name}-results"));
    fs::create_dir_all(&task_root)
        .map_err(|error| format!("could not create {}: {error}", task_root.display()))?;
    fs::create_dir_all(&result_root)
        .map_err(|error| format!("could not create {}: {error}", result_root.display()))?;

    let mut records = Vec::with_capacity(expected);
    let mut tasks = Vec::new();
    for assignment in selected {
        let key = (assignment.corpus.clone(), assignment.file.clone());
        let conversion = conversions.get(&key).ok_or_else(|| {
            format!(
                "audit assignment has no terminal conversion record: {}",
                assignment.source_key()
            )
        })?;
        validate_conversion_record(&assignment, conversion)?;
        validate_audit_reference_environment(&environments, conversion)?;
        if conversion.status == "converted" {
            let golden_path = conversion_root
                .join(&assignment.corpus)
                .join(&conversion.output);
            let golden = fs::read(&golden_path).map_err(|error| {
                format!(
                    "could not read configured golden {}: {error}",
                    golden_path.display()
                )
            })?;
            if golden.len() as u64 != conversion.output_bytes
                || sha256_bytes(&golden) != conversion.output_sha256
            {
                return Err(format!(
                    "configured golden identity drift for {}",
                    assignment.source_key()
                ));
            }
            tasks.push(AuditTask {
                assignment,
                conversion: conversion.clone(),
            });
        } else {
            records.push(CampaignAuditRecord {
                corpus: assignment.corpus,
                file: assignment.file,
                family: assignment.family,
                configuration_id: assignment.configuration_id,
                reference_status: conversion.status.clone(),
                verdict: "REFERENCE_FAIL".to_string(),
                layer: None,
                diagnostic_kind: None,
                page_index: None,
                line_index: None,
                elapsed_ms: u128::from(conversion.elapsed_ms),
                message: format!("{}: {}", conversion.failure_class, conversion.error),
            });
        }
    }

    let report_path = work_root.join(format!("{selection_name}-audit.jsonl"));
    // A selected audit can expand from one importer to all Word inputs.
    // Recover missing timings from this campaign's full audit. The selected
    // report still owns every ID that it measured.
    let full_history = matches!(selection, CampaignAuditSelection::ConfigurationIds(_))
        .then(|| work_root.join("full-audit.jsonl"));
    let serial_task_count =
        prioritize_audit_tasks(&mut tasks, &report_path, full_history.as_deref(), timeout);
    let mut pending = tasks
        .into_iter()
        .enumerate()
        .map(|(index, task)| {
            prepare_audit_task(&task_root, &result_root, task, index < serial_task_count)
        })
        .collect::<Result<VecDeque<_>, _>>()?;
    let desired_worker_count = jobs.min(pending.len());
    let initial_worker_count = if serial_task_count == 0 {
        desired_worker_count
    } else {
        1
    };
    eprintln!(
        "audit scheduling: {} tasks, {} workers, {} isolated historical budget overruns",
        pending.len(),
        desired_worker_count,
        serial_task_count,
    );
    let mut serial_tasks_remaining = serial_task_count;
    let mut workers = Vec::with_capacity(desired_worker_count);
    for _ in 0..initial_worker_count {
        match spawn_audit_worker(executable) {
            Ok(worker) => workers.push(worker),
            Err(error) => {
                shutdown_audit_workers(&mut workers, true);
                return Err(error);
            }
        }
    }
    for worker in &mut workers {
        if let Some(task) = pending.pop_front() {
            assign_audit_task(worker, task)?;
        }
    }

    loop {
        if pending.is_empty() && workers.iter().all(|worker| worker.active.is_none()) {
            break;
        }
        let mut index = 0;
        while index < workers.len() {
            match poll_audit_worker(&workers[index], timeout) {
                AuditWorkerEvent::Pending => {}
                AuditWorkerEvent::Completed(response) => {
                    let active = workers[index]
                        .active
                        .take()
                        .expect("completed audit worker must have an active task");
                    let expected_id = &active.task.assignment.configuration_id;
                    let (error, restart) = match response {
                        Ok(response) if response.configuration_id == *expected_id => {
                            (response.error, false)
                        }
                        Ok(response) => (
                            Some(format!(
                                "audit worker response identity mismatch: expected={expected_id}, actual={}",
                                response.configuration_id
                            )),
                            true,
                        ),
                        Err(error) => (Some(error), true),
                    };
                    let constrains_parallelism = active.constrains_parallelism;
                    records.push(finish_audit_worker(active, error)?);
                    if constrains_parallelism {
                        serial_tasks_remaining = serial_tasks_remaining.saturating_sub(1);
                    }
                    if restart {
                        stop_audit_worker(&mut workers[index], true);
                        workers[index] = spawn_audit_worker(executable)?;
                    }
                }
                AuditWorkerEvent::TimedOut => {
                    let active = workers[index]
                        .active
                        .take()
                        .expect("timed-out audit worker must have an active task");
                    let constrains_parallelism = active.constrains_parallelism;
                    records.push(audit_timeout_record(&active, timeout));
                    if constrains_parallelism {
                        serial_tasks_remaining = serial_tasks_remaining.saturating_sub(1);
                    }
                    stop_audit_worker(&mut workers[index], true);
                    workers[index] = spawn_audit_worker(executable)?;
                }
                AuditWorkerEvent::Disconnected => {
                    let active = workers[index]
                        .active
                        .take()
                        .expect("disconnected audit worker must have an active task");
                    let constrains_parallelism = active.constrains_parallelism;
                    records.push(finish_audit_worker(
                        active,
                        Some("audit worker exited before returning a response".to_string()),
                    )?);
                    if constrains_parallelism {
                        serial_tasks_remaining = serial_tasks_remaining.saturating_sub(1);
                    }
                    stop_audit_worker(&mut workers[index], true);
                    workers[index] = spawn_audit_worker(executable)?;
                }
            }
            index += 1;
        }
        if serial_tasks_remaining == 0 {
            while workers.len() < desired_worker_count {
                workers.push(spawn_audit_worker(executable)?);
            }
        }
        for worker in &mut workers {
            if worker.active.is_none()
                && let Some(task) = pending.pop_front()
            {
                assign_audit_task(worker, task)?;
            }
        }
        thread::sleep(AUDIT_WORKER_POLL_INTERVAL);
    }
    shutdown_audit_workers(&mut workers, false);

    records.sort_by(|left, right| {
        (&left.family, &left.corpus, &left.file).cmp(&(&right.family, &right.corpus, &right.file))
    });
    if records.len() != expected {
        return Err(format!(
            "audit accounting drift: got {} records, expected {expected}",
            records.len()
        ));
    }
    write_json_lines(&report_path, &records)?;
    let mut verdicts = BTreeMap::new();
    let mut layers = BTreeMap::new();
    for record in &records {
        *verdicts.entry(record.verdict.clone()).or_insert(0) += 1;
        if let Some(layer) = &record.layer {
            *layers.entry(layer.clone()).or_insert(0) += 1;
        }
    }
    let infrastructure_errors = records
        .iter()
        .filter(|record| record.verdict.starts_with("INFRA_"))
        .count();
    let summary = CampaignAuditSummary {
        assigned: records.len(),
        reference_converted: records
            .iter()
            .filter(|record| record.reference_status == "converted")
            .count(),
        reference_failed: records
            .iter()
            .filter(|record| record.reference_status == "failed")
            .count(),
        reference_timed_out: records
            .iter()
            .filter(|record| record.reference_status == "timeout")
            .count(),
        audited: records
            .iter()
            .filter(|record| matches!(record.verdict.as_str(), "PASS" | "FAIL"))
            .count(),
        passed: records
            .iter()
            .filter(|record| record.verdict == "PASS")
            .count(),
        failed: records
            .iter()
            .filter(|record| record.verdict == "FAIL")
            .count(),
        infrastructure_errors,
        verdicts,
        layers,
        report_path: report_path.display().to_string(),
    };
    let summary_path = work_root.join(format!("{selection_name}-audit-summary.json"));
    write_json(&summary_path, &summary)?;
    if summary.infrastructure_errors != 0 {
        return Err(format!(
            "configured audit had {} infrastructure errors; summary={}",
            summary.infrastructure_errors,
            summary_path.display()
        ));
    }
    Ok(summary)
}

struct PendingAudit {
    task: AuditTask,
    task_path: PathBuf,
    result_path: PathBuf,
    constrains_parallelism: bool,
}

struct RunningAudit {
    started: Instant,
    task: AuditTask,
    result_path: PathBuf,
    constrains_parallelism: bool,
}

struct AuditWorkerProcess {
    child: Option<Child>,
    input: Option<BufWriter<ChildStdin>>,
    responses: mpsc::Receiver<std::result::Result<AuditWorkerResponse, String>>,
    reader: Option<thread::JoinHandle<()>>,
    active: Option<RunningAudit>,
}

enum AuditWorkerEvent {
    Pending,
    Completed(std::result::Result<AuditWorkerResponse, String>),
    TimedOut,
    Disconnected,
}

fn prioritize_audit_tasks(
    tasks: &mut [AuditTask],
    report_path: &Path,
    fallback: Option<&Path>,
    timeout: Duration,
) -> usize {
    let mut history_by_id = BTreeMap::new();
    for path in fallback.into_iter().chain([report_path]) {
        let Ok(file) = File::open(path) else {
            continue;
        };
        for record in BufReader::new(file)
            .lines()
            .map_while(Result::ok)
            .filter_map(|line| serde_json::from_str::<CampaignAuditRecord>(&line).ok())
        {
            // A successful slow case still uses an ordinary worker slot.
            // Isolate only observed timeouts or work already exceeding the
            // current budget. A half-budget heuristic serializes previously
            // passing work and can double a warm full campaign's makespan.
            let isolate =
                record.verdict == "INFRA_TIMEOUT" || record.elapsed_ms >= timeout.as_millis();
            history_by_id.insert(record.configuration_id, (isolate, record.elapsed_ms));
        }
    }
    if history_by_id.is_empty() {
        return 0;
    }
    tasks.sort_by(|left, right| {
        let left_priority = history_by_id
            .get(&left.assignment.configuration_id)
            .copied()
            .unwrap_or_default();
        let right_priority = history_by_id
            .get(&right.assignment.configuration_id)
            .copied()
            .unwrap_or_default();
        right_priority.cmp(&left_priority)
    });
    tasks
        .iter()
        .take_while(|task| {
            history_by_id
                .get(&task.assignment.configuration_id)
                .is_some_and(|(isolate, _)| *isolate)
        })
        .count()
}

fn prepare_audit_task(
    task_root: &Path,
    result_root: &Path,
    task: AuditTask,
    constrains_parallelism: bool,
) -> Result<PendingAudit, String> {
    let stem = &task.assignment.configuration_id;
    let task_path = task_root.join(format!("{stem}.json"));
    let result_path = result_root.join(format!("{stem}.json"));
    write_json(&task_path, &task)?;
    Ok(PendingAudit {
        task,
        task_path,
        result_path,
        constrains_parallelism,
    })
}

fn spawn_audit_worker(executable: &Path) -> Result<AuditWorkerProcess, String> {
    let mut child = Command::new(executable)
        .arg("audit-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| {
            format!(
                "could not start audit worker {}: {error}",
                executable.display()
            )
        })?;
    let input = child
        .stdin
        .take()
        .ok_or_else(|| "audit worker has no stdin pipe".to_string())?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| "audit worker has no stdout pipe".to_string())?;
    let (sender, responses) = mpsc::channel();
    let reader = thread::spawn(move || {
        for (line_index, line) in BufReader::new(output).lines().enumerate() {
            let response = line
                .map_err(|error| format!("could not read audit worker response: {error}"))
                .and_then(|line| {
                    serde_json::from_str(&line).map_err(|error| {
                        format!(
                            "invalid audit worker response line {}: {error}",
                            line_index + 1
                        )
                    })
                });
            let stop = response.is_err();
            if sender.send(response).is_err() || stop {
                break;
            }
        }
    });
    Ok(AuditWorkerProcess {
        child: Some(child),
        input: Some(BufWriter::new(input)),
        responses,
        reader: Some(reader),
        active: None,
    })
}

fn assign_audit_task(worker: &mut AuditWorkerProcess, pending: PendingAudit) -> Result<(), String> {
    if worker.active.is_some() {
        return Err("cannot assign a second task to a busy audit worker".to_string());
    }
    let request = AuditWorkerRequest {
        configuration_id: pending.task.assignment.configuration_id.clone(),
        task_path: pending.task_path,
        result_path: pending.result_path.clone(),
    };
    let input = worker
        .input
        .as_mut()
        .ok_or_else(|| "audit worker stdin is closed".to_string())?;
    serde_json::to_writer(&mut *input, &request)
        .map_err(|error| format!("could not serialize audit worker request: {error}"))?;
    input
        .write_all(b"\n")
        .map_err(|error| format!("could not delimit audit worker request: {error}"))?;
    input
        .flush()
        .map_err(|error| format!("could not flush audit worker request: {error}"))?;
    worker.active = Some(RunningAudit {
        started: Instant::now(),
        task: pending.task,
        result_path: pending.result_path,
        constrains_parallelism: pending.constrains_parallelism,
    });
    Ok(())
}

fn poll_audit_worker(worker: &AuditWorkerProcess, timeout: Duration) -> AuditWorkerEvent {
    let Some(active) = &worker.active else {
        return AuditWorkerEvent::Pending;
    };
    match worker.responses.try_recv() {
        Ok(response) => AuditWorkerEvent::Completed(response),
        Err(mpsc::TryRecvError::Disconnected) => AuditWorkerEvent::Disconnected,
        Err(mpsc::TryRecvError::Empty) if active.started.elapsed() >= timeout => {
            AuditWorkerEvent::TimedOut
        }
        Err(mpsc::TryRecvError::Empty) => AuditWorkerEvent::Pending,
    }
}

fn stop_audit_worker(worker: &mut AuditWorkerProcess, force: bool) {
    worker.input.take();
    if let Some(mut child) = worker.child.take() {
        if force {
            let _ = child.kill();
        }
        let _ = child.wait();
    }
    if let Some(reader) = worker.reader.take() {
        let _ = reader.join();
    }
}

fn shutdown_audit_workers(workers: &mut [AuditWorkerProcess], force: bool) {
    for worker in workers {
        stop_audit_worker(worker, force);
    }
}

fn finish_audit_worker(
    worker: RunningAudit,
    worker_error: Option<String>,
) -> Result<CampaignAuditRecord, String> {
    let result = if let Some(error) = worker_error {
        Err(error)
    } else {
        fs::read(&worker.result_path)
            .map_err(|error| format!("could not read {}: {error}", worker.result_path.display()))
            .and_then(|bytes| {
                serde_json::from_slice(&bytes)
                    .map_err(|error| format!("invalid {}: {error}", worker.result_path.display()))
            })
    };
    result.or_else(|error| {
        Ok(CampaignAuditRecord {
            corpus: worker.task.assignment.corpus,
            file: worker.task.assignment.file,
            family: worker.task.assignment.family,
            configuration_id: worker.task.assignment.configuration_id,
            reference_status: worker.task.conversion.status,
            verdict: "INFRA_WORKER_ERROR".to_string(),
            layer: None,
            diagnostic_kind: None,
            page_index: None,
            line_index: None,
            elapsed_ms: worker.started.elapsed().as_millis(),
            message: error,
        })
    })
}

fn audit_timeout_record(worker: &RunningAudit, timeout: Duration) -> CampaignAuditRecord {
    CampaignAuditRecord {
        corpus: worker.task.assignment.corpus.clone(),
        file: worker.task.assignment.file.clone(),
        family: worker.task.assignment.family,
        configuration_id: worker.task.assignment.configuration_id.clone(),
        reference_status: worker.task.conversion.status.clone(),
        verdict: "INFRA_TIMEOUT".to_string(),
        layer: None,
        diagnostic_kind: None,
        page_index: None,
        line_index: None,
        elapsed_ms: worker.started.elapsed().as_millis(),
        message: format!("candidate audit exceeded {} seconds", timeout.as_secs()),
    }
}

pub fn audit_worker_loop() -> Result<(), String> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut output = BufWriter::new(stdout.lock());
    for (line_index, line) in stdin.lock().lines().enumerate() {
        let line = line.map_err(|error| {
            format!(
                "could not read audit worker request line {}: {error}",
                line_index + 1
            )
        })?;
        let request: AuditWorkerRequest = serde_json::from_str(&line).map_err(|error| {
            format!(
                "invalid audit worker request line {}: {error}",
                line_index + 1
            )
        })?;
        let response = AuditWorkerResponse {
            configuration_id: request.configuration_id,
            error: audit_one_with_artifacts(&request.task_path, &request.result_path, false).err(),
        };
        serde_json::to_writer(&mut output, &response)
            .map_err(|error| format!("could not serialize audit worker response: {error}"))?;
        output
            .write_all(b"\n")
            .map_err(|error| format!("could not delimit audit worker response: {error}"))?;
        output
            .flush()
            .map_err(|error| format!("could not flush audit worker response: {error}"))?;
    }
    Ok(())
}

pub fn audit_one(task_path: &Path, result_path: &Path) -> Result<(), String> {
    audit_one_with_artifacts(task_path, result_path, false)
}

pub fn prepare_audit_one(
    root: &Path,
    plan_path: &Path,
    configuration_id: &str,
    task_path: &Path,
) -> Result<(), String> {
    let assignments = read_plan(plan_path)?;
    let format = OfficeSourceFormat::from_assignments(&assignments)?;
    validate_assignments(root, &assignments)?;
    let assignment = assignments
        .into_iter()
        .find(|assignment| assignment.configuration_id == configuration_id)
        .ok_or_else(|| {
            format!(
                "configured audit plan has no assignment with configuration ID {configuration_id}"
            )
        })?;
    let conversion_root = root.join(format.directory());
    let conversions = read_conversion_records_from(&conversion_root)?;
    let key = (assignment.corpus.clone(), assignment.file.clone());
    let conversion = conversions.get(&key).cloned().ok_or_else(|| {
        format!(
            "configured audit assignment has no terminal conversion record: {}",
            assignment.source_key()
        )
    })?;
    validate_conversion_record(&assignment, &conversion)?;
    let environments =
        crate::office_reference_environment::ReferenceEnvironments::load_for(root, format)?;
    validate_audit_reference_environment(&environments, &conversion)?;
    if conversion.status != "converted" {
        return Err(format!(
            "configured audit assignment has no Office golden: {} ({})",
            assignment.source_key(),
            conversion.status
        ));
    }
    let golden_path = conversion_root
        .join(&assignment.corpus)
        .join(&conversion.output);
    let golden = fs::read(&golden_path).map_err(|error| {
        format!(
            "could not read configured golden {}: {error}",
            golden_path.display()
        )
    })?;
    if golden.len() as u64 != conversion.output_bytes
        || sha256_bytes(&golden) != conversion.output_sha256
    {
        return Err(format!(
            "configured golden identity drift for {}",
            assignment.source_key()
        ));
    }
    write_json(
        task_path,
        &AuditTask {
            assignment,
            conversion,
        },
    )
}

pub fn audit_one_with_artifacts(
    task_path: &Path,
    result_path: &Path,
    write_artifacts: bool,
) -> Result<(), String> {
    audit_one_with_candidate(task_path, result_path, write_artifacts, None)
}

pub fn audit_one_with_candidate(
    task_path: &Path,
    result_path: &Path,
    write_artifacts: bool,
    candidate_path: Option<&Path>,
) -> Result<(), String> {
    if let Some(path) = candidate_path
        && path
            .try_exists()
            .map_err(|error| format!("could not inspect {}: {error}", path.display()))?
    {
        return Err(format!(
            "candidate output already exists: {}",
            path.display()
        ));
    }
    let task_bytes = fs::read(task_path)
        .map_err(|error| format!("could not read audit task {}: {error}", task_path.display()))?;
    let task: AuditTask = serde_json::from_slice(&task_bytes)
        .map_err(|error| format!("invalid audit task {}: {error}", task_path.display()))?;
    let started = Instant::now();
    let assignment = &task.assignment;
    let conversion = &task.conversion;
    validate_conversion_record(assignment, conversion)?;
    if conversion.status != "converted" {
        return Err(format!(
            "audit task does not reference a converted record: {}",
            assignment.source_key()
        ));
    }
    let case = OfficeGoldenCase {
        id: &assignment.configuration_id,
        corpus: &assignment.corpus,
        source: &assignment.file,
        source_sha256: &assignment.source_sha256,
        golden_sha256: &conversion.output_sha256,
        environment_id: &conversion.environment_id,
        ui_language: &assignment.effective.ui_language,
        format_locale: &assignment.effective.format_locale,
    };
    let candidate_options = assignment.reference_pdf_options(conversion)?;
    let mut retained_candidate = None;
    let comparison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compare_office_golden_detailed_with_prevalidated_options(
            case,
            candidate_options,
            VisualTolerance::OFFICE_FIXED_OUTPUT,
            write_artifacts,
            &mut retained_candidate,
        )
    }));
    let result = match comparison {
        Ok(Ok(_)) => CampaignAuditRecord {
            corpus: assignment.corpus.clone(),
            file: assignment.file.clone(),
            family: assignment.family,
            configuration_id: assignment.configuration_id.clone(),
            reference_status: conversion.status.clone(),
            verdict: "PASS".to_string(),
            layer: None,
            diagnostic_kind: None,
            page_index: None,
            line_index: None,
            elapsed_ms: started.elapsed().as_millis(),
            message: String::new(),
        },
        Ok(Err(error)) => audit_failure_record(assignment, conversion, error, started.elapsed()),
        Err(payload) => CampaignAuditRecord {
            corpus: assignment.corpus.clone(),
            file: assignment.file.clone(),
            family: assignment.family,
            configuration_id: assignment.configuration_id.clone(),
            reference_status: conversion.status.clone(),
            verdict: "INFRA_PANIC".to_string(),
            layer: None,
            diagnostic_kind: None,
            page_index: None,
            line_index: None,
            elapsed_ms: started.elapsed().as_millis(),
            message: panic_message(payload),
        },
    };
    write_json(result_path, &result)?;
    if let (Some(path), Some(pdf)) = (candidate_path, retained_candidate) {
        write_new_candidate_pdf(path, &pdf)?;
    }
    Ok(())
}

pub fn render_one_with_task(
    task_path: &Path,
    input_path: &Path,
    output_path: &Path,
) -> Result<(), String> {
    let (family, options) = read_render_options(task_path)?;
    render_probe_pdf(family, options, input_path, output_path)
}

fn read_render_options(task_path: &Path) -> Result<(OfficeFamily, PdfOptions), String> {
    let task_bytes = fs::read(task_path)
        .map_err(|error| format!("could not read audit task {}: {error}", task_path.display()))?;
    let task: AuditTask = serde_json::from_slice(&task_bytes).map_err(|error| {
        format!(
            "could not parse audit task {}: {error}",
            task_path.display()
        )
    })?;
    validate_conversion_record(&task.assignment, &task.conversion)?;
    if task.conversion.status != "converted" {
        return Err(format!(
            "render task does not reference a converted record: {}",
            task.assignment.source_key()
        ));
    }
    let options = task.assignment.reference_pdf_options(&task.conversion)?;
    Ok((task.assignment.family, options))
}

fn render_probe_pdf(
    expected_family: OfficeFamily,
    options: PdfOptions,
    input_path: &Path,
    output_path: &Path,
) -> Result<(), String> {
    let extension = input_path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| format!("minimum input has no extension: {}", input_path.display()))?;
    let family = OfficeFamily::from_extension(&extension)
        .ok_or_else(|| format!("unsupported minimum input extension: {extension}"))?;
    if family != expected_family {
        return Err(format!(
            "minimum input family {family:?} differs from golden family {expected_family:?}"
        ));
    }
    let pdf =
        crate::render::render_fixture_pdf_with_options(input_path, options).map_err(|error| {
            format!(
                "could not render minimum input {}: {error}",
                input_path.display()
            )
        })?;
    write_new_candidate_pdf(output_path, &pdf)
}

/// Render probe inputs in one process so they share the same font cache.
/// Input and output paths are relative to the JSON file unless absolute.
pub fn render_batch_with_task(task_path: &Path, jobs_path: &Path) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Job {
        input: PathBuf,
        output: PathBuf,
    }

    let file = File::open(jobs_path)
        .map_err(|error| format!("could not open {}: {error}", jobs_path.display()))?;
    let jobs: Vec<Job> = serde_json::from_reader(BufReader::new(file))
        .map_err(|error| format!("invalid render jobs {}: {error}", jobs_path.display()))?;
    let root = jobs_path.parent().unwrap_or(Path::new("."));
    let (family, options) = read_render_options(task_path)?;
    for (index, job) in jobs.into_iter().enumerate() {
        render_probe_pdf(
            family,
            options.clone(),
            &root.join(job.input),
            &root.join(job.output),
        )
        .map_err(|error| format!("render job {}: {error}", index + 1))?;
    }
    Ok(())
}

fn write_new_candidate_pdf(path: &Path, pdf: &[u8]) -> Result<(), String> {
    let mut output = File::options()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("could not create {}: {error}", path.display()))?;
    if let Err(error) = output.write_all(pdf) {
        drop(output);
        let _ = fs::remove_file(path);
        return Err(format!("could not write {}: {error}", path.display()));
    }
    Ok(())
}

/// Export Word picture assets without invoking PDF encoding.
pub fn render_native_one_with_task(
    task_path: &Path,
    input_path: &Path,
    output_root: &Path,
    dpi: u32,
) -> Result<(), String> {
    use ooxmlsdk::parts::wordprocessing_document::WordprocessingDocument;
    use ooxmlsdk::sdk::{
        FileFormatVersion, MarkupCompatibilityProcessMode, MarkupCompatibilityProcessSettings,
        OpenSettings,
    };
    use ooxmlsdk_layout::common::DisplayItem;

    if !(200..=1200).contains(&dpi) {
        return Err("native picture density must be between 200 and 1200 DPI".into());
    }
    let task_bytes = fs::read(task_path).map_err(|e| e.to_string())?;
    let task: AuditTask = serde_json::from_slice(&task_bytes).map_err(|e| e.to_string())?;
    validate_conversion_record(&task.assignment, &task.conversion)?;
    if task.assignment.family != OfficeFamily::Word || task.conversion.status != "converted" {
        return Err("native picture realization requires a converted Word task".into());
    }
    let mut options = resolve_pdf_options(
        PdfDocumentKind::Docx,
        &task.assignment.reference_pdf_options(&task.conversion)?,
    )
    .map_err(|e| e.to_string())?
    .into_effective();
    options.source_file_name = input_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned());
    let mut layout_options = options.layout_options();
    layout_options.native_picture_dpi = Some(dpi);
    let source = File::open(input_path).map_err(|e| e.to_string())?;
    let package = WordprocessingDocument::new_with_settings(
        source,
        OpenSettings {
            markup_compatibility_process_settings: MarkupCompatibilityProcessSettings {
                process_mode: MarkupCompatibilityProcessMode::ProcessLoadedPartsOnly,
                target_file_format_version: FileFormatVersion::Microsoft365,
            },
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    // Refuse existing output directories, including partially completed runs.
    fs::create_dir(output_root).map_err(|e| format!("{}: {e}", output_root.display()))?;
    let mut pages = ooxmlsdk_layout::docx::layout_document(&package, &layout_options)
        .map_err(|e| e.to_string())?;
    drop(package);
    let mut assets = Vec::new();
    fn save_assets(
        items: &mut [DisplayItem<'static>],
        page: usize,
        root: &Path,
        assets: &mut Vec<serde_json::Value>,
        dpi: u32,
    ) -> Result<(), String> {
        for item in items {
            match item {
                DisplayItem::Group(group) => {
                    save_assets(&mut group.items, page, root, assets, dpi)?
                }
                DisplayItem::Image(image) if image.bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
                    let decoded =
                        image::load_from_memory(&image.bytes).map_err(|e| e.to_string())?;
                    let realized_dpi = [
                        f64::from(decoded.width()) * 72.0 / f64::from(image.bounds.size.width.0),
                        f64::from(decoded.height()) * 72.0 / f64::from(image.bounds.size.height.0),
                    ];
                    if realized_dpi
                        .iter()
                        .any(|v| !v.is_finite() || (*v - f64::from(dpi)).abs() > 0.01)
                    {
                        return Err(format!(
                            "native source did not realize requested {dpi} DPI: {realized_dpi:?}"
                        ));
                    }
                    let mut offset: usize = 8;
                    while offset + 12 <= image.bytes.len() {
                        let length = u32::from_be_bytes(
                            image.bytes[offset..offset + 4]
                                .try_into()
                                .map_err(|_| "invalid PNG chunk")?,
                        ) as usize;
                        let kind = &image.bytes[offset + 4..offset + 8];
                        if [b"oxPr", b"oxEr", b"oxMr", b"oxSr"]
                            .iter()
                            .any(|k| kind == *k)
                        {
                            return Err(
                                "native asset still requires deferred PDF-layer composition".into(),
                            );
                        }
                        offset = offset
                            .checked_add(length)
                            .and_then(|v| v.checked_add(12))
                            .filter(|v| *v <= image.bytes.len())
                            .ok_or("invalid PNG chunk extent")?;
                    }
                    let file = format!("asset-{:03}.png", assets.len());
                    let path = root.join(&file);
                    fs::write(&path, &image.bytes).map_err(|e| e.to_string())?;
                    let reloaded = fs::read(&path).map_err(|e| e.to_string())?;
                    if reloaded.as_slice() != image.bytes.as_ref() {
                        return Err("saved native image changed before replay".into());
                    }
                    assets.push(serde_json::json!({
                        "file": file, "page": page, "sha256": sha256_bytes(&reloaded),
                        "width_px": decoded.width(), "height_px": decoded.height(),
                        "realized_dpi": realized_dpi,
                        "content_type": image.content_type,
                        "bounds_pt": [image.bounds.origin.x.0, image.bounds.origin.y.0,
                            image.bounds.size.width.0, image.bounds.size.height.0],
                    }));
                    image.bytes = reloaded.into();
                }
                _ => {}
            }
        }
        Ok(())
    }
    for (page, display) in pages.pages.iter_mut().enumerate() {
        save_assets(&mut display.items, page, output_root, &mut assets, dpi)?;
    }
    if assets.is_empty() {
        return Err("native realization produced no PNG assets".into());
    }
    write_json(
        &output_root.join("manifest.json"),
        &serde_json::json!({
            "schema_version": 1, "configuration_id": task.assignment.configuration_id,
            "task_sha256": sha256_bytes(&task_bytes), "input_sha256": sha256_file(input_path)?,
            "office_options": task.conversion.office_options,
            "requested_working_dpi": dpi, "assets": assets,
            "scope": "Full native PNG assets at verified requested density. No PDF/JPEG encoding, deferred PDF layers, or post-render enlargement. Shared geometry and effect implementations; explicit native output profile.",
        }),
    )
}

fn audit_failure_record(
    assignment: &CampaignAssignment,
    conversion: &CampaignConversionRecord,
    error: crate::OfficeGoldenFailure,
    elapsed: Duration,
) -> CampaignAuditRecord {
    CampaignAuditRecord {
        corpus: assignment.corpus.clone(),
        file: assignment.file.clone(),
        family: assignment.family,
        configuration_id: assignment.configuration_id.clone(),
        reference_status: conversion.status.clone(),
        verdict: "FAIL".to_string(),
        layer: Some(error.layer.as_str().to_string()),
        diagnostic_kind: Some(error.diagnostic_kind.as_str().to_string()),
        page_index: error.page_index,
        line_index: error.line_index,
        elapsed_ms: elapsed.as_millis(),
        message: error.message,
    }
}

fn panic_message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|value| (*value).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "audit worker panicked with a non-string payload".to_string())
}

fn validate_audit_reference_environment(
    environments: &crate::office_reference_environment::ReferenceEnvironments,
    conversion: &CampaignConversionRecord,
) -> Result<(), String> {
    let environment = environments.get(
        &conversion.environment_id,
        &conversion.configuration_id,
        &conversion.source_sha256,
        &conversion.output_sha256,
    )?;
    if conversion
        .annotations
        .iter()
        .any(|annotation| annotation["kind"] == "reference-revision")
        && !environment.is_scoped_revision()
    {
        return Err(
            "reviewed reference revision requires an exact scoped environment approval".into(),
        );
    }
    let version_components = environment.office_version.split('.').collect::<Vec<_>>();
    let expected_build = match conversion.family {
        OfficeFamily::Word => version_components.get(..3).map(|parts| parts.join(".")),
        OfficeFamily::Excel | OfficeFamily::PowerPoint => {
            version_components.get(2).map(|part| (*part).to_string())
        }
    };
    if conversion.status == "converted"
        && expected_build.as_deref() != Some(conversion.application_build.as_str())
    {
        return Err(format!(
            "Office build mismatch for {}: receipt={}, environment={}",
            conversion.configuration_id, conversion.application_build, environment.office_version
        ));
    }
    Ok(())
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let temporary = path.with_extension("json.tmp");
    let file = File::create(&temporary)
        .map_err(|error| format!("could not create {}: {error}", temporary.display()))?;
    serde_json::to_writer_pretty(BufWriter::new(file), value)
        .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path).map_err(|error| {
        format!(
            "could not promote {} to {}: {error}",
            temporary.display(),
            path.display()
        )
    })
}

fn write_json_lines(path: &Path, values: &[impl Serialize]) -> Result<(), String> {
    let temporary = path.with_extension("jsonl.tmp");
    let file = File::create(&temporary)
        .map_err(|error| format!("could not create {}: {error}", temporary.display()))?;
    let mut writer = BufWriter::new(file);
    for value in values {
        serde_json::to_writer(&mut writer, value)
            .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
        writer
            .write_all(b"\n")
            .map_err(|error| format!("could not write {}: {error}", temporary.display()))?;
    }
    writer
        .flush()
        .map_err(|error| format!("could not flush {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path).map_err(|error| {
        format!(
            "could not promote {} to {}: {error}",
            temporary.display(),
            path.display()
        )
    })
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|error| format!("could not open {}: {error}", path.display()))?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn sha256_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_print_options_round_trip_without_changing_legacy_assignments() {
        let root = crate::workspace_root();
        let mut assignment = read_plan(&root.join("corpus_pdf_conv/plan.jsonl"))
            .unwrap()
            .into_iter()
            .find(|value| value.family == OfficeFamily::Word)
            .unwrap();
        let legacy = serde_json::to_value(&assignment).unwrap();
        for section in ["requested", "effective", "office"] {
            assert!(legacy[section].get("update_fields_at_print").is_none());
            assert!(legacy[section].get("print_hidden_text").is_none());
        }
        for enabled in [false, true] {
            assignment.requested.update_fields_at_print = Some(enabled);
            assignment.effective.update_fields_at_print = Some(enabled);
            assignment.office.update_fields_at_print = Some(enabled);
            assignment.requested.print_hidden_text = Some(!enabled);
            assignment.effective.print_hidden_text = Some(!enabled);
            assignment.office.print_hidden_text = Some(!enabled);
            validate_office_options(&assignment).unwrap();
            assert_eq!(
                assignment
                    .requested_pdf_options()
                    .unwrap()
                    .update_fields_at_print,
                Some(enabled)
            );
            assert_eq!(
                assignment
                    .requested_pdf_options()
                    .unwrap()
                    .print_hidden_text,
                Some(!enabled)
            );
            let round_trip: CampaignAssignment =
                serde_json::from_value(serde_json::to_value(&assignment).unwrap()).unwrap();
            assert_eq!(round_trip, assignment);
            assignment.office.print_hidden_text = Some(enabled);
            assert!(validate_office_options(&assignment).is_err());
            assignment.office.print_hidden_text = Some(!enabled);
            assignment.office.update_fields_at_print = Some(!enabled);
            assert!(validate_office_options(&assignment).is_err());
        }
    }

    #[test]
    fn audit_history_keeps_passed_slow_cases_parallel() {
        let root = crate::workspace_root();
        let conversions = read_conversion_records(&root).unwrap();
        let tasks = generate_campaign_assignments(&root)
            .unwrap()
            .into_iter()
            .filter_map(|assignment| {
                let conversion =
                    conversions.get(&(assignment.corpus.clone(), assignment.file.clone()))?;
                (conversion.status == "converted").then(|| AuditTask {
                    assignment,
                    conversion: conversion.clone(),
                })
            })
            .take(4)
            .collect::<Vec<_>>();
        assert_eq!(tasks.len(), 4);
        let record = |index: usize, verdict: &str, elapsed_ms| CampaignAuditRecord {
            corpus: tasks[index].assignment.corpus.clone(),
            file: tasks[index].assignment.file.clone(),
            family: tasks[index].assignment.family,
            configuration_id: tasks[index].assignment.configuration_id.clone(),
            reference_status: "converted".into(),
            verdict: verdict.into(),
            layer: None,
            diagnostic_kind: None,
            page_index: None,
            line_index: None,
            elapsed_ms,
            message: String::new(),
        };
        let history = std::env::temp_dir().join(format!(
            "ooxmlsdk-audit-history-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let order = |tasks: &[AuditTask]| {
            tasks
                .iter()
                .map(|task| task.assignment.configuration_id.clone())
                .collect::<Vec<_>>()
        };
        let mut records = vec![
            record(0, "PASS", 165_000),
            record(1, "FAIL", 100_000),
            record(2, "PASS", 20_000),
        ];
        write_json_lines(&history, &records).unwrap();
        let mut scheduled = tasks.iter().rev().cloned().collect::<Vec<_>>();
        assert_eq!(
            prioritize_audit_tasks(&mut scheduled, &history, None, Duration::from_secs(180)),
            0,
            "a previous PASS below the real deadline must not reduce worker concurrency",
        );
        assert_eq!(order(&scheduled), order(&tasks));

        // A timeout remains isolated even when the next campaign raises its
        // budget; ordinary successful work keeps longest-first ordering.
        records[2] = record(2, "INFRA_TIMEOUT", 120_000);
        write_json_lines(&history, &records).unwrap();
        assert_eq!(
            prioritize_audit_tasks(&mut scheduled, &history, None, Duration::from_secs(180)),
            1,
        );
        assert_eq!(
            order(&scheduled),
            order(&[
                tasks[2].clone(),
                tasks[0].clone(),
                tasks[1].clone(),
                tasks[3].clone(),
            ])
        );

        // Lowering the budget also isolates a measured over-budget PASS.
        assert_eq!(
            prioritize_audit_tasks(&mut scheduled, &history, None, Duration::from_secs(150)),
            2,
        );
        assert_eq!(
            order(&scheduled),
            order(&[
                tasks[0].clone(),
                tasks[2].clone(),
                tasks[1].clone(),
                tasks[3].clone(),
            ])
        );
        // The narrow run omitted task 3. Its full-run timing starts it
        // first, while task 0's newer PASS supersedes the old timeout.
        let full = history.with_extension("full.jsonl");
        write_json_lines(
            &full,
            &[
                record(0, "INFRA_TIMEOUT", 210_000),
                record(3, "PASS", 175_000),
            ],
        )
        .unwrap();
        records[2] = record(2, "PASS", 20_000);
        write_json_lines(&history, &records).unwrap();
        assert_eq!(
            prioritize_audit_tasks(
                &mut scheduled,
                &history,
                Some(&full),
                Duration::from_secs(180)
            ),
            0,
        );
        assert_eq!(
            order(&scheduled),
            order(&[
                tasks[3].clone(),
                tasks[0].clone(),
                tasks[1].clone(),
                tasks[2].clone()
            ])
        );
        fs::remove_file(full).unwrap();
        fs::remove_file(history).unwrap();
    }

    #[test]
    fn functional_coverage_preserves_existing_receipts_and_maps_page_intervals() {
        let root = crate::workspace_root();
        let assignments = generate_campaign_assignments(&root).unwrap();
        assert_eq!(
            assignments
                .iter()
                .filter(|a| !a.pilot_300 && a.office.page_from.is_some())
                .count(),
            9
        );
        let indexed = assignments
            .iter()
            .map(|a| (a.source_key(), a))
            .collect::<BTreeMap<_, _>>();
        for ((corpus, file), record) in read_conversion_records(&root).unwrap() {
            validate_conversion_record(indexed[&format!("{corpus}/{file}")], &record).unwrap();
        }
        for case in functional_coverage().unwrap() {
            let assignment = indexed[&case.source];
            assert!(!assignment.pilot_300);
            assert_eq!(
                assignment
                    .requested_pdf_options()
                    .unwrap()
                    .general
                    .page_range,
                case.page_range
            );
            match case.feature.as_str() {
                "middle-page" => {
                    let from = assignment.office.page_from.unwrap();
                    assert!(from > 1 && from < case.expected_source_pages);
                    assert_eq!(assignment.office.page_to, Some(from));
                }
                "last-page" => {
                    assert_eq!(
                        assignment.office.page_from,
                        Some(case.expected_source_pages)
                    );
                    assert_eq!(assignment.office.page_to, Some(case.expected_source_pages));
                }
                "non-first-page-interval" => {
                    assert_eq!(
                        (assignment.office.page_from, assignment.office.page_to),
                        (Some(2), Some(3))
                    );
                }
                "hidden-slides-included" | "hidden-slides-excluded" => {
                    assert_eq!(
                        (assignment.office.page_from, assignment.office.page_to),
                        (None, None)
                    );
                    assert_eq!(
                        assignment.office.print_hidden_slides,
                        case.feature == "hidden-slides-included"
                    );
                }
                other => panic!("unknown functional coverage feature: {other}"),
            }
            let mut mismatched = assignment.clone();
            mismatched.office.page_from = Some(1);
            mismatched.office.page_to = Some(1);
            assert!(validate_office_options(&mismatched).is_err());
        }
    }

    #[test]
    fn observed_environment_rejects_fallback_and_invalid_clock() {
        let request = OfficeEnvironmentRequest {
            ui_language: "ja-JP".into(),
            format_locale: "zh-CN".into(),
            document_language: "zh-CN".into(),
            time_zone: "Asia/Shanghai".into(),
        };
        let observed = OfficeRenderEnvironment {
            excel_random_values: BTreeMap::new(),
            excel_now_serial_millis: None,
            update_fields_at_print: None,
            print_hidden_text: None,
            ui_language: request.ui_language.clone(),
            format_locale: request.format_locale.clone(),
            document_language: request.document_language.clone(),
            time_zone: request.time_zone.clone(),
            windows_time_zone: "China Standard Time".into(),
            opened_file_path: None,
            user_name: None,
            user_initials: None,
            attached_template_path: None,
            clock: OfficeReferenceClock {
                opened_at_utc: "2026-09-11T06:54:54Z".into(),
                refresh_started_at_utc: "2026-09-11T06:54:55Z".into(),
                refresh_completed_at_utc: "2026-09-11T06:54:56Z".into(),
                export_started_at_utc: "2026-09-11T06:54:57Z".into(),
                export_completed_at_utc: "2026-09-11T06:54:58Z".into(),
            },
        };
        observed.validate(&request).unwrap();
        let mut fallback = observed.clone();
        fallback.ui_language = "zh-CN".into();
        assert!(fallback.validate(&request).is_err());
        let mut wrong_region = observed.clone();
        wrong_region.format_locale = "en-US".into();
        assert!(wrong_region.validate(&request).is_err());
        let mut wrong_zone = observed.clone();
        wrong_zone.time_zone = "UTC".into();
        assert!(wrong_zone.validate(&request).is_err());
        let mut backwards = observed.clone();
        backwards.clock.export_completed_at_utc = observed.clock.opened_at_utc.clone();
        assert!(backwards.validate(&request).is_err());
        let mut missing = serde_json::to_value(&observed).unwrap();
        missing["clock"]
            .as_object_mut()
            .unwrap()
            .remove("refresh_started_at_utc");
        assert!(serde_json::from_value::<OfficeRenderEnvironment>(missing).is_err());
    }

    #[test]
    fn excel_random_draws_replay_only_from_the_recorded_export() {
        let root = crate::workspace_root()
            .join("corpus_pdf_conv/reference-revisions")
            .join("b755dd67509ce487353065e407b9b4cf858d801096d2eb9c34941920e21ef9ee");
        let previous: AuditTask =
            serde_json::from_slice(&fs::read(root.join("previous-task.json")).unwrap()).unwrap();
        let old = &previous.conversion;
        let mut options = PdfOptions::default();
        apply_reference_excel_calculation(
            &mut options,
            OfficeFamily::Excel,
            old,
            old.render_environment.as_ref().unwrap(),
        )
        .unwrap();
        assert!(options.excel_random_values.is_none());
        let review: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("review.json")).unwrap()).unwrap();
        let mut record: CampaignConversionRecord =
            serde_json::from_value(review["revised_conversion"].clone()).unwrap();
        let observed = record.render_environment.as_ref().unwrap();
        apply_reference_excel_calculation(&mut options, OfficeFamily::Excel, &record, observed)
            .unwrap();
        assert!(options.excel_random_values.is_some());
        record.output_sha256 = "0".repeat(64);
        assert!(
            apply_reference_excel_calculation(
                &mut options,
                OfficeFamily::Excel,
                &record,
                record.render_environment.as_ref().unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn registered_environments_match_all_conversion_receipts() {
        let root = crate::workspace_root();
        let environments =
            crate::office_reference_environment::ReferenceEnvironments::load(&root).unwrap();
        let records = read_conversion_records(&root).unwrap();
        assert_eq!(records.len(), EXPECTED_ASSIGNMENT_COUNT);
        for record in records.values() {
            validate_audit_reference_environment(&environments, record).unwrap();
        }
    }

    #[test]
    fn reviewed_reference_revision_preserves_configuration_and_requires_exact_approval() {
        let root = crate::workspace_root();
        let assignments = read_plan(&root.join("corpus_pdf_conv/plan.jsonl")).unwrap();
        let records = read_conversion_records(&root).unwrap();
        let original_environment_id = CampaignHostProfile::load(&root, OfficeSourceFormat::OpenXml)
            .unwrap()
            .id;
        let assignment = assignments
            .iter()
            .find(|assignment| {
                let record = &records[&(assignment.corpus.clone(), assignment.file.clone())];
                record.status == "converted"
                    && record.environment_id == assignment.reference_environment_id
                    && record.environment_id == original_environment_id
            })
            .unwrap();
        let mut revised = records[&(assignment.corpus.clone(), assignment.file.clone())].clone();
        validate_conversion_record(assignment, &revised).unwrap();
        revised.environment_id = "e".repeat(64);
        revised.output_sha256 = "f".repeat(64);
        assert!(validate_conversion_record(assignment, &revised).is_err());
        let revision = serde_json::json!({
            "kind": "reference-revision",
            "configuration_id": assignment.configuration_id,
            "previous_environment_id": assignment.reference_environment_id,
            "environment_id": revised.environment_id,
            "source_sha256": revised.source_sha256,
            "output_sha256": revised.output_sha256,
            "reason": "Reviewed same-source and same-options Office output conflict",
        });
        revised.annotations = vec![revision.clone()];
        validate_conversion_record(assignment, &revised).unwrap();
        for key in [
            "kind",
            "configuration_id",
            "previous_environment_id",
            "environment_id",
            "source_sha256",
            "output_sha256",
            "reason",
        ] {
            let mut mismatched = revised.clone();
            mismatched.annotations[0][key] = serde_json::json!("");
            assert!(
                validate_conversion_record(assignment, &mismatched).is_err(),
                "{key}"
            );
        }
        let environments =
            crate::office_reference_environment::ReferenceEnvironments::load(&root).unwrap();
        assert!(validate_audit_reference_environment(&environments, &revised).is_err());
        let mut unscoped = revised.clone();
        unscoped.environment_id = original_environment_id;
        unscoped.annotations[0]["environment_id"] = serde_json::json!(unscoped.environment_id);
        validate_conversion_record(assignment, &unscoped).unwrap();
        assert!(validate_audit_reference_environment(&environments, &unscoped).is_err());
    }

    #[test]
    fn reference_input_paths_require_the_native_opened_filename() {
        for path in [
            r"C:\Temp\MiXeD.docx",
            r"\\Server\Share\MiXeD.docx",
            "C:/Temp/MiXeD.docx",
        ] {
            validate_reference_opened_file_path(path, "MiXeD.docx").unwrap();
        }
        for path in [
            "",
            "MiXeD.docx",
            r"Temp\MiXeD.docx",
            "/tmp/MiXeD.docx",
            r"C:\Temp\Other.docx",
            "C:\\Temp\\\0MiXeD.docx",
            r"C:\Temp\",
        ] {
            assert!(validate_reference_opened_file_path(path, "MiXeD.docx").is_err());
        }
    }

    #[test]
    fn binary_excel_full_name_distinguishes_unsaved_and_unreported_locations() {
        let root = crate::workspace_root();
        let directory = root.join(OfficeSourceFormat::Binary.directory());
        let assignment = read_plan(&directory.join("plan.jsonl"))
            .unwrap()
            .into_iter()
            .find(|row| row.file == "sc/qa/unit/data/xls/chartx2.xls")
            .unwrap();
        let records = read_conversion_records_from(&directory).unwrap();
        let mut record = records[&(assignment.corpus.clone(), assignment.file.clone())].clone();
        let options = assignment.reference_pdf_options(&record).unwrap();
        assert_eq!(options.source_file_name.as_deref(), Some("chartx21"));
        assert!(options.source_file_path.is_none());
        record.render_environment.as_mut().unwrap().opened_file_path = Some(String::new());
        let unnamed = assignment.reference_pdf_options(&record).unwrap();
        assert_eq!(unnamed.source_file_name.as_deref(), Some("chartx2.xls"));
        assert!(unnamed.source_file_path.is_none());
        for invalid in [
            "other1",
            "chartx2",
            "chartx2.xls",
            r"Temp\chartx21",
            "chartx21/2",
        ] {
            record.render_environment.as_mut().unwrap().opened_file_path = Some(invalid.into());
            assert!(assignment.reference_pdf_options(&record).is_err());
        }
    }

    #[test]
    fn reference_input_context_binds_storage_to_the_original_source_and_output() {
        let root = crate::workspace_root();
        let assignment = read_plan(&root.join("corpus_pdf_conv/plan.jsonl"))
            .unwrap()
            .into_iter()
            .find(|assignment| assignment.file == "sw/qa/extras/ooxmlexport/data/2129393649.docx")
            .unwrap();
        let records = read_conversion_records(&root).unwrap();
        let record = &records[&(assignment.corpus.clone(), assignment.file.clone())];
        let options = assignment.reference_pdf_options(record).unwrap();
        let path = options.source_file_path.as_deref().unwrap();
        assert!(path.ends_with(r"\case-000\2129393649.docx"));
        assert_eq!(options.source_file_name.as_deref(), Some("2129393649.docx"));
        for drift in 0..5 {
            let mut altered = record.clone();
            match drift {
                0 => {
                    altered
                        .render_environment
                        .as_mut()
                        .unwrap()
                        .opened_file_path = None
                }
                1 => {
                    altered
                        .render_environment
                        .as_mut()
                        .unwrap()
                        .opened_file_path = Some(r"C:\Other\2129393649.docx".to_string())
                }
                2 => altered.source_sha256 = "0".repeat(64),
                3 => altered.output_sha256 = "0".repeat(64),
                4 => altered.annotations[0]["sha256"] = serde_json::json!("0".repeat(64)),
                _ => unreachable!(),
            }
            assert!(
                assignment.reference_pdf_options(&altered).is_err(),
                "{drift}"
            );
        }
        let mut legacy = record.clone();
        legacy.render_environment.as_mut().unwrap().opened_file_path = None;
        legacy.annotations.clear();
        assert!(
            assignment
                .reference_pdf_options(&legacy)
                .unwrap()
                .source_file_path
                .is_none()
        );
    }

    #[test]
    fn reference_user_profile_context_is_bound_and_legacy_receipts_stay_unspecified() {
        let root = crate::workspace_root();
        let assignment = read_plan(&root.join("corpus_pdf_conv/plan.jsonl"))
            .unwrap()
            .into_iter()
            .find(|assignment| {
                assignment.file == "sw/qa/extras/ooxmlexport/data/tdf148380_usernameField.docx"
            })
            .unwrap();
        let records = read_conversion_records(&root).unwrap();
        let record = &records[&(assignment.corpus.clone(), assignment.file.clone())];
        let options = assignment.reference_pdf_options(record).unwrap();
        let observed = record.render_environment.as_ref().unwrap();
        assert!(options.field_user_name.is_some());
        assert!(options.field_user_initials.is_some());
        assert_eq!(options.field_user_name, observed.user_name);
        assert_eq!(options.field_user_initials, observed.user_initials);
        for drift in 0..7 {
            let mut altered = record.clone();
            match drift {
                0 => altered.render_environment.as_mut().unwrap().user_name = None,
                1 => {
                    altered.render_environment.as_mut().unwrap().user_initials =
                        Some("other".into())
                }
                2 => altered.source_sha256 = "0".repeat(64),
                3 => altered.output_sha256 = "0".repeat(64),
                4 => altered.annotations[0]["sha256"] = serde_json::json!("0".repeat(64)),
                5 => altered.annotations.push(altered.annotations[0].clone()),
                6 => altered.annotations[0]["path"] = serde_json::json!("other.json"),
                _ => unreachable!(),
            }
            assert!(
                assignment.reference_pdf_options(&altered).is_err(),
                "{drift}"
            );
        }
        let mut legacy = record.clone();
        legacy.annotations.clear();
        let observed = legacy.render_environment.as_mut().unwrap();
        observed.user_name = None;
        observed.user_initials = None;
        let options = assignment.reference_pdf_options(&legacy).unwrap();
        assert_eq!(options.field_user_name, None);
        assert_eq!(options.field_user_initials, None);
        // New receipts can record either independent profile value directly,
        // without needing a historical backfill annotation.
        legacy.render_environment.as_mut().unwrap().user_initials = Some("".into());
        let options = assignment.reference_pdf_options(&legacy).unwrap();
        assert_eq!(options.field_user_name, None);
        assert_eq!(options.field_user_initials.as_deref(), Some(""));
    }

    #[test]
    fn reference_recovery_opened_names_match_all_configured_receipts() {
        let root = crate::workspace_root();
        let assignments = read_plan(&root.join("corpus_pdf_conv/plan.jsonl")).unwrap();
        let records = read_conversion_records(&root).unwrap();
        let mut recovery_count = 0;
        for assignment in assignments {
            let record = &records[&(assignment.corpus.clone(), assignment.file.clone())];
            if record.status != "converted" {
                continue;
            }
            validate_conversion_record(&assignment, record).unwrap();
            let opened = reference_opened_input(&root, &assignment, record)
                .unwrap_or_else(|error| panic!("{}: {error}", assignment.source_key()));
            recovery_count += usize::from(opened.is_some());
            if assignment.source_key() == "Apache-POI/test-data/integration/stress002.xlsx" {
                assert_eq!(
                    opened.as_ref().map(|input| input.file_name.as_str()),
                    Some("stress002.xlsm")
                );
                assert_eq!(
                    assignment
                        .reference_pdf_options(record)
                        .unwrap()
                        .source_file_name
                        .as_deref(),
                    Some("stress002.xlsm")
                );
                assert_eq!(
                    assignment
                        .requested_pdf_options()
                        .unwrap()
                        .source_file_name
                        .as_deref(),
                    Some("stress002.xlsx")
                );
            }
            if assignment.configuration_id.starts_with("0bf19e0b") {
                assert!(opened.as_ref().is_some_and(|input| input.open_and_repair));
                assert!(
                    assignment
                        .reference_pdf_options(record)
                        .unwrap()
                        .excel_repair_pivot_captions
                );
            }
        }
        assert!(recovery_count > 0);
    }

    #[test]
    fn reference_recovery_opened_name_rejects_provenance_and_stage_drift() {
        let root = crate::workspace_root();
        let records = read_conversion_records(&root).unwrap();
        let record = &records[&(
            "Apache-POI".into(),
            "test-data/integration/stress002.xlsx".into(),
        )];
        let previous_id = record
            .annotations
            .iter()
            .find_map(|annotation| {
                (annotation["kind"] == "reference-recovery")
                    .then(|| annotation["previous_configuration_id"].as_str().unwrap())
            })
            .unwrap();
        let path = root
            .join("corpus_pdf_conv/reference-recovery-history")
            .join(format!("{previous_id}.json"));
        let history_value: serde_json::Value =
            serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let history: ReferenceRecoveryHistory =
            serde_json::from_value(history_value.clone()).unwrap();
        let assignment = &history.recovered_assignment;
        assert_eq!(
            validate_recovery_opened_input(assignment, record, previous_id, &history).unwrap(),
            ReferenceOpenedInput {
                file_name: "stress002.xlsm".into(),
                open_and_repair: true,
            }
        );
        for pointer in [
            "/original_assignment/configuration_id",
            "/original_assignment/source_sha256",
            "/recovered_assignment/reference_environment_id",
            "/probe_receipt/source_sha256",
            "/probe_receipt/output_sha256",
            "/probe_receipt/environment/ui_language",
        ] {
            let mut changed = history_value.clone();
            *changed.pointer_mut(pointer).unwrap() = serde_json::json!("drift");
            let changed: ReferenceRecoveryHistory = serde_json::from_value(changed).unwrap();
            assert!(
                validate_recovery_opened_input(assignment, record, previous_id, &changed).is_err(),
                "{pointer}"
            );
        }
        for staged in [
            "../stress002.xlsm",
            "C:\\stress002.xlsm",
            "different.xlsm",
            "",
            "stress002.xlsm\0",
        ] {
            let mut changed = history_value.clone();
            changed["stages"] = serde_json::json!(serde_json::json!({"stage":"stage-input", "detail":{"original":"stress002.xlsx", "staged":staged}}).to_string());
            let changed: ReferenceRecoveryHistory = serde_json::from_value(changed).unwrap();
            assert!(
                validate_recovery_opened_input(assignment, record, previous_id, &changed).is_err(),
                "{staged:?}"
            );
        }
        for stages in ["", "not JSON", &(history.stages.clone() + &history.stages)] {
            let mut changed = history_value.clone();
            changed["stages"] = serde_json::json!(stages);
            let changed: ReferenceRecoveryHistory = serde_json::from_value(changed).unwrap();
            assert!(
                validate_recovery_opened_input(assignment, record, previous_id, &changed).is_err()
            );
        }
        let mut ordinary = record.clone();
        ordinary.annotations.clear();
        assert_eq!(
            reference_opened_input(&root, assignment, &ordinary).unwrap(),
            None
        );
        for id in ["", "../outside", &"A".repeat(64)] {
            ordinary.annotations = vec![
                serde_json::json!({"kind":"reference-recovery", "previous_configuration_id":id}),
            ];
            assert!(reference_opened_input(&root, assignment, &ordinary).is_err());
        }
        ordinary.annotations = vec![record.annotations[0].clone(), record.annotations[0].clone()];
        assert!(reference_opened_input(&root, assignment, &ordinary).is_err());
    }

    #[test]
    fn audit_selection_rejects_invalid_or_duplicate_identities() {
        let id = "a".repeat(64);
        let row = format!(r#"{{"configuration_id":"{id}","family":"word"}}"#);
        assert_eq!(
            parse_audit_configuration_ids(row.as_bytes()).unwrap(),
            BTreeSet::from([id])
        );
        for invalid in [
            String::new(),
            "{}".into(),
            "not json".into(),
            r#"{"configuration_id":"abc"}"#.into(),
            format!(r#"{{"configuration_id":"{}"}}"#, "A".repeat(64)),
            format!("{row}\n{row}"),
        ] {
            assert!(parse_audit_configuration_ids(invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn audit_selection_preserves_exact_scope_and_rejects_unknown_ids() {
        let assignments =
            read_plan(&crate::workspace_root().join("corpus_pdf_conv/plan.jsonl")).unwrap();
        let ids = BTreeSet::from([
            assignments[0].configuration_id.clone(),
            assignments[10].configuration_id.clone(),
        ]);
        let selected = select_audit_assignments(
            assignments.clone(),
            &CampaignAuditSelection::ConfigurationIds(ids.clone()),
        )
        .unwrap();
        assert_eq!(
            selected
                .into_iter()
                .map(|assignment| assignment.configuration_id)
                .collect::<BTreeSet<_>>(),
            ids
        );
        assert!(
            select_audit_assignments(
                assignments.clone(),
                &CampaignAuditSelection::ConfigurationIds(BTreeSet::from(["0".repeat(64)]))
            )
            .is_err()
        );
        assert!(
            select_audit_assignments(
                assignments.clone(),
                &CampaignAuditSelection::ConfigurationIds(BTreeSet::new())
            )
            .is_err()
        );
        assert_eq!(
            select_audit_assignments(assignments.clone(), &CampaignAuditSelection::Pilot)
                .unwrap()
                .len(),
            PILOT_ASSIGNMENT_COUNT
        );
        assert_eq!(
            select_audit_assignments(assignments, &CampaignAuditSelection::Full)
                .unwrap()
                .len(),
            EXPECTED_ASSIGNMENT_COUNT
        );
    }

    #[test]
    fn generated_campaign_has_exact_source_and_pilot_cardinality() {
        let root = crate::workspace_root();
        let assignments = generate_campaign_assignments(&root).unwrap();
        let summary = validate_assignments(&root, &assignments).unwrap();
        assert_eq!(summary.assignments, EXPECTED_ASSIGNMENT_COUNT);
        assert_eq!(summary.pilot_assignments, PILOT_ASSIGNMENT_COUNT);
        assert_eq!(summary.family_assignments["word"], 3_045);
        assert_eq!(summary.family_assignments["excel"], 1_345);
        assert_eq!(summary.family_assignments["powerpoint"], 980);
        assert_eq!(summary.pilot_family_assignments["word"], 100);
        assert_eq!(summary.pilot_family_assignments["excel"], 100);
        assert_eq!(summary.pilot_family_assignments["powerpoint"], 100);
    }

    #[test]
    fn generated_campaign_preserves_approved_open_only_recoveries() {
        let root = crate::workspace_root();
        let assignments = generate_campaign_assignments(&root).unwrap();
        let recorded = read_plan(&root.join("corpus_pdf_conv/plan.jsonl"))
            .unwrap()
            .into_iter()
            .map(|assignment| (assignment.source_key(), assignment))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(assignments.len(), recorded.len());
        for assignment in &assignments {
            let key = assignment.source_key();
            assert_eq!(Some(assignment), recorded.get(&key), "{key}");
        }

        for (corpus, file) in [
            ("Apache-POI", "test-data/document/unicode-path.docx"),
            ("LibreOffice", "package/qa/cppunit/data/unicode-path.docx"),
            ("LibreOffice", "package/qa/cppunit/data/casing.docx"),
            ("LibreOffice", "sw/qa/core/data/ooxml/pass/tdf93284.docx"),
        ] {
            let raw =
                fs::read_to_string(root.join("corpus").join(corpus).join("manifest.toml")).unwrap();
            let manifest: LocalCorpusManifest = toml::from_str(&raw).unwrap();
            assert!(manifest.expectation.iter().any(|expectation| {
                expectation.file == file
                    && expectation.test == "roundtrip"
                    && expectation.mode == "open_only"
            }));
            assert!(
                assignments
                    .iter()
                    .any(|assignment| { assignment.corpus == corpus && assignment.file == file })
            );
        }
        assert!(!assignments.iter().any(|assignment| {
            assignment.corpus == "Apache-POI"
                && assignment.file == "test-data/document/Bug51170.docx"
        }));
    }

    #[test]
    fn generated_campaign_is_byte_deterministic() {
        let root = crate::workspace_root();
        let first = generate_campaign_assignments(&root).unwrap();
        let second = generate_campaign_assignments(&root).unwrap();
        assert_eq!(
            serde_json::to_vec(&first).unwrap(),
            serde_json::to_vec(&second).unwrap()
        );
    }

    #[test]
    fn office_option_adapter_rejects_impossible_family_fields() {
        let root = crate::workspace_root();
        let assignments = generate_campaign_assignments(&root).unwrap();
        for assignment in assignments {
            validate_office_options(&assignment).unwrap();
        }
    }

    #[test]
    fn recorded_office_quality_owns_the_candidate_fixed_output_profile() {
        let root = crate::workspace_root();
        let assignments = generate_campaign_assignments(&root).unwrap();
        for assignment in assignments {
            let expected = assignment.office.candidate_optimize_for().unwrap();
            let candidate = assignment.requested_pdf_options().unwrap();
            assert_eq!(
                candidate.optimize_for,
                expected,
                "{}",
                assignment.source_key()
            );
            let expected_kind = match assignment.family {
                OfficeFamily::Word => PdfDocumentKind::Docx,
                OfficeFamily::Excel => PdfDocumentKind::Xlsx,
                OfficeFamily::PowerPoint => PdfDocumentKind::Pptx,
            };
            assert_eq!(
                candidate.images.optimization_policy,
                PdfImageOptimizationPolicy::MicrosoftOfficeFixedOutput(expected_kind),
                "{}",
                assignment.source_key(),
            );
        }
    }
}

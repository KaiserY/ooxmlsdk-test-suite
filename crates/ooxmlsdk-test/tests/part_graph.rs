#![cfg(feature = "parts")]

use std::collections::HashSet;
use std::io::Cursor;

use ooxmlsdk::common::SdkError;
use ooxmlsdk::parts::graph::{NewPartTarget, PartType, RelationshipSource};
use ooxmlsdk::parts::{
    PartRef, extended_part::ExtendedPart, header_part::HeaderPart, image_part::ImagePart,
    main_document_part::MainDocumentPart, spreadsheet_document::SpreadsheetDocument,
    thumbnail_part::ThumbnailPart, wordprocessing_document::WordprocessingDocument,
    workbook_part::WorkbookPart,
};
use ooxmlsdk::sdk::{SpreadsheetDocumentType, WordprocessingDocumentType};

#[test]
fn binding_can_create_share_import_rename_and_delete_by_value() {
    let root = RelationshipSource::Package;
    let mut doc = WordprocessingDocument::create(WordprocessingDocumentType::Document);
    let main = NewPartTarget::PackageFixed { extension: None }
        .add_new_part(&mut doc, PartType::of::<MainDocumentPart>(), None, None)
        .unwrap();
    assert_eq!(main, doc.get_part_by_id("rId1").unwrap());
    let header = NewPartTarget::Child {
        parent: &main,
        extension: None,
    }
    .add_new_part(&mut doc, PartType::of::<HeaderPart>(), None, Some("header"))
    .unwrap();
    let image_type = PartType::all()
        .iter()
        .copied()
        .find(|ty| ty.name() == "ImagePart")
        .unwrap();
    let image = NewPartTarget::ChildAt {
        parent: &header,
        path: "word/media/photo.png",
    }
    .add_new_part(&mut doc, image_type, Some("image/png"), None)
    .unwrap();
    assert_eq!(image.path(&doc), Some("word/media/photo.png"));
    let PartRef::ImagePart(typed_image) = &image else {
        panic!("wrong image kind")
    };
    typed_image.set_data(&mut doc, b"pixels".to_vec()).unwrap();
    let body = RelationshipSource::Part(&main);
    let id = body
        .create_relationship_to_part(&mut doc, &image, None)
        .unwrap();
    assert_eq!(
        body.create_relationship_to_part(&mut doc, &image, None)
            .unwrap(),
        id
    );
    assert_eq!(body.get_id_of_part(&doc, &image).unwrap(), id);
    assert_eq!(
        body.change_id_of_part(&mut doc, &image, "bodyImage")
            .unwrap(),
        id
    );
    body.change_relationship_id(&mut doc, "bodyImage", "renamed")
        .unwrap();
    let strict = "http://purl.oclc.org/ooxml/officeDocument/relationships/image";
    for (ty, uri) in [
        (Some(image_type), Some(strict)),
        (Some(image_type), None),
        (None, Some(strict)),
    ] {
        let edges: Vec<_> = body.related_parts(&doc, ty, uri).collect();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].relationship_id(), "renamed");
        assert_eq!(edges[0].part(), &image);
    }
    assert_eq!(body.related_parts(&doc, None, None).count(), 2);
    let mut dst = WordprocessingDocument::create(WordprocessingDocumentType::Document);
    assert!(matches!(
        root.create_relationship_to_part(&mut dst, &main, None),
        Err(SdkError::ForeignPart)
    ));
    assert_eq!(body.related_parts(&dst, None, None).count(), 0);
    let copied = root
        .add_part_from_package(&mut dst, &doc, &main, Some("copied"))
        .unwrap();
    let copied_body = RelationshipSource::Part(&copied);
    let copied_header = copied_body
        .related_parts(&dst, Some(header.part_type()), None)
        .next()
        .unwrap()
        .into_part();
    let copied_image = copied_body
        .related_parts(&dst, Some(image_type), None)
        .next()
        .unwrap()
        .into_part();
    let header_source = RelationshipSource::Part(&copied_header);
    assert_eq!(
        header_source
            .related_parts(&dst, Some(image_type), None)
            .next()
            .unwrap()
            .part(),
        &copied_image
    );
    assert!(copied_body.delete_part_by_id(&mut dst, "renamed").unwrap());
    assert!(!copied_body.delete_part_by_id(&mut dst, "renamed").unwrap());
    let PartRef::ImagePart(typed) = &copied_image else {
        panic!("wrong copied kind")
    };
    assert_eq!(typed.try_data(&dst).unwrap(), Some(b"pixels".as_slice()));
    let last_id = header_source
        .get_id_of_part(&dst, &copied_image)
        .unwrap()
        .to_owned();
    assert!(header_source.delete_part_by_id(&mut dst, &last_id).unwrap());
    assert!(matches!(
        header_source.get_id_of_part(&dst, &copied_image),
        Err(SdkError::StalePart)
    ));
}

#[test]
fn catalog_and_main_content_types_agree_with_storage_and_round_trip() {
    let catalog: HashSet<_> = PartType::all().iter().map(|ty| ty.name()).collect();
    assert_eq!(catalog.len(), PartType::all().len());
    assert!(catalog.contains("ExtendedPart"));
    let img = PartType::of::<ImagePart>();
    assert!(img.content_type().is_none());
    assert!(img.relationship_type().ends_with("/image"));
    let mut doc = WordprocessingDocument::create(WordprocessingDocumentType::MacroEnabledDocument);
    assert!(doc.add_new_part::<ThumbnailPart>("thumb").is_err());
    assert!(
        NewPartTarget::PackageIndexed {
            extension: Some(".png")
        }
        .add_new_part(
            &mut doc,
            PartType::of::<ThumbnailPart>(),
            None,
            Some("thumb")
        )
        .is_err()
    );
    assert!(
        NewPartTarget::PackageIndexed { extension: None }
            .add_new_part(
                &mut doc,
                PartType::of::<ExtendedPart>(),
                Some("text/xml"),
                None
            )
            .is_err()
    );
    let mut sheet = SpreadsheetDocument::create(SpreadsheetDocumentType::MacroEnabledWorkbook);
    let wrong_mime = WordprocessingDocumentType::Document.content_type();
    assert!(
        sheet
            .add_new_part_with_content_type::<WorkbookPart>("main", wrong_mime)
            .is_err()
    );
    let target = NewPartTarget::PackageFixed { extension: None };
    assert!(
        target
            .add_new_part(
                &mut sheet,
                PartType::of::<WorkbookPart>(),
                Some(wrong_mime),
                None
            )
            .is_err()
    );
    let id = RelationshipSource::Package
        .next_relationship_id(&sheet)
        .unwrap();
    let main = target
        .add_new_part(&mut sheet, PartType::of::<WorkbookPart>(), None, None)
        .unwrap();
    assert_eq!(main.part_type(), PartType::of::<WorkbookPart>());
    assert_eq!(main, sheet.get_part_by_id(&id).unwrap());
    assert_eq!(
        sheet.workbook_part().unwrap().content_type(&sheet),
        Some(SpreadsheetDocumentType::MacroEnabledWorkbook.content_type())
    );
    let reopened =
        SpreadsheetDocument::new(Cursor::new(sheet.to_package_bytes().unwrap())).unwrap();
    assert_eq!(
        reopened.document_type(),
        SpreadsheetDocumentType::MacroEnabledWorkbook
    );
    assert_eq!(
        reopened.get_part_by_id(&id).unwrap().part_type(),
        main.part_type()
    );
    let mut ordinary = SpreadsheetDocument::create(SpreadsheetDocumentType::Workbook);
    assert!(
        RelationshipSource::Package
            .add_part_from_package(&mut ordinary, &sheet, &main, None)
            .is_err()
    );
    assert_eq!(
        RelationshipSource::Package
            .next_relationship_id(&ordinary)
            .unwrap(),
        id
    );
}

#[test]
fn known_child_under_an_extension_still_obeys_the_new_parent_rules() {
    use ooxmlsdk::parts::worksheet_part::WorksheetPart;

    let mut doc = WordprocessingDocument::create(WordprocessingDocumentType::Document);
    let main = doc.add_main_document_part().unwrap();
    let header = main
        .add_new_part_auto_id::<_, HeaderPart>(&mut doc)
        .unwrap();
    let custom = main
        .add_extended_part_with_id(&mut doc, "urn:custom", "text/xml", "xml", "custom")
        .unwrap();
    let custom = PartRef::ExtendedPart(custom);
    let sheet = NewPartTarget::Child {
        parent: &custom,
        extension: None,
    }
    .add_new_part(&mut doc, PartType::of::<WorksheetPart>(), None, None)
    .unwrap();
    let header = PartRef::HeaderPart(header);
    let owner = RelationshipSource::Part(&header);
    let id = owner.next_relationship_id(&doc).unwrap();
    assert!(
        owner
            .create_relationship_to_part(&mut doc, &sheet, Some(&id))
            .is_err()
    );
    assert!(
        NewPartTarget::Child {
            parent: &header,
            extension: None
        }
        .add_new_part(&mut doc, sheet.part_type(), None, Some(&id))
        .is_err()
    );
    assert_eq!(owner.next_relationship_id(&doc).unwrap(), id);
    assert!(
        owner
            .create_relationship_to_part(&mut doc, &custom, Some(&id))
            .is_ok()
    );
}

#[test]
fn lazy_import_can_retry_after_read_error_and_save_without_orphans() {
    use ooxmlsdk::common::ReadAt;
    use std::io;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Reader {
        bytes: Vec<u8>,
        fail: Arc<AtomicBool>,
    }
    impl ReadAt for Reader {
        fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
            if self.fail.load(Ordering::Relaxed) {
                return Err(io::Error::other("injected read error"));
            }
            let mut source = self.bytes.get(offset as usize..).unwrap_or_default();
            io::Read::read(&mut source, buffer)
        }
        fn size(&self) -> io::Result<u64> {
            Ok(self.bytes.len() as u64)
        }
    }
    let mut source = WordprocessingDocument::create(WordprocessingDocumentType::Document);
    let main = source.add_main_document_part().unwrap();
    main.set_data(&mut source, br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body/></w:document>"#.to_vec()).unwrap();
    let fail = Arc::new(AtomicBool::new(false));
    let source = WordprocessingDocument::new_from_reader_at(Reader {
        bytes: source.to_package_bytes().unwrap(),
        fail: fail.clone(),
    })
    .unwrap();
    let main = source.parts().next().unwrap().part;
    let mut dest = WordprocessingDocument::create(WordprocessingDocumentType::Document);
    let root = RelationshipSource::Package;
    fail.store(true, Ordering::Relaxed);
    assert!(
        root.add_part_from_package(&mut dest, &source, &main, Some("rId1"))
            .is_err()
    );
    let bytes = dest.to_package_bytes().unwrap();
    let zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert!(
        !zip.file_names()
            .any(|name| name.unwrap() == "word/document.xml")
    );
    assert_eq!(root.next_relationship_id(&dest).unwrap(), "rId1");
    fail.store(false, Ordering::Relaxed);
    let imported = root
        .add_part_from_package(&mut dest, &source, &main, None)
        .unwrap();
    assert_eq!(imported.path(&dest), Some("word/document.xml"));
    let reopened =
        WordprocessingDocument::new(Cursor::new(dest.to_package_bytes().unwrap())).unwrap();
    assert!(
        reopened
            .main_document_part()
            .unwrap()
            .root_element(&reopened)
            .is_ok()
    );
}

#[test]
fn named_main_parts_preserve_each_document_subtype() {
    use ooxmlsdk::parts::presentation_document::PresentationDocument;
    use ooxmlsdk::sdk::PresentationDocumentType;

    macro_rules! round_trip {
        ($package:ident, $kind:ident, $main:ident, [$($variant:ident),*]) => {
            for kind in [$($kind::$variant),*] {
                let mut doc = $package::create(kind);
                let main = doc.$main().unwrap();
                assert_eq!(main.content_type(&doc), Some(kind.content_type()));
                let reopened = $package::new(Cursor::new(doc.to_package_bytes().unwrap())).unwrap();
                assert_eq!(reopened.document_type(), kind);
            }
        };
    }
    round_trip!(
        WordprocessingDocument,
        WordprocessingDocumentType,
        add_main_document_part,
        [
            Document,
            Template,
            MacroEnabledDocument,
            MacroEnabledTemplate
        ]
    );
    round_trip!(
        SpreadsheetDocument,
        SpreadsheetDocumentType,
        add_workbook_part,
        [
            Workbook,
            Template,
            MacroEnabledWorkbook,
            MacroEnabledTemplate,
            AddIn
        ]
    );
    round_trip!(
        PresentationDocument,
        PresentationDocumentType,
        add_presentation_part,
        [
            Presentation,
            Template,
            Slideshow,
            MacroEnabledPresentation,
            MacroEnabledTemplate,
            MacroEnabledSlideshow,
            AddIn
        ]
    );
}

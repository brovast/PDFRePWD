use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use quick_xml::events::Event;
use quick_xml::Reader;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::hash::{base64_decode, base64_encode, protection_hash, word_protection_hash};
use super::xml::local_name;
use super::*;
use crate::core::{ActionOutcome, CoreError, DocKind};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "pdfrepwd_ooxml_{label}_{}_{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn make_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (index, (name, data)) in entries.iter().enumerate() {
        if name.ends_with('/') {
            writer
                .add_directory(name, SimpleFileOptions::default())
                .unwrap();
            continue;
        }
        let method = if index % 2 == 0 {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        let options = SimpleFileOptions::default().compression_method(method);
        writer.start_file(name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn read_zip(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        entries.push((name, data));
    }
    entries
}

fn find_entry<'a>(entries: &'a [(String, Vec<u8>)], name: &str) -> &'a [u8] {
    entries
        .iter()
        .find(|(entry_name, _)| entry_name == name)
        .map(|(_, data)| data.as_slice())
        .unwrap_or_else(|| panic!("missing entry {name}"))
}

fn element_attrs(xml: &[u8], local: &str) -> Option<Vec<(String, String)>> {
    let mut reader = Reader::from_reader(xml);
    loop {
        let event = reader.read_event().unwrap();
        match event {
            Event::Start(e) | Event::Empty(e) => {
                if local_name(e.name().as_ref()) == local {
                    let mut attrs = Vec::new();
                    for attribute in e.attributes() {
                        let attribute = attribute.unwrap();
                        attrs.push((
                            attribute.key.as_ref().to_string(),
                            attribute.value.to_string(),
                        ));
                    }
                    return Some(attrs);
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

fn count_elements(xml: &[u8], local: &str) -> usize {
    let mut reader = Reader::from_reader(xml);
    let mut count = 0;
    loop {
        match reader.read_event().unwrap() {
            Event::Start(e) | Event::Empty(e) => {
                if local_name(e.name().as_ref()) == local {
                    count += 1;
                }
            }
            Event::Eof => return count,
            _ => {}
        }
    }
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> &'a str {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
        .unwrap_or_else(|| panic!("missing attribute {name}"))
}

fn has_attr(attrs: &[(String, String)], name: &str) -> bool {
    attrs.iter().any(|(key, _)| key == name)
}

const CONTENT_TYPES: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
    "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">",
    "<Default Extension=\"xml\" ContentType=\"application/xml\"/></Types>"
);

fn entries_with(base: &[(&str, &[u8])]) -> Vec<(String, Vec<u8>)> {
    let mut entries = Vec::new();
    entries.push(("[Content_Types].xml".to_string(), CONTENT_TYPES.as_bytes().to_vec()));
    entries.push(("_rels/".to_string(), Vec::new()));
    entries.push((
        "_rels/.rels".to_string(),
        b"<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"/>".to_vec(),
    ));
    for (name, data) in base {
        entries.push(((*name).to_string(), data.to_vec()));
    }
    entries.push((
        "docProps/core.xml".to_string(),
        b"<cp:coreProperties xmlns:cp=\"urn:cp\"><cp:title>Keep me</cp:title></cp:coreProperties>".to_vec(),
    ));
    entries.push((
        "media/binary.bin".to_string(),
        (0u8..=255).cycle().take(1024).collect(),
    ));
    entries
}

fn xlsx_entries(protected: bool) -> Vec<(String, Vec<u8>)> {
    let workbook_protection = if protected {
        "<workbookProtection workbookAlgorithmName=\"SHA-512\" workbookHashValue=\"OLD\" workbookSaltValue=\"OLD\" workbookSpinCount=\"100000\" lockStructure=\"1\"/>"
    } else {
        ""
    };
    let workbook = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
            "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" ",
            "xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">",
            "<sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets>{}",
            "<bookViews><workbookView/></bookViews></workbook>"
        ),
        workbook_protection
    );
    let sheet1_protection = if protected {
        "<sheetProtection algorithmName=\"SHA-512\" hashValue=\"OLD\"/><sheetProtection hashValue=\"dup\"/>"
    } else {
        ""
    };
    let sheet1 = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
            "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
            "<sheetData><row r=\"1\"><c r=\"A1\"><v>42</v></c></row></sheetData>{}<pageMargins left=\"0.7\"/>",
            "<customProtection>keep</customProtection></worksheet>"
        ),
        sheet1_protection
    );
    let sheet2 = if protected {
        concat!(
            "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
            "<sheetData/><x:sheetProtection xmlns:x=\"urn:x\"><x:inner/></x:sheetProtection></worksheet>"
        )
    } else {
        "<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData/></worksheet>"
    };
    entries_with(&[
        ("xl/workbook.xml", workbook.as_bytes()),
        ("xl/worksheets/sheet1.xml", sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml", sheet2.as_bytes()),
        (
            "xl/styles.xml",
            b"<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"/>",
        ),
    ])
}

fn docx_entries(protected: bool) -> Vec<(String, Vec<u8>)> {
    let protection = if protected {
        concat!(
            "<w:documentProtection w:edit=\"readOnly\" w:enforcement=\"1\" w:hash=\"OLD\" w:salt=\"OLD\"/>",
            "<w:writeProtection w:hash=\"write-old\"/>"
        )
    } else {
        ""
    };
    let settings = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
            "<w:settings xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">",
            "<w:zoom w:percent=\"100\"/><w:proofState w:spelling=\"clean\"/>{}",
            "<w:defaultTabStop w:val=\"420\"/><w:compat/></w:settings>"
        ),
        protection
    );
    entries_with(&[
        ("word/settings.xml", settings.as_bytes()),
        (
            "word/document.xml",
            concat!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
                "<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">",
                "<w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"
            )
            .as_bytes(),
        ),
    ])
}

fn pptx_entries(protected: bool) -> Vec<(String, Vec<u8>)> {
    let verifier = if protected {
        concat!(
            "<p:modifyVerifier cryptProviderType=\"rsaAES\" cryptAlgorithmClass=\"hash\" ",
            "cryptAlgorithmType=\"typeAny\" cryptAlgorithmSid=\"14\" spinCount=\"100000\" ",
            "saltData=\"OLD\" hashData=\"OLD\"/>"
        )
    } else {
        ""
    };
    let presentation = format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>",
            "<p:presentation xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\">",
            "<p:sldSz cx=\"12192000\" cy=\"6858000\"/>{}",
            "<p:extLst><p:ext uri=\"{{KEEP}}\"/></p:extLst></p:presentation>"
        ),
        verifier
    );
    entries_with(&[
        ("ppt/presentation.xml", presentation.as_bytes()),
        (
            "ppt/slides/slide1.xml",
            b"<p:sld xmlns:p=\"urn:p\"><p:cSld/></p:sld>",
        ),
    ])
}

fn assert_common_entries_unchanged(before: &[(String, Vec<u8>)], after: &[(String, Vec<u8>)], changed: &[&str]) {
    assert_eq!(
        before.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        after.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
        "entry names and order must be preserved"
    );
    for ((name, old), (_, new)) in before.iter().zip(after.iter()) {
        if !changed.contains(&name.as_str()) {
            assert_eq!(old, new, "entry {name} must be byte-identical");
        }
    }
}

#[test]
fn xlsx_remove_strips_protection_and_preserves_other_entries() {
    let dir = TempDir::new("xlsx_remove");
    let input = dir.path.join("Book1.xlsx");
    let before = xlsx_entries(true);
    let original_input = make_zip(&before);
    fs::write(&input, &original_input).unwrap();

    let output = match remove_restrictions(&input, DocKind::Xlsx).unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    assert_eq!(output, dir.path.join("Book1_removepwd.xlsx"));
    assert_eq!(fs::read(&input).unwrap(), original_input, "input must not change");

    let after = read_zip(&fs::read(&output).unwrap());
    assert_common_entries_unchanged(&before, &after, &["xl/workbook.xml", "xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"]);
    let workbook = find_entry(&after, "xl/workbook.xml");
    let sheet1 = find_entry(&after, "xl/worksheets/sheet1.xml");
    let sheet2 = find_entry(&after, "xl/worksheets/sheet2.xml");
    assert_eq!(count_elements(workbook, "workbookProtection"), 0);
    assert_eq!(count_elements(sheet1, "sheetProtection"), 0);
    assert_eq!(count_elements(sheet2, "sheetProtection"), 0);
    let sheet1_text = String::from_utf8_lossy(sheet1);
    assert!(sheet1_text.contains("<sheetData><row r=\"1\"><c r=\"A1\"><v>42</v></c></row></sheetData><pageMargins"));
    assert!(sheet1_text.contains("<customProtection>keep</customProtection>"));
    let workbook_text = String::from_utf8_lossy(workbook);
    assert!(workbook_text.contains("<sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets><bookViews>"));

    assert!(matches!(
        remove_restrictions(&output, DocKind::Xlsx).unwrap(),
        ActionOutcome::Skipped(_)
    ));
}

#[test]
fn xlsx_apply_inserts_excel_protection_with_verifiable_hashes() {
    let dir = TempDir::new("xlsx_apply");
    let input = dir.path.join("plain.xlsx");
    let before = xlsx_entries(false);
    fs::write(&input, make_zip(&before)).unwrap();

    let output = match apply_restrictions(&input, DocKind::Xlsx, "Test1234").unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    assert_eq!(output, dir.path.join("plain_protected.xlsx"));
    let after = read_zip(&fs::read(&output).unwrap());
    assert_common_entries_unchanged(
        &before,
        &after,
        &["xl/workbook.xml", "xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"],
    );

    // Workbook protection.
    let workbook = find_entry(&after, "xl/workbook.xml");
    assert_eq!(count_elements(workbook, "workbookProtection"), 1);
    let attrs = element_attrs(workbook, "workbookProtection").unwrap();
    let expected_names = [
        "workbookAlgorithmName",
        "workbookHashValue",
        "workbookSaltValue",
        "workbookSpinCount",
        "lockStructure",
    ];
    let actual_names: Vec<&str> = attrs.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(actual_names, expected_names);
    assert_eq!(attr(&attrs, "workbookAlgorithmName"), "SHA-512");
    assert_eq!(attr(&attrs, "workbookSpinCount"), "100000");
    assert_eq!(attr(&attrs, "lockStructure"), "1");
    let wb_salt = base64_decode(attr(&attrs, "workbookSaltValue")).unwrap();
    assert_eq!(wb_salt.len(), 16);
    let wb_hash = base64_encode(&protection_hash("Test1234", &wb_salt));
    assert_eq!(attr(&attrs, "workbookHashValue"), wb_hash);
    let wb_text = String::from_utf8_lossy(workbook);
    assert!(wb_text.contains("<workbookProtection workbookAlgorithmName"));
    assert!(wb_text.find("workbookProtection").unwrap() < wb_text.find("<bookViews>").unwrap());

    // Sheet protection: unprefixed attributes, fresh salt per sheet, inserted before pageMargins
    // or before the end of the worksheet.
    let sheet1 = find_entry(&after, "xl/worksheets/sheet1.xml");
    let sheet2 = find_entry(&after, "xl/worksheets/sheet2.xml");
    let attrs1 = element_attrs(sheet1, "sheetProtection").unwrap();
    let attrs2 = element_attrs(sheet2, "sheetProtection").unwrap();
    let expected_sheet_names = [
        "algorithmName",
        "hashValue",
        "saltValue",
        "spinCount",
        "sheet",
        "objects",
    ];
    for attrs in [&attrs1, &attrs2] {
        let names: Vec<&str> = attrs.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, expected_sheet_names);
        assert!(attrs.iter().all(|(n, _)| !n.contains(':')));
        assert_eq!(attr(attrs, "algorithmName"), "SHA-512");
        assert_eq!(attr(attrs, "spinCount"), "100000");
        assert_eq!(attr(attrs, "sheet"), "1");
        assert_eq!(attr(attrs, "objects"), "1");
        let salt = base64_decode(attr(attrs, "saltValue")).unwrap();
        assert_eq!(salt.len(), 16);
        let hash = base64_encode(&protection_hash("Test1234", &salt));
        assert_eq!(attr(attrs, "hashValue"), hash);
    }
    assert_ne!(
        attr(&attrs1, "saltValue"),
        attr(&attrs2, "saltValue"),
        "each sheet gets a fresh salt"
    );
    let sheet1_text = String::from_utf8_lossy(sheet1);
    assert!(sheet1_text.contains("<sheetProtection algorithmName=\"SHA-512\""));
    assert!(sheet1_text.find("sheetProtection").unwrap() < sheet1_text.find("<pageMargins").unwrap());
    let sheet2_text = String::from_utf8_lossy(sheet2);
    assert!(sheet2_text.ends_with("</worksheet>"));
    assert!(sheet2_text.contains("<sheetData/><sheetProtection "));

    // Applying again to the protected file replaces the old protection (no duplication).
    let reapplied = match apply_restrictions(&output, DocKind::Xlsx, "Second99").unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    let again = read_zip(&fs::read(&reapplied).unwrap());
    let workbook_again = find_entry(&again, "xl/workbook.xml");
    assert_eq!(count_elements(workbook_again, "workbookProtection"), 1);
    let attrs_again = element_attrs(workbook_again, "workbookProtection").unwrap();
    let salt_again = base64_decode(attr(&attrs_again, "workbookSaltValue")).unwrap();
    assert_eq!(
        attr(&attrs_again, "workbookHashValue"),
        base64_encode(&protection_hash("Second99", &salt_again))
    );
    let sheet1_again = find_entry(&again, "xl/worksheets/sheet1.xml");
    assert_eq!(count_elements(sheet1_again, "sheetProtection"), 1);

    // Remove the newly applied protection.
    let removed = match remove_restrictions(&reapplied, DocKind::Xlsx).unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    let cleaned = read_zip(&fs::read(&removed).unwrap());
    assert_eq!(count_elements(find_entry(&cleaned, "xl/workbook.xml"), "workbookProtection"), 0);
    assert_eq!(count_elements(find_entry(&cleaned, "xl/worksheets/sheet1.xml"), "sheetProtection"), 0);
    assert_eq!(count_elements(find_entry(&cleaned, "xl/worksheets/sheet2.xml"), "sheetProtection"), 0);
    assert_common_entries_unchanged(&before, &cleaned, &["xl/workbook.xml", "xl/worksheets/sheet1.xml", "xl/worksheets/sheet2.xml"]);
}

#[test]
fn docx_remove_and_apply_use_legacy_key_hash_and_w_prefix() {
    let dir = TempDir::new("docx");
    let protected = dir.path.join("protected.docx");
    let before = docx_entries(true);
    fs::write(&protected, make_zip(&before)).unwrap();

    // Remove strips both documentProtection and writeProtection.
    let removed = match remove_restrictions(&protected, DocKind::Docx).unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    assert_eq!(removed, dir.path.join("protected_removepwd.docx"));
    let cleaned = read_zip(&fs::read(&removed).unwrap());
    assert_common_entries_unchanged(&before, &cleaned, &["word/settings.xml"]);
    let settings = find_entry(&cleaned, "word/settings.xml");
    assert_eq!(count_elements(settings, "documentProtection"), 0);
    assert_eq!(count_elements(settings, "writeProtection"), 0);
    let settings_text = String::from_utf8_lossy(settings);
    assert!(settings_text.contains("<w:zoom w:percent=\"100\"/><w:proofState w:spelling=\"clean\"/><w:defaultTabStop"));

    // Apply: replaces documentProtection only, leaves writeProtection, uses w: attributes.
    let applied = match apply_restrictions(&protected, DocKind::Docx, "Test1234").unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    assert_eq!(applied, dir.path.join("protected_protected.docx"));
    let after = read_zip(&fs::read(&applied).unwrap());
    assert_common_entries_unchanged(&before, &after, &["word/settings.xml"]);
    let settings = find_entry(&after, "word/settings.xml");
    assert_eq!(count_elements(settings, "documentProtection"), 1);
    assert_eq!(count_elements(settings, "writeProtection"), 1);

    let attrs = element_attrs(settings, "documentProtection").unwrap();
    let expected_names = [
        "w:edit",
        "w:enforcement",
        "w:cryptProviderType",
        "w:cryptAlgorithmClass",
        "w:cryptAlgorithmType",
        "w:cryptAlgorithmSid",
        "w:cryptSpinCount",
        "w:hash",
        "w:salt",
    ];
    assert_eq!(attrs.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), expected_names);
    assert_eq!(attr(&attrs, "w:edit"), "readOnly");
    assert_eq!(attr(&attrs, "w:enforcement"), "1");
    assert_eq!(attr(&attrs, "w:cryptProviderType"), "rsaAES");
    assert_eq!(attr(&attrs, "w:cryptAlgorithmClass"), "hash");
    assert_eq!(attr(&attrs, "w:cryptAlgorithmType"), "typeAny");
    assert_eq!(attr(&attrs, "w:cryptAlgorithmSid"), "14");
    assert_eq!(attr(&attrs, "w:cryptSpinCount"), "100000");
    let salt = base64_decode(attr(&attrs, "w:salt")).unwrap();
    assert_eq!(salt.len(), 16);
    assert_eq!(
        attr(&attrs, "w:hash"),
        base64_encode(&word_protection_hash("Test1234", &salt))
    );

    let settings_text = String::from_utf8_lossy(settings);
    let zoom = settings_text.find("<w:zoom").unwrap();
    let proof = settings_text.find("<w:proofState").unwrap();
    let write_protection = settings_text.find("<w:writeProtection").unwrap();
    let document_protection = settings_text.find("<w:documentProtection").unwrap();
    let default_tab = settings_text.find("<w:defaultTabStop").unwrap();
    assert!(zoom < proof && proof < write_protection && write_protection < document_protection);
    assert!(document_protection < default_tab);
    assert!(settings_text.contains("<w:documentProtection w:edit=\"readOnly\""));
    assert!(settings_text.contains("<w:writeProtection w:hash=\"write-old\"/>"));

    // Plain Word document with no protection: skip removal but apply works.
    let plain = dir.path.join("plain.docx");
    let plain_before = docx_entries(false);
    fs::write(&plain, make_zip(&plain_before)).unwrap();
    assert!(matches!(
        remove_restrictions(&plain, DocKind::Docx).unwrap(),
        ActionOutcome::Skipped(_)
    ));
    let plain_applied = match apply_restrictions(&plain, DocKind::Docx, "Abc!2345").unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    let after = read_zip(&fs::read(&plain_applied).unwrap());
    let settings = find_entry(&after, "word/settings.xml");
    let attrs = element_attrs(settings, "documentProtection").unwrap();
    let salt = base64_decode(attr(&attrs, "w:salt")).unwrap();
    assert_eq!(
        attr(&attrs, "w:hash"),
        base64_encode(&word_protection_hash("Abc!2345", &salt))
    );
}

#[test]
fn pptx_remove_and_apply_modify_verifier() {
    let dir = TempDir::new("pptx");
    let protected = dir.path.join("deck.pptx");
    let before = pptx_entries(true);
    fs::write(&protected, make_zip(&before)).unwrap();

    let removed = match remove_restrictions(&protected, DocKind::Pptx).unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    assert_eq!(removed, dir.path.join("deck_removepwd.pptx"));
    let cleaned = read_zip(&fs::read(&removed).unwrap());
    assert_common_entries_unchanged(&before, &cleaned, &["ppt/presentation.xml"]);
    let presentation = find_entry(&cleaned, "ppt/presentation.xml");
    assert_eq!(count_elements(presentation, "modifyVerifier"), 0);
    let presentation_text = String::from_utf8_lossy(presentation);
    assert!(presentation_text.contains("<p:sldSz cx=\"12192000\" cy=\"6858000\"/><p:extLst>"));

    let applied = match apply_restrictions(&protected, DocKind::Pptx, "Test1234").unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    assert_eq!(applied, dir.path.join("deck_protected.pptx"));
    let after = read_zip(&fs::read(&applied).unwrap());
    assert_common_entries_unchanged(&before, &after, &["ppt/presentation.xml"]);
    let presentation = find_entry(&after, "ppt/presentation.xml");
    assert_eq!(count_elements(presentation, "modifyVerifier"), 1);
    let attrs = element_attrs(presentation, "modifyVerifier").unwrap();
    let expected_names = [
        "cryptProviderType",
        "cryptAlgorithmClass",
        "cryptAlgorithmType",
        "cryptAlgorithmSid",
        "spinCount",
        "saltData",
        "hashData",
    ];
    assert_eq!(attrs.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), expected_names);
    assert_eq!(attr(&attrs, "cryptProviderType"), "rsaAES");
    assert_eq!(attr(&attrs, "cryptAlgorithmClass"), "hash");
    assert_eq!(attr(&attrs, "cryptAlgorithmType"), "typeAny");
    assert_eq!(attr(&attrs, "cryptAlgorithmSid"), "14");
    assert_eq!(attr(&attrs, "spinCount"), "100000");
    assert!(has_attr(&attrs, "saltData"));
    assert!(has_attr(&attrs, "hashData"));
    let salt = base64_decode(attr(&attrs, "saltData")).unwrap();
    assert_eq!(salt.len(), 16);
    assert_eq!(
        attr(&attrs, "hashData"),
        base64_encode(&protection_hash("Test1234", &salt))
    );
    let presentation_text = String::from_utf8_lossy(presentation);
    assert!(presentation_text.contains("<p:modifyVerifier cryptProviderType=\"rsaAES\""));
    assert!(presentation_text.find("<p:modifyVerifier").unwrap() < presentation_text.find("<p:extLst>").unwrap());

    // Plain deck: removal is skipped, apply inserts the verifier before </p:presentation>.
    let plain = dir.path.join("plain.pptx");
    let plain_before = pptx_entries(false);
    fs::write(&plain, make_zip(&plain_before)).unwrap();
    assert!(matches!(
        remove_restrictions(&plain, DocKind::Pptx).unwrap(),
        ActionOutcome::Skipped(_)
    ));
    let applied = match apply_restrictions(&plain, DocKind::Pptx, "Abc!2345").unwrap() {
        ActionOutcome::Created(path) => path,
        other => panic!("expected created, got {other:?}"),
    };
    let after = read_zip(&fs::read(&applied).unwrap());
    let presentation = find_entry(&after, "ppt/presentation.xml");
    let attrs = element_attrs(presentation, "modifyVerifier").unwrap();
    let salt = base64_decode(attr(&attrs, "saltData")).unwrap();
    assert_eq!(
        attr(&attrs, "hashData"),
        base64_encode(&protection_hash("Abc!2345", &salt))
    );
}

#[test]
fn encrypted_and_invalid_containers_are_reported() {
    let dir = TempDir::new("container");

    let encrypted = dir.path.join("encrypted.xlsx");
    let encrypted_entries = vec![
        ("EncryptionInfo".to_string(), vec![1u8, 2, 3]),
        ("EncryptedPackage".to_string(), vec![4u8, 5, 6]),
    ];
    fs::write(&encrypted, make_zip(&encrypted_entries)).unwrap();
    assert!(matches!(
        remove_restrictions(&encrypted, DocKind::Xlsx),
        Err(CoreError::PasswordProtected)
    ));
    assert!(matches!(
        apply_restrictions(&encrypted, DocKind::Xlsx, "pw"),
        Err(CoreError::PasswordProtected)
    ));

    let ole = dir.path.join("ole.docx");
    fs::write(&ole, [0xD0u8, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0]).unwrap();
    assert!(matches!(
        remove_restrictions(&ole, DocKind::Docx),
        Err(CoreError::PasswordProtected)
    ));

    let garbage = dir.path.join("garbage.pptx");
    fs::write(&garbage, b"this is not a zip archive").unwrap();
    assert!(matches!(
        remove_restrictions(&garbage, DocKind::Pptx),
        Err(CoreError::InvalidFormat(_))
    ));
    assert!(matches!(
        apply_restrictions(&garbage, DocKind::Pptx, "pw"),
        Err(CoreError::InvalidFormat(_))
    ));

    // A structurally valid ZIP without the required Office part is invalid for applying.
    let empty_office = dir.path.join("incomplete.docx");
    let no_settings = vec![("[Content_Types].xml".to_string(), CONTENT_TYPES.as_bytes().to_vec())];
    fs::write(&empty_office, make_zip(&no_settings)).unwrap();
    assert!(matches!(
        remove_restrictions(&empty_office, DocKind::Docx).unwrap(),
        ActionOutcome::Skipped(_)
    ));
    assert!(matches!(
        apply_restrictions(&empty_office, DocKind::Docx, "pw"),
        Err(CoreError::InvalidFormat(_))
    ));

    // No temporary files leak into the directory.
    for entry in fs::read_dir(&dir.path).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".tmp"), "leftover temp file: {name}");
    }
}

#[test]
fn output_filename_and_atomic_overwrite() {
    let dir = TempDir::new("overwrite");
    let input = dir.path.join("Report 2024.XLSX");
    fs::write(&input, make_zip(&xlsx_entries(false))).unwrap();
    let output = dir.path.join("Report 2024_protected.XLSX");
    fs::write(&output, b"old content").unwrap();
    match apply_restrictions(&input, DocKind::Xlsx, "pw").unwrap() {
        ActionOutcome::Created(path) => assert_eq!(path, output),
        other => panic!("expected created, got {other:?}"),
    }
    let bytes = fs::read(&output).unwrap();
    assert!(bytes.starts_with(b"PK"));
    assert!(Path::new(&output).exists());
}
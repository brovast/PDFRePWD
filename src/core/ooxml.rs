//! Office Open XML (DOCX / XLSX / PPTX) restriction removal and application.
//!
//! All work happens in memory. The ZIP container is rebuilt entry by entry: untouched parts are
//! raw-copied (preserving their compressed bytes and metadata) and only edited XML parts are
//! recompressed.

mod hash;
mod xml;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::{Cursor, Read, Write};
use std::path::Path;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::atomic::write_atomic;
use super::{output_path, ActionOutcome, CoreError, DocKind, SUFFIX_PROTECT, SUFFIX_REMOVE};
use hash::{base64_encode, protection_hash, word_protection_hash, SPIN_COUNT};
use xml::{InsertSpec, Position};

const DOCX_REMOVE_TARGETS: [&[u8]; 2] = [b"documentProtection", b"writeProtection"];
const XLSX_REMOVE_TARGETS: [&[u8]; 2] = [b"sheetProtection", b"workbookProtection"];
const PPTX_REMOVE_TARGETS: [&[u8]; 1] = [b"modifyVerifier"];

/// Direct children of `worksheet` that must follow `sheetProtection` (ECMA-376 CT_Worksheet).
const WORKSHEET_FOLLOWING: &[&str] = &[
    "sheetCalcPr",
    "protectedRanges",
    "scenarios",
    "autoFilter",
    "sortState",
    "dataConsolidate",
    "customSheetViews",
    "mergeCells",
    "phoneticPr",
    "conditionalFormatting",
    "dataValidations",
    "hyperlinks",
    "printOptions",
    "pageMargins",
    "pageSetup",
    "headerFooter",
    "rowBreaks",
    "colBreaks",
    "customProperties",
    "cellWatches",
    "ignoredErrors",
    "smartTags",
    "drawing",
    "legacyDrawing",
    "legacyDrawingHF",
    "picture",
    "oleObjects",
    "controls",
    "webPublishItems",
    "tableParts",
    "extLst",
];

/// Direct children of `workbook` that must follow `workbookProtection` (CT_Workbook).
const WORKBOOK_FOLLOWING: &[&str] = &[
    "bookViews",
    "sheets",
    "functionGroups",
    "externalReferences",
    "definedNames",
    "calcPr",
    "oleSize",
    "customWorkbookViews",
    "pivotCaches",
    "smartTagPr",
    "smartTagTypes",
    "webPublishing",
    "fileRecoveryPr",
    "webPublishObjects",
    "extLst",
];

/// Leading direct children of `settings` that precede `documentProtection` (CT_Settings).
const SETTINGS_BEFORE_DOCUMENT_PROTECTION: &[&str] = &[
    "writeProtection",
    "view",
    "zoom",
    "removePersonalInformation",
    "doNotDisplayPageBoundaries",
    "displayBackgroundShape",
    "printPostScriptOverText",
    "printFractionalCharacterWidth",
    "printFormsData",
    "embedTrueTypeFonts",
    "embedSystemFonts",
    "saveSubsetFonts",
    "saveFormsData",
    "mirrorMargins",
    "alignBordersAndEdges",
    "bordersDoNotSurroundHeader",
    "bordersDoNotSurroundFooter",
    "gutterAtTop",
    "hideSpellingErrors",
    "hideGrammaticalErrors",
    "activeWritingStyle",
    "proofState",
    "formsDesign",
    "attachedTemplate",
    "linkStyles",
    "stylePaneFormatFilter",
    "stylePaneSortMethod",
    "documentType",
    "mailMerge",
    "revisionView",
    "trackRevisions",
    "doNotTrackMoves",
    "doNotTrackFormatting",
];

const PRESENTATION_FOLLOWING: &[&str] = &["extLst"];
const NO_REMOVE_TARGETS: [&[u8]; 0] = [];
const STRIP_SHEET_PROTECTION: &[&str] = &["sheetProtection"];
const STRIP_WORKBOOK_PROTECTION: &[&str] = &["workbookProtection"];
const STRIP_DOCUMENT_PROTECTION: &[&str] = &["documentProtection"];
const STRIP_MODIFY_VERIFIER: &[&str] = &["modifyVerifier"];

pub fn remove_restrictions(input: &Path, kind: DocKind) -> Result<ActionOutcome, CoreError> {
    let bytes = read_input(input)?;
    match remove_in_memory(&bytes, kind)? {
        Some(output) => {
            let path = output_path(input, SUFFIX_REMOVE);
            write_atomic(&path, &output)?;
            Ok(ActionOutcome::Created(path))
        }
        None => Ok(ActionOutcome::Skipped(skip_reason(kind).to_string())),
    }
}

pub fn apply_restrictions(
    input: &Path,
    kind: DocKind,
    password: &str,
) -> Result<ActionOutcome, CoreError> {
    let bytes = read_input(input)?;
    let output = apply_in_memory(&bytes, kind, password)?;
    let path = output_path(input, SUFFIX_PROTECT);
    write_atomic(&path, &output)?;
    Ok(ActionOutcome::Created(path))
}

fn read_input(input: &Path) -> Result<Vec<u8>, CoreError> {
    fs::read(input).map_err(|e| CoreError::io("读取文件失败", e))
}

fn skip_reason(kind: DocKind) -> &'static str {
    match kind {
        DocKind::Docx => "Word 文档未设置限制密码，无需处理",
        DocKind::Xlsx => "Excel 文档未设置保护，无需处理",
        DocKind::Pptx => "PowerPoint 演示文稿未设置修改限制，无需处理",
        DocKind::Pdf => "PDF 未设置限制密码，无需处理",
    }
}

fn zip_invalid(error: impl std::fmt::Display) -> CoreError {
    CoreError::invalid(format!("Office 文档处理失败：{error}"))
}

fn open_archive(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, CoreError> {
    // Encrypted OOXML is wrapped in an OLE compound file, not a ZIP container.
    const OLE_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    if bytes.starts_with(&OLE_MAGIC) {
        return Err(CoreError::PasswordProtected);
    }

    let archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| CoreError::invalid(format!("不是有效的 Office 文档（{e}）")))?;

    for raw_name in archive.file_names_raw() {
        let name = raw_name.strip_prefix(b"/").unwrap_or(raw_name);
        if name.eq_ignore_ascii_case(b"EncryptionInfo")
            || name.eq_ignore_ascii_case(b"EncryptedPackage")
        {
            return Err(CoreError::PasswordProtected);
        }
    }
    Ok(archive)
}

fn is_xml_part(name: &str) -> bool {
    name.len() >= 4 && name.as_bytes()[name.len() - 4..].eq_ignore_ascii_case(b".xml")
}

fn deflated_options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated)
}

fn removal_targets(kind: DocKind) -> &'static [&'static [u8]] {
    match kind {
        DocKind::Docx => &DOCX_REMOVE_TARGETS,
        DocKind::Xlsx => &XLSX_REMOVE_TARGETS,
        DocKind::Pptx => &PPTX_REMOVE_TARGETS,
        DocKind::Pdf => &NO_REMOVE_TARGETS,
    }
}

/// Returns the rebuilt archive, or `None` when no protection element was found.
fn remove_in_memory(bytes: &[u8], kind: DocKind) -> Result<Option<Vec<u8>>, CoreError> {
    let targets = removal_targets(kind);
    let mut archive = open_archive(bytes)?;
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let mut changed = false;
    let entry_count = archive.len();

    for index in 0..entry_count {
        let mut file = archive.by_index(index).map_err(zip_invalid)?;
        let name = match file.name() {
            Ok(name) => name.into_owned(),
            Err(_) => {
                writer.raw_copy_file(file).map_err(zip_invalid)?;
                continue;
            }
        };

        if is_xml_part(&name) {
            if file.encrypted() {
                return Err(CoreError::PasswordProtected);
            }
            let mut data = Vec::new();
            file.read_to_end(&mut data)
                .map_err(|e| CoreError::invalid(format!("读取 Office 部件 {name} 失败：{e}")))?;
            let (rewritten, removed) = xml::strip_elements(&data, targets)
                .map_err(|e| CoreError::invalid(format!("解析 {name} 失败：{e}")))?;
            if removed > 0 {
                drop(file);
                writer.start_file(&name, deflated_options()).map_err(zip_invalid)?;
                writer
                    .write_all(&rewritten)
                    .map_err(|e| CoreError::io("写入 Office 文档失败", e))?;
                changed = true;
                continue;
            }
            // Reading consumed the decompressor; reopen the entry so the raw copy starts at
            // its compressed bytes.
            drop(file);
            let fresh = archive.by_index(index).map_err(zip_invalid)?;
            writer.raw_copy_file(fresh).map_err(zip_invalid)?;
            continue;
        }
        writer.raw_copy_file(file).map_err(zip_invalid)?;
    }

    if !changed {
        return Ok(None);
    }
    let cursor = writer.finish().map_err(zip_invalid)?;
    Ok(Some(cursor.into_inner()))
}

#[derive(Clone, Copy)]
enum PartKind {
    Worksheet,
    Workbook,
    WordSettings,
    Presentation,
}

fn part_kind_for(name: &str, kind: DocKind) -> Option<(PartKind, bool)> {
    let lower = name.to_ascii_lowercase();
    match kind {
        DocKind::Xlsx if lower == "xl/workbook.xml" => Some((PartKind::Workbook, true)),
        DocKind::Xlsx if lower.starts_with("xl/worksheets/") && is_xml_part(name) => {
            Some((PartKind::Worksheet, false))
        }
        DocKind::Docx if lower == "word/settings.xml" => Some((PartKind::WordSettings, true)),
        DocKind::Pptx if lower == "ppt/presentation.xml" => Some((PartKind::Presentation, true)),
        _ => None,
    }
}

fn apply_in_memory(bytes: &[u8], kind: DocKind, password: &str) -> Result<Vec<u8>, CoreError> {
    let mut archive = open_archive(bytes)?;
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let mut required_seen = false;
    let entry_count = archive.len();

    for index in 0..entry_count {
        let mut file = archive.by_index(index).map_err(zip_invalid)?;
        let name = match file.name() {
            Ok(name) => name.into_owned(),
            Err(_) => {
                writer.raw_copy_file(file).map_err(zip_invalid)?;
                continue;
            }
        };

        if let Some((part, required)) = part_kind_for(&name, kind) {
            if file.encrypted() {
                return Err(CoreError::PasswordProtected);
            }
            let mut data = Vec::new();
            file.read_to_end(&mut data)
                .map_err(|e| CoreError::invalid(format!("读取 Office 部件 {name} 失败：{e}")))?;
            let modified = apply_to_part(&data, part, password)?;
            match modified {
                Some(rewritten) => {
                    if required {
                        required_seen = true;
                    }
                    drop(file);
                    writer.start_file(&name, deflated_options()).map_err(zip_invalid)?;
                    writer
                        .write_all(&rewritten)
                        .map_err(|e| CoreError::io("写入 Office 文档失败", e))?;
                    continue;
                }
                None if required => {
                    return Err(CoreError::invalid(format!(
                        "{name} 的根元素与 Office 规范不符"
                    )));
                }
                None => {
                    drop(file);
                    let fresh = archive.by_index(index).map_err(zip_invalid)?;
                    writer.raw_copy_file(fresh).map_err(zip_invalid)?;
                    continue;
                }
            }
        }
        writer.raw_copy_file(file).map_err(zip_invalid)?;
    }

    if !required_seen {
        let missing = match kind {
            DocKind::Xlsx => "xl/workbook.xml",
            DocKind::Docx => "word/settings.xml",
            DocKind::Pptx => "ppt/presentation.xml",
            DocKind::Pdf => "Office 主部件",
        };
        return Err(CoreError::invalid(format!("缺少 {missing} 部件")));
    }

    let cursor = writer.finish().map_err(zip_invalid)?;
    Ok(cursor.into_inner())
}

fn fresh_salt() -> Result<[u8; 16], CoreError> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt)
        .map_err(|e| CoreError::io("生成随机数失败", std::io::Error::other(e.to_string())))?;
    Ok(salt)
}

fn attr(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_string(), value.into())
}

fn apply_to_part(
    data: &[u8],
    part: PartKind,
    password: &str,
) -> Result<Option<Vec<u8>>, CoreError> {
    let salt = fresh_salt()?;
    let salt_b64 = base64_encode(&salt);

    let (root_local, element_local, strip_direct, position, prefix_attributes, attrs) = match part {
        PartKind::Worksheet => {
            let digest = protection_hash(password, &salt);
            (
                "worksheet",
                "sheetProtection",
                STRIP_SHEET_PROTECTION,
                Position::BeforeFirstOf(WORKSHEET_FOLLOWING),
                false,
                vec![
                    attr("algorithmName", "SHA-512"),
                    attr("hashValue", base64_encode(&digest)),
                    attr("saltValue", salt_b64),
                    attr("spinCount", SPIN_COUNT.to_string()),
                    attr("sheet", "1"),
                    attr("objects", "1"),
                ],
            )
        }
        PartKind::Workbook => {
            let digest = protection_hash(password, &salt);
            (
                "workbook",
                "workbookProtection",
                STRIP_WORKBOOK_PROTECTION,
                Position::BeforeFirstOf(WORKBOOK_FOLLOWING),
                false,
                vec![
                    attr("workbookAlgorithmName", "SHA-512"),
                    attr("workbookHashValue", base64_encode(&digest)),
                    attr("workbookSaltValue", salt_b64),
                    attr("workbookSpinCount", SPIN_COUNT.to_string()),
                    attr("lockStructure", "1"),
                ],
            )
        }
        PartKind::WordSettings => {
            let digest = word_protection_hash(password, &salt);
            (
                "settings",
                "documentProtection",
                STRIP_DOCUMENT_PROTECTION,
                Position::AfterLeading(SETTINGS_BEFORE_DOCUMENT_PROTECTION),
                true,
                vec![
                    attr("edit", "readOnly"),
                    attr("enforcement", "1"),
                    attr("cryptProviderType", "rsaAES"),
                    attr("cryptAlgorithmClass", "hash"),
                    attr("cryptAlgorithmType", "typeAny"),
                    attr("cryptAlgorithmSid", "14"),
                    attr("cryptSpinCount", SPIN_COUNT.to_string()),
                    attr("hash", base64_encode(&digest)),
                    attr("salt", salt_b64),
                ],
            )
        }
        PartKind::Presentation => {
            let digest = protection_hash(password, &salt);
            (
                "presentation",
                "modifyVerifier",
                STRIP_MODIFY_VERIFIER,
                Position::BeforeFirstOf(PRESENTATION_FOLLOWING),
                false,
                vec![
                    attr("cryptProviderType", "rsaAES"),
                    attr("cryptAlgorithmClass", "hash"),
                    attr("cryptAlgorithmType", "typeAny"),
                    attr("cryptAlgorithmSid", "14"),
                    attr("spinCount", SPIN_COUNT.to_string()),
                    attr("saltData", salt_b64),
                    attr("hashData", base64_encode(&digest)),
                ],
            )
        }
    };

    let spec = InsertSpec {
        root_local,
        element_local,
        strip_direct,
        position,
        prefix_attributes,
        attrs: &attrs,
    };
    xml::insert_element(data, &spec).map_err(|e| CoreError::invalid(format!("XML 处理失败：{e}")))
}

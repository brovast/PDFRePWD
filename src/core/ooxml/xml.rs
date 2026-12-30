//! Minimal, namespace-agnostic XML editing for OOXML parts.
//!
//! Elements are matched by local name (ignoring any prefix) and written back as raw events, so
//! everything that is not intentionally changed stays byte-for-byte identical.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use quick_xml::Writer;

pub(crate) fn local_name(raw: &str) -> &str {
    match raw.rfind(':') {
        Some(i) => &raw[i + 1..],
        None => raw,
    }
}

fn prefix_of(raw: &str) -> &str {
    match raw.find(':') {
        Some(i) => &raw[..i],
        None => "",
    }
}

fn read_root_name(xml: &[u8]) -> Result<Option<String>, String> {
    let mut reader = Reader::from_reader(xml);
    loop {
        match reader
            .read_event()
            .map_err(|e| format!("XML 解析错误：{e}"))?
        {
            Event::Start(e) | Event::Empty(e) => {
                return Ok(Some(e.name().as_ref().to_string()));
            }
            Event::Eof => return Ok(None),
            _ => {}
        }
    }
}

fn write_error(e: std::io::Error) -> String {
    format!("XML 写入错误：{e}")
}

fn write_original_bom(writer: &mut Writer<Vec<u8>>, xml: &[u8]) -> Result<(), String> {
    if xml.starts_with(&[0xEF, 0xBB, 0xBF]) {
        writer.write_bom().map_err(write_error)?;
    }
    Ok(())
}

/// Removes every element whose local name is in `targets`, including its whole subtree.
/// Returns the rewritten document and how many elements were removed.
pub(crate) fn strip_elements(xml: &[u8], targets: &[&[u8]]) -> Result<(Vec<u8>, usize), String> {
    let mut reader = Reader::from_reader(xml);
    let mut writer = Writer::new(Vec::with_capacity(xml.len()));
    write_original_bom(&mut writer, xml)?;
    let mut skip_depth = 0usize;
    let mut removed = 0usize;

    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("XML 解析错误：{e}"))?;
        match event {
            Event::Eof => break,
            Event::Start(e) => {
                if skip_depth > 0 {
                    skip_depth += 1;
                } else if targets
                    .iter()
                    .any(|target| *target == local_name(e.name().as_ref()).as_bytes())
                {
                    removed += 1;
                    skip_depth = 1;
                } else {
                    writer.write_event(Event::Start(e)).map_err(write_error)?;
                }
            }
            Event::Empty(e) => {
                if skip_depth == 0 {
                    if targets
                        .iter()
                        .any(|target| *target == local_name(e.name().as_ref()).as_bytes())
                    {
                        removed += 1;
                    } else {
                        writer.write_event(Event::Empty(e)).map_err(write_error)?;
                    }
                }
            }
            Event::End(_) if skip_depth > 0 => {
                skip_depth -= 1;
            }
            other => {
                if skip_depth == 0 {
                    writer.write_event(other).map_err(write_error)?;
                }
            }
        }
    }

    Ok((writer.into_inner(), removed))
}

/// Where a new direct child of the root element is placed.
pub(crate) enum Position<'a> {
    /// Before the first direct child whose local name is in the list, else before the root end.
    BeforeFirstOf(&'a [&'a str]),
    /// Before the first direct child whose local name is NOT in the list, else before the root
    /// end (i.e. after all leading children named in the list).
    AfterLeading(&'a [&'a str]),
}

pub(crate) struct InsertSpec<'a> {
    pub root_local: &'a str,
    pub element_local: &'a str,
    /// Existing direct children with these local names are removed before inserting the new one.
    pub strip_direct: &'a [&'a str],
    pub position: Position<'a>,
    /// Whether attribute names carry the root element's namespace prefix.
    pub prefix_attributes: bool,
    /// Attribute local names and values, in output order.
    pub attrs: &'a [(String, String)],
}

/// Replaces an element under the root with a freshly built empty element (self-closing tag).
/// Returns `Ok(None)` when the document's root local name does not match `spec.root_local`.
pub(crate) fn insert_element(
    xml: &[u8],
    spec: &InsertSpec<'_>,
) -> Result<Option<Vec<u8>>, String> {
    let root = match read_root_name(xml)? {
        Some(root) => root,
        None => return Ok(None),
    };
    if local_name(&root) != spec.root_local {
        return Ok(None);
    }

    let prefix = prefix_of(&root).to_string();
    let qualify = |local: &str| -> String {
        if prefix.is_empty() {
            local.to_string()
        } else {
            format!("{prefix}:{local}")
        }
    };

    let mut new_element = BytesStart::new(qualify(spec.element_local));
    for (name, value) in spec.attrs {
        let attr_name = if spec.prefix_attributes {
            qualify(name)
        } else {
            name.clone()
        };
        new_element.push_attribute((attr_name.as_str(), value.as_str()));
    }
    let new_element = new_element.into_owned();

    let is_stripped = |local: &str| spec.strip_direct.iter().any(|name| *name == local);
    let should_insert_before = |local: &str| match spec.position {
        Position::BeforeFirstOf(names) => names.iter().any(|name| *name == local),
        Position::AfterLeading(names) => !names.iter().any(|name| *name == local),
    };
    let emit_new = |writer: &mut Writer<Vec<u8>>, element: &BytesStart<'static>| {
        writer
            .write_event(Event::Empty(element.clone()))
            .map_err(write_error)
    };

    let mut reader = Reader::from_reader(xml);
    let mut writer = Writer::new(Vec::with_capacity(xml.len() + 512));
    write_original_bom(&mut writer, xml)?;
    // Number of currently open elements; 1 means only the root is open.
    let mut depth = 0usize;
    // Nesting depth remaining inside a removed direct-child subtree.
    let mut skip_depth = 0usize;
    let mut inserted = false;
    // Set when the root itself was `<root/>`: it is rewritten as a normal start/end pair.
    let mut empty_root: Option<BytesStart<'static>> = None;

    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("XML 解析错误：{e}"))?;
        match event {
            Event::Eof => {
                if depth == 1 {
                    if !inserted {
                        emit_new(&mut writer, &new_element)?;
                    }
                    if let Some(root_start) = empty_root.take() {
                        writer
                            .write_event(Event::End(root_start.to_end()))
                            .map_err(write_error)?;
                    }
                }
                break;
            }
            Event::Start(e) => {
                if skip_depth > 0 {
                    skip_depth += 1;
                    continue;
                }
                if depth == 0 {
                    writer.write_event(Event::Start(e)).map_err(write_error)?;
                    depth = 1;
                } else if depth == 1 {
                    let local = local_name(e.name().as_ref()).to_string();
                    if is_stripped(&local) {
                        skip_depth = 1;
                        continue;
                    }
                    if !inserted && should_insert_before(&local) {
                        emit_new(&mut writer, &new_element)?;
                        inserted = true;
                    }
                    writer.write_event(Event::Start(e)).map_err(write_error)?;
                    depth = 2;
                } else {
                    writer.write_event(Event::Start(e)).map_err(write_error)?;
                    depth += 1;
                }
            }
            Event::Empty(e) => {
                if skip_depth > 0 {
                    continue;
                }
                if depth == 0 {
                    // Convert an empty root into a start tag so a child can be inserted.
                    writer
                        .write_event(Event::Start(e.clone()))
                        .map_err(write_error)?;
                    empty_root = Some(e.into_owned());
                    depth = 1;
                } else if depth == 1 {
                    let local = local_name(e.name().as_ref()).to_string();
                    if is_stripped(&local) {
                        continue;
                    }
                    if !inserted && should_insert_before(&local) {
                        emit_new(&mut writer, &new_element)?;
                        inserted = true;
                    }
                    writer.write_event(Event::Empty(e)).map_err(write_error)?;
                } else {
                    writer.write_event(Event::Empty(e)).map_err(write_error)?;
                }
            }
            Event::End(e) => {
                if skip_depth > 0 {
                    skip_depth -= 1;
                    continue;
                }
                if depth == 1 {
                    if !inserted {
                        emit_new(&mut writer, &new_element)?;
                        inserted = true;
                    }
                    writer.write_event(Event::End(e)).map_err(write_error)?;
                    depth = 0;
                } else if depth > 1 {
                    writer.write_event(Event::End(e)).map_err(write_error)?;
                    depth -= 1;
                } else {
                    writer.write_event(Event::End(e)).map_err(write_error)?;
                }
            }
            other => {
                if skip_depth == 0 {
                    writer.write_event(other).map_err(write_error)?;
                }
            }
        }
    }

    Ok(Some(writer.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(xml: &str, targets: &[&[u8]]) -> (String, usize) {
        let (out, removed) = strip_elements(xml.as_bytes(), targets).unwrap();
        (String::from_utf8(out).unwrap(), removed)
    }

    #[test]
    fn strip_self_closing_and_nested_subtree() {
        let xml = concat!(
            "<?xml version=\"1.0\"?>\n<w:settings xmlns:w=\"urn:w\">",
            "<w:zoom w:percent=\"90\"/>",
            "<w:documentProtection w:edit=\"readOnly\"><w:inner><w:documentProtection/></w:inner></w:documentProtection>",
            "<w:writeProtection/>",
            "<w:other>keep me</w:other>",
            "</w:settings>"
        );
        let (out, removed) = strip(xml, &[b"documentProtection", b"writeProtection"]);
        assert_eq!(removed, 2);
        assert_eq!(
            out,
            concat!(
                "<?xml version=\"1.0\"?>\n<w:settings xmlns:w=\"urn:w\">",
                "<w:zoom w:percent=\"90\"/>",
                "<w:other>keep me</w:other>",
                "</w:settings>"
            )
        );
    }

    #[test]
    fn strip_matches_local_name_with_or_without_prefix() {
        let xml = "<root><sheetProtection a=\"1\"/><x:sheetProtection><child/></x:sheetProtection><x:keep/></root>";
        let (out, removed) = strip(xml, &[b"sheetProtection"]);
        assert_eq!(removed, 2);
        assert_eq!(out, "<root><x:keep/></root>");
        assert_eq!(strip(xml, &[b"missing"]), (xml.to_string(), 0));
    }

    #[test]
    fn strip_preserves_bom_declaration_and_text() {
        let mut xml = vec![0xEF, 0xBB, 0xBF];
        xml.extend_from_slice("<?xml version=\"1.0\" encoding=\"UTF-8\"?><root>a &amp; b<modifyVerifier x=\"1\"/>c</root>".as_bytes());
        let (out, removed) = strip_elements(&xml, &[b"modifyVerifier"]).unwrap();
        assert_eq!(removed, 1);
        let mut expected = vec![0xEF, 0xBB, 0xBF];
        expected.extend_from_slice(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><root>a &amp; bc</root>".as_bytes(),
        );
        assert_eq!(out, expected);
    }

    #[test]
    fn strip_malformed_xml_returns_error_not_panic() {
        assert!(strip_elements(b"<root><a></root>", &[b"a"]).is_err());
    }

    #[test]
    fn insert_before_first_matching_sibling_with_root_prefix() {
        let xml = "<p:presentation xmlns:p=\"urn:p\"><p:sldSz/><p:extLst><p:ext/></p:extLst></p:presentation>";
        let attrs = vec![("spinCount".to_string(), "100000".to_string())];
        let spec = InsertSpec {
            root_local: "presentation",
            element_local: "modifyVerifier",
            strip_direct: &["modifyVerifier"],
            position: Position::BeforeFirstOf(&["extLst"]),
            prefix_attributes: true,
            attrs: &attrs,
        };
        let out = insert_element(xml.as_bytes(), &spec).unwrap().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<p:presentation xmlns:p=\"urn:p\"><p:sldSz/><p:modifyVerifier p:spinCount=\"100000\"/><p:extLst><p:ext/></p:extLst></p:presentation>"
        );
    }

    #[test]
    fn insert_replaces_existing_direct_child_only_and_keeps_nested_one() {
        let xml = "<worksheet><sheetData/><sheetProtection hashValue=\"old\"/><pageMargins><x:sheetProtection xmlns:x=\"urn:x\"/></pageMargins></worksheet>";
        let attrs = vec![("sheet".to_string(), "1".to_string())];
        let spec = InsertSpec {
            root_local: "worksheet",
            element_local: "sheetProtection",
            strip_direct: &["sheetProtection"],
            position: Position::BeforeFirstOf(&["pageMargins"]),
            prefix_attributes: false,
            attrs: &attrs,
        };
        let out = insert_element(xml.as_bytes(), &spec).unwrap().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<worksheet><sheetData/><sheetProtection sheet=\"1\"/><pageMargins><x:sheetProtection xmlns:x=\"urn:x\"/></pageMargins></worksheet>"
        );
    }

    #[test]
    fn insert_at_root_end_when_no_following_sibling() {
        let xml = "<w:settings xmlns:w=\"urn:w\"><w:zoom/><w:defaultTabStop/></w:settings>";
        let attrs = vec![("w:edit".to_string(), "readOnly".to_string())];
        let spec = InsertSpec {
            root_local: "settings",
            element_local: "documentProtection",
            strip_direct: &["documentProtection"],
            position: Position::AfterLeading(&["zoom"]),
            prefix_attributes: false,
            attrs: &attrs,
        };
        let out = insert_element(xml.as_bytes(), &spec).unwrap().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<w:settings xmlns:w=\"urn:w\"><w:zoom/><w:documentProtection w:edit=\"readOnly\"/><w:defaultTabStop/></w:settings>"
        );
    }

    #[test]
    fn insert_after_all_leading_children_or_before_root_end() {
        let attrs = vec![("w:edit".to_string(), "readOnly".to_string())];
        let spec = InsertSpec {
            root_local: "settings",
            element_local: "documentProtection",
            strip_direct: &["documentProtection"],
            position: Position::AfterLeading(&["zoom", "proofState"]),
            prefix_attributes: false,
            attrs: &attrs,
        };
        let only_leading = "<w:settings><w:zoom/><w:proofState/></w:settings>";
        let out = insert_element(only_leading.as_bytes(), &spec).unwrap().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<w:settings><w:zoom/><w:proofState/><w:documentProtection w:edit=\"readOnly\"/></w:settings>"
        );
        let with_other = "<w:settings><w:zoom/><w:proofState/><w:compat/></w:settings>";
        let out = insert_element(with_other.as_bytes(), &spec).unwrap().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<w:settings><w:zoom/><w:proofState/><w:documentProtection w:edit=\"readOnly\"/><w:compat/></w:settings>"
        );
    }

    #[test]
    fn insert_into_empty_root_and_prefix_attributes_from_root() {
        let xml = "<?xml version=\"1.0\"?><w:settings xmlns:w=\"urn:w\"/>";
        let attrs = vec![("edit".to_string(), "readOnly".to_string())];
        let spec = InsertSpec {
            root_local: "settings",
            element_local: "documentProtection",
            strip_direct: &["documentProtection"],
            position: Position::AfterLeading(&["zoom"]),
            prefix_attributes: true,
            attrs: &attrs,
        };
        let out = insert_element(xml.as_bytes(), &spec).unwrap().unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "<?xml version=\"1.0\"?><w:settings xmlns:w=\"urn:w\"><w:documentProtection w:edit=\"readOnly\"/></w:settings>"
        );
    }

    #[test]
    fn insert_ignores_root_mismatch() {
        let attrs = Vec::new();
        let spec = InsertSpec {
            root_local: "worksheet",
            element_local: "sheetProtection",
            strip_direct: &["sheetProtection"],
            position: Position::BeforeFirstOf(&["pageMargins"]),
            prefix_attributes: false,
            attrs: &attrs,
        };
        assert!(insert_element(b"<workbook/>", &spec).unwrap().is_none());
    }
}

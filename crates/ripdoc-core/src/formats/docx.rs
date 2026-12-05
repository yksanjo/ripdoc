//! DOCX extraction.
//!
//! A .docx file is a zip archive; the body lives in `word/document.xml`.
//! We stream it with quick-xml (no DOM), mapping paragraph styles to heading
//! levels via `word/styles.xml`, numbered/bulleted paragraphs to list items,
//! and tables to `cell | cell` rows. Deleted tracked-change text
//! (`w:delText`) is ignored because we only read `w:t`.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use crate::{Block, BlockKind, Error, Format, Result};

fn parse_err(message: impl ToString) -> Error {
    Error::Parse {
        format: Format::Docx,
        message: message.to_string(),
    }
}

pub fn extract(bytes: &[u8]) -> Result<(Vec<Block>, Option<u32>)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(parse_err)?;
    let styles = match read_entry(&mut archive, "word/styles.xml") {
        Ok(xml) => heading_styles(&xml),
        Err(_) => HashMap::new(),
    };
    let body = read_entry(&mut archive, "word/document.xml")?;
    let blocks = parse_body(&body, &styles)?;
    Ok((blocks, None))
}

fn read_entry(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String> {
    let mut file = archive
        .by_name(name)
        .map_err(|e| parse_err(format!("{name}: {e}")))?;
    let mut out = String::new();
    file.read_to_string(&mut out)
        .map_err(|e| parse_err(format!("{name}: {e}")))?;
    Ok(out)
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.try_get_attribute(name).ok().flatten().and_then(|a| {
        a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .ok()
            .map(|v| v.into_owned())
    })
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Marker stored in the style map for list styles ("List Bullet", or any
/// style that carries its own numbering).
const LIST_STYLE: u8 = 0;

/// Map style ids to heading levels (from the style name, e.g. "heading 2",
/// or an explicit outline level) or to [`LIST_STYLE`].
fn heading_styles(xml: &str) -> HashMap<String, u8> {
    let mut map = HashMap::new();
    let mut reader = Reader::from_str(xml);
    let mut current: Option<String> = None;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(e.name().as_ref()) {
                "style" => current = attr(&e, "w:styleId"),
                "name" => {
                    if let (Some(id), Some(name)) = (&current, attr(&e, "w:val")) {
                        let lower = name.to_lowercase();
                        if lower == "title" {
                            map.insert(id.clone(), 1);
                        } else if let Some(n) = lower.strip_prefix("heading ") {
                            if let Ok(level) = n.trim().parse::<u8>() {
                                map.insert(id.clone(), level.clamp(1, 9));
                            }
                        } else if lower.starts_with("list") {
                            map.entry(id.clone()).or_insert(LIST_STYLE);
                        }
                    }
                }
                "numPr" => {
                    if let Some(id) = &current {
                        map.entry(id.clone()).or_insert(LIST_STYLE);
                    }
                }
                "outlineLvl" => {
                    if let (Some(id), Some(v)) = (&current, attr(&e, "w:val")) {
                        if let Ok(level) = v.parse::<u8>() {
                            if level < 9 {
                                map.entry(id.clone()).or_insert(level + 1);
                            }
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::End(e)) if local(e.name().as_ref()) == "style" => current = None,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

fn style_level(style: &str, styles: &HashMap<String, u8>) -> Option<u8> {
    if let Some(level) = styles.get(style) {
        return Some(*level);
    }
    let lower = style.to_lowercase();
    if lower == "title" {
        return Some(1);
    }
    lower
        .strip_prefix("heading")
        .and_then(|n| n.trim().parse::<u8>().ok())
        .map(|l| l.clamp(1, 9))
}

#[derive(Default)]
struct State {
    para: String,
    style: Option<String>,
    is_list: bool,
    in_text: bool,
    table_depth: usize,
    row: Vec<String>,
    cell: String,
    rows: Vec<String>,
}

fn parse_body(xml: &str, styles: &HashMap<String, u8>) -> Result<Vec<Block>> {
    let mut reader = Reader::from_str(xml);
    let mut blocks = Vec::new();
    let mut st = State::default();

    loop {
        let event = reader.read_event().map_err(parse_err)?;
        match event {
            Event::Start(e) => match local(e.name().as_ref()) {
                "p" => {
                    st.para.clear();
                    st.style = None;
                    st.is_list = false;
                }
                "t" => st.in_text = true,
                "tbl" => {
                    st.table_depth += 1;
                    if st.table_depth == 1 {
                        st.rows.clear();
                    }
                }
                "tr" if st.table_depth == 1 => st.row.clear(),
                "tc" if st.table_depth == 1 => st.cell.clear(),
                "numPr" => st.is_list = true,
                _ => {}
            },
            Event::Empty(e) => match local(e.name().as_ref()) {
                "pStyle" => st.style = attr(&e, "w:val"),
                "tab" => st.para.push('\t'),
                "br" | "cr" => st.para.push('\n'),
                "numPr" => st.is_list = true,
                _ => {}
            },
            Event::Text(t) if st.in_text => st.para.push_str(&t.xml10_content()),
            Event::GeneralRef(r) if st.in_text => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    st.para.push(c);
                } else {
                    let named = match r.xml10_content().as_ref() {
                        "lt" => '<',
                        "gt" => '>',
                        "amp" => '&',
                        "quot" => '"',
                        "apos" => '\'',
                        _ => ' ',
                    };
                    st.para.push(named);
                }
            }
            Event::End(e) => match local(e.name().as_ref()) {
                "t" => st.in_text = false,
                "p" => {
                    let text = crate::normalize_ws(&st.para);
                    if st.table_depth > 0 {
                        if !text.is_empty() {
                            if !st.cell.is_empty() {
                                st.cell.push(' ');
                            }
                            st.cell.push_str(&text);
                        }
                    } else if !text.is_empty() {
                        let kind = match st.style.as_deref().and_then(|s| style_level(s, styles)) {
                            Some(LIST_STYLE) => BlockKind::ListItem,
                            Some(level) => BlockKind::Heading { level },
                            None if st.is_list => BlockKind::ListItem,
                            None => BlockKind::Paragraph,
                        };
                        blocks.push(Block::new(kind, text));
                    }
                    st.para.clear();
                }
                "tc" if st.table_depth == 1 => st.row.push(std::mem::take(&mut st.cell)),
                "tr" if st.table_depth == 1 => {
                    if st.row.iter().any(|c| !c.is_empty()) {
                        st.rows.push(st.row.join(" | "));
                    }
                    st.row.clear();
                }
                "tbl" => {
                    st.table_depth = st.table_depth.saturating_sub(1);
                    if st.table_depth == 0 && !st.rows.is_empty() {
                        blocks.push(Block::new(BlockKind::Table, st.rows.join("\n")));
                        st.rows.clear();
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = r#"<?xml version="1.0"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Overview</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Fast </w:t></w:r><w:r><w:t>&amp; safe.</w:t></w:r><w:r><w:delText>gone</w:delText></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>first item</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>Name</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Score</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>ripdoc</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>99</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#;

    #[test]
    fn parses_headings_paragraphs_lists_tables() {
        let blocks = parse_body(DOC, &HashMap::new()).unwrap();
        assert_eq!(blocks.len(), 4);
        assert_eq!(
            blocks[0],
            Block::new(BlockKind::Heading { level: 1 }, "Overview")
        );
        assert_eq!(blocks[1], Block::new(BlockKind::Paragraph, "Fast & safe."));
        assert_eq!(blocks[2], Block::new(BlockKind::ListItem, "first item"));
        assert_eq!(
            blocks[3],
            Block::new(BlockKind::Table, "Name | Score\nripdoc | 99")
        );
    }

    #[test]
    fn custom_heading_styles() {
        let styles = r#"<w:styles xmlns:w="x"><w:style w:styleId="MyH"><w:name w:val="heading 3"/></w:style>
            <w:style w:styleId="Outline"><w:name w:val="Fancy"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            <w:style w:styleId="ListBullet"><w:name w:val="List Bullet"/></w:style></w:styles>"#;
        let map = heading_styles(styles);
        assert_eq!(map.get("MyH"), Some(&3));
        assert_eq!(map.get("Outline"), Some(&2));
        assert_eq!(map.get("ListBullet"), Some(&LIST_STYLE));
    }
}

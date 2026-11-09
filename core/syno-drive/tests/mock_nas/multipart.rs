use std::collections::HashMap;

pub fn boundary(content_type: &str) -> Option<String> {
    content_type
        .split(';')
        .map(str::trim)
        .find_map(|p| p.strip_prefix("boundary="))
        .map(|b| b.trim_matches('"').to_owned())
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    haystack.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// Offset of the first byte of the `file` part's content, once its headers have arrived.
fn file_content_start(body: &[u8]) -> Option<usize> {
    let header = find(body, b"name=\"file\"", 0)?;
    find(body, b"\r\n\r\n", header).map(|end| end + 4)
}

/// The `file` content that has arrived so far. With `exclude_possible_trailer`, while the closing
/// delimiter has not arrived, the last `delimiter + 4` bytes are not counted because they may belong to it.
pub fn file_content<'a>(body: &'a [u8], boundary: &str, exclude_possible_trailer: bool) -> &'a [u8] {
    let Some(start) = file_content_start(body) else { return &[] };
    let delimiter = format!("\r\n--{boundary}");
    let unknown_tail = if exclude_possible_trailer { delimiter.len() + 4 } else { 0 };
    let end =
        find(body, delimiter.as_bytes(), start).unwrap_or_else(|| body.len().saturating_sub(unknown_tail).max(start));
    &body[start..end]
}

pub struct Parsed {
    pub fields: HashMap<String, String>,
    pub file: Vec<u8>,
}

/// Parses a complete multipart body whose last part is `file`.
pub fn parse(body: &[u8], boundary: &str) -> Option<Parsed> {
    let delimiter = format!("\r\n--{boundary}");
    let mut fields = HashMap::new();
    let mut file = None;
    let mut cursor = find(body, format!("--{boundary}").as_bytes(), 0)? + boundary.len() + 2;
    loop {
        if body.get(cursor..cursor + 2)? == b"--" {
            break;
        }
        let headers_end = find(body, b"\r\n\r\n", cursor)?;
        let headers = std::str::from_utf8(&body[cursor..headers_end]).ok()?;
        let content_start = headers_end + 4;
        let content_end = find(body, delimiter.as_bytes(), content_start)?;
        let name = headers.split("name=\"").nth(1)?.split('"').next()?.to_owned();
        let content = &body[content_start..content_end];
        if name == "file" {
            file = Some(content.to_vec());
        } else {
            fields.insert(name, String::from_utf8(content.to_vec()).ok()?);
        }
        cursor = content_end + delimiter.len();
    }
    Some(Parsed { fields, file: file? })
}

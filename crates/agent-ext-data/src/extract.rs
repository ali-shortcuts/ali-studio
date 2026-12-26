//! Extractors: CSV/TSV, JSON/NDJSON, XML, HTML tables.
//! Each returns typed tables + provenance + warnings; none does I/O.

use crate::{check_limits, check_table_limits, parse_scalar, DataError, DataResult, Limits, Table, Value};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceFormat {
    Csv,
    Json,
    Xml,
    Html,
}

impl SourceFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Csv => "csv",
            Self::Json => "json",
            Self::Xml => "xml",
            Self::Html => "html",
        }
    }
}

/// Extraction result: tables plus everything an agent needs to judge
/// trust — where they came from and what had to be repaired.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Extracted {
    pub source_name: String,
    pub format: SourceFormat,
    pub tables: Vec<Table>,
    pub warnings: Vec<String>,
}

impl Extracted {
    pub fn first_table(&self) -> DataResult<&Table> {
        self.tables
            .first()
            .ok_or(DataError::NoTableFound { format: self.format.as_str() })
    }
    pub fn table_named(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|t| t.name.eq_ignore_ascii_case(name))
    }
}

fn finish(
    source_name: &str,
    format: SourceFormat,
    tables: Vec<Table>,
    warnings: Vec<String>,
    limits: &Limits,
) -> DataResult<Extracted> {
    if tables.len() > limits.max_tables {
        return Err(DataError::TooLarge { what: "tables", limit: limits.max_tables, got: tables.len() });
    }
    if tables.is_empty() {
        return Err(DataError::NoTableFound { format: format.as_str() });
    }
    for t in &tables {
        check_table_limits(t, limits)?;
    }
    Ok(Extracted { source_name: source_name.to_string(), format, tables, warnings })
}

/// Sniff by file-name extension first, then by content shape.
pub fn detect_format(source_name: &str, input: &str) -> Option<SourceFormat> {
    let lower = source_name.to_ascii_lowercase();
    for (ext, fmt) in [
        (".csv", SourceFormat::Csv),
        (".tsv", SourceFormat::Csv),
        (".json", SourceFormat::Json),
        (".ndjson", SourceFormat::Json),
        (".jsonl", SourceFormat::Json),
        (".xml", SourceFormat::Xml),
        (".html", SourceFormat::Html),
        (".htm", SourceFormat::Html),
    ] {
        if lower.ends_with(ext) {
            return Some(fmt);
        }
    }
    let head = input.trim_start_matches('\u{feff}').trim_start();
    if head.starts_with('{') || head.starts_with('[') {
        Some(SourceFormat::Json)
    } else if head.starts_with('<') {
        // Floor to a char boundary: byte 512 can fall inside a
        // multibyte char (e.g. Persian HTML), and slicing there
        // panicked instead of sniffing the format.
        let mut cut = head.len().min(512);
        while cut > 0 && !head.is_char_boundary(cut) {
            cut -= 1;
        }
        let h = head[..cut].to_ascii_lowercase();
        if h.contains("<html") || h.contains("<table") || h.contains("<!doctype html") {
            Some(SourceFormat::Html)
        } else {
            Some(SourceFormat::Xml)
        }
    } else if head.lines().next().is_some_and(|l| l.contains(',') || l.contains('\t') || l.contains(';')) {
        Some(SourceFormat::Csv)
    } else {
        None
    }
}

pub fn extract_auto(source_name: &str, input: &str, limits: &Limits) -> DataResult<Extracted> {
    match detect_format(source_name, input) {
        Some(SourceFormat::Csv) => extract_csv(source_name, input, &CsvOptions::default(), limits),
        Some(SourceFormat::Json) => extract_json(source_name, input, limits),
        Some(SourceFormat::Xml) => extract_xml(source_name, input, limits),
        Some(SourceFormat::Html) => extract_html_tables(source_name, input, limits),
        None => Err(DataError::Parse {
            format: "auto",
            message: "could not detect csv/json/xml/html from name or content".into(),
        }),
    }
}

// ---------------------------------------------------------------- CSV

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CsvOptions {
    /// `None` = sniff among `, ; \t |` from the first line.
    pub delimiter: Option<u8>,
    pub has_header: bool,
}
impl Default for CsvOptions {
    fn default() -> Self {
        Self { delimiter: None, has_header: true }
    }
}

fn sniff_delimiter(input: &str) -> u8 {
    let first = input.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    [b',', b';', b'\t', b'|']
        .into_iter()
        .max_by_key(|d| {
            let mut in_q = false;
            let mut n = 0;
            for b in first.bytes() {
                match b {
                    b'"' => in_q = !in_q,
                    x if x == *d && !in_q => n += 1,
                    _ => {}
                }
            }
            n
        })
        .unwrap_or(b',')
}

/// RFC-4180-style rows: quoted fields, `""` escapes, embedded
/// delimiters/newlines, CRLF, UTF-8 BOM. Hand-written so the crate
/// stays dependency-light and behaviour is auditable.
/// Rows plus, per row, whether any field was quoted (a quoted
/// empty field is a record, not a blank line), and whether a quote
/// was left unterminated at EOF (malformed input the caller must
/// warn about instead of silently swallowing the rest of the file
/// into one field).
fn parse_delimited(input: &str, delim: u8) -> (Vec<Vec<String>>, Vec<bool>, bool) {
    let text = input.trim_start_matches('\u{feff}');
    let bytes: Vec<char> = text.chars().collect();
    let d = delim as char;
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut quoted_flags: Vec<bool> = Vec::new();
    let mut row_quoted = false;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_quotes {
            if c == '"' {
                if bytes.get(i + 1) == Some(&'"') {
                    field.push('"');
                    i += 2;
                    continue;
                }
                in_quotes = false;
            } else {
                field.push(c);
            }
        } else if c == '"' && !field_started {
            in_quotes = true;
            field_started = true;
            row_quoted = true;
        } else if c == d {
            row.push(std::mem::take(&mut field));
            field_started = false;
        } else if c == '\n' || c == '\r' {
            if c == '\r' && bytes.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut field));
            field_started = false;
            rows.push(std::mem::take(&mut row));
            quoted_flags.push(std::mem::take(&mut row_quoted));
        } else {
            field.push(c);
            field_started = true;
        }
        i += 1;
    }
    if field_started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
        quoted_flags.push(row_quoted);
    }
    (rows, quoted_flags, in_quotes)
}

pub fn extract_csv(
    source_name: &str,
    input: &str,
    options: &CsvOptions,
    limits: &Limits,
) -> DataResult<Extracted> {
    check_limits(input, limits)?;
    let delim = options.delimiter.unwrap_or_else(|| sniff_delimiter(input));
    let (raw, quoted, unterminated) = parse_delimited(input, delim);
    let before = raw.len();
    let raw: Vec<Vec<String>> = raw
        .into_iter()
        .zip(quoted)
        .filter(|(r, q)| *q || !(r.len() == 1 && r[0].trim().is_empty()))
        .map(|(r, _)| r)
        .collect();
    let mut warnings = Vec::new();
    if unterminated {
        warnings.push("unterminated quoted field at end of input; trailing rows may be merged".into());
    }
    if raw.len() < before {
        warnings.push(format!("{} blank line(s) skipped", before - raw.len()));
    }
    if raw.is_empty() {
        return Err(DataError::NoTableFound { format: "csv" });
    }
    let (columns, data) = if options.has_header {
        (raw[0].clone(), raw[1..].to_vec())
    } else {
        let w = raw.iter().map(|r| r.len()).max().unwrap_or(0);
        ((1..=w).map(|i| format!("col{i}")).collect(), raw)
    };
    let rows: Vec<Vec<Value>> =
        data.iter().map(|r| r.iter().map(|c| parse_scalar(c)).collect()).collect();
    let (table, mut w) = Table::new(base_name(source_name), columns, rows);
    warnings.append(&mut w);
    finish(source_name, SourceFormat::Csv, vec![table], warnings, limits)
}

fn base_name(source_name: &str) -> String {
    let file = source_name.rsplit(['/', '\\']).next().unwrap_or(source_name);
    match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ if !file.is_empty() => file.to_string(),
        _ => "table".to_string(),
    }
}

// --------------------------------------------------------------- JSON

fn json_scalar(v: &serde_json::Value) -> Value {
    match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(*b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Int(i)
            } else if let Some(u) = n.as_u64() {
                // Beyond i64: keep exact text rather than a lossy float.
                if u <= i64::MAX as u64 { Value::Int(u as i64) } else { Value::Text(u.to_string()) }
            } else {
                n.as_f64().filter(|x| x.is_finite()).map_or(Value::Null, Value::Float)
            }
        }
        serde_json::Value::String(s) => Value::Text(s.clone()),
        // Arrays/objects that reach a cell become compact JSON text:
        // visible and lossless, never silently dropped.
        other => Value::Text(other.to_string()),
    }
}

/// Push a flattened cell without silent loss: `{"a":{"b":1},
/// "a.b":2}` flattens both to `a.b`, and first-match row building
/// dropped the second value. Collisions are renamed `key#2`, …
/// and warned about.
fn push_unique(
    out: &mut Vec<(String, Value)>,
    key: String,
    value: Value,
    warnings: &mut Vec<String>,
) {
    if out.iter().any(|(k, _)| *k == key) {
        let mut n = 2;
        let renamed = loop {
            let cand = format!("{key}#{n}");
            if !out.iter().any(|(k, _)| *k == cand) {
                break cand;
            }
            n += 1;
        };
        warnings.push(format!(
            "flattened key '{key}' collided; later value kept as '{renamed}'"
        ));
        out.push((renamed, value));
    } else {
        out.push((key, value));
    }
}

/// Flatten a JSON object into dotted-key cells (`address.city`).
fn flatten_json(
    prefix: &str,
    v: &serde_json::Value,
    out: &mut Vec<(String, Value)>,
    warnings: &mut Vec<String>,
) {
    match v {
        serde_json::Value::Object(map) if !map.is_empty() => {
            for (k, val) in map {
                let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                flatten_json(&key, val, out, warnings);
            }
        }
        _ => push_unique(out, prefix.to_string(), json_scalar(v), warnings),
    }
}

fn table_from_objects(
    name: String,
    objects: &[serde_json::Value],
) -> (Table, Vec<String>) {
    let mut columns: Vec<String> = Vec::new();
    let mut flat_rows: Vec<Vec<(String, Value)>> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for obj in objects {
        let mut flat = Vec::new();
        if obj.is_object() {
            flatten_json("", obj, &mut flat, &mut warnings);
        } else {
            flat.push(("value".to_string(), json_scalar(obj)));
        }
        for (k, _) in &flat {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
        flat_rows.push(flat);
    }
    if columns.is_empty() {
        columns.push("value".to_string());
    }
    let rows = flat_rows
        .iter()
        .map(|flat| {
            columns
                .iter()
                .map(|c| {
                    flat.iter()
                        .find(|(k, _)| k == c)
                        .map_or(Value::Null, |(_, v)| v.clone())
                })
                .collect()
        })
        .collect();
    let (table, mut w) = Table::new(name, columns, rows);
    warnings.append(&mut w);
    (table, warnings)
}

pub fn extract_json(source_name: &str, input: &str, limits: &Limits) -> DataResult<Extracted> {
    check_limits(input, limits)?;
    let trimmed = input.trim_start_matches('\u{feff}').trim();
    let parsed: Result<serde_json::Value, _> = serde_json::from_str(trimmed);
    let mut warnings = Vec::new();
    let mut tables: Vec<Table> = Vec::new();
    match parsed {
        Ok(serde_json::Value::Array(items)) => {
            if items.iter().all(|i| i.is_array()) && !items.is_empty() {
                // Array of arrays: first row is the header when all text.
                let first: Vec<String> = items[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| json_scalar(v).display())
                    .collect();
                let header_is_text =
                    items[0].as_array().unwrap().iter().all(|v| v.is_string());
                let (cols, start) = if header_is_text {
                    (first, 1)
                } else {
                    let w = items.iter().filter_map(|i| i.as_array()).map(|a| a.len()).max().unwrap_or(0);
                    ((1..=w).map(|i| format!("col{i}")).collect(), 0)
                };
                let rows = items[start..]
                    .iter()
                    .map(|r| r.as_array().unwrap().iter().map(json_scalar).collect())
                    .collect();
                let (t, mut w) = Table::new(base_name(source_name), cols, rows);
                warnings.append(&mut w);
                tables.push(t);
            } else {
                let (t, mut w) = table_from_objects(base_name(source_name), &items);
                warnings.append(&mut w);
                tables.push(t);
            }
        }
        Ok(serde_json::Value::Object(map)) => {
            // Object holding record arrays -> one table per array
            // (Docling/Unstructured "partition into elements" pattern);
            // scalar fields, if any, become a one-row root table.
            let mut scalars = serde_json::Map::new();
            for (k, v) in &map {
                match v {
                    serde_json::Value::Array(items)
                        if !items.is_empty() && items.iter().any(|i| i.is_object()) =>
                    {
                        let (t, mut w) = table_from_objects(k.clone(), items);
                        warnings.append(&mut w);
                        tables.push(t);
                    }
                    _ => {
                        scalars.insert(k.clone(), v.clone());
                    }
                }
            }
            if tables.is_empty() || !scalars.is_empty() {
                let (t, mut w) = table_from_objects(
                    base_name(source_name),
                    &[serde_json::Value::Object(scalars)],
                );
                warnings.append(&mut w);
                tables.insert(0, t);
            }
        }
        Ok(other) => {
            let (t, mut w) = table_from_objects(base_name(source_name), &[other]);
            warnings.append(&mut w);
            tables.push(t);
        }
        Err(_) => {
            // NDJSON / JSONL: one JSON value per non-blank line.
            let mut items = Vec::new();
            for (n, line) in trimmed.lines().enumerate() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(line) {
                    Ok(v) => items.push(v),
                    Err(e) => {
                        return Err(DataError::Parse {
                            format: "json",
                            message: format!("line {}: {e}", n + 1),
                        })
                    }
                }
            }
            if items.is_empty() {
                return Err(DataError::NoTableFound { format: "json" });
            }
            warnings.push("parsed as NDJSON (one JSON value per line)".to_string());
            let (t, mut w) = table_from_objects(base_name(source_name), &items);
            warnings.append(&mut w);
            tables.push(t);
        }
    }
    finish(source_name, SourceFormat::Json, tables, warnings, limits)
}

// ---------------------------------------------------------------- XML

#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
    text: String,
}

pub fn decode_entities(s: &str) -> String {
    decode_entities_inner(s, false)
}

/// HTML text additionally knows the common named entities
/// (`&copy;`, `&eacute;`, …); XML must not invent them, since only
/// the five predefined names are valid there.
fn decode_html_entities(s: &str) -> String {
    decode_entities_inner(s, true)
}

fn decode_entities_inner(s: &str, html: bool) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        // Long zero-padded refs (&#00000000068;) are legal; the old
        // 12-char cap left them literal.
        let Some(end) = tail.find(';').filter(|e| *e <= 32) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let ent = &tail[1..end];
        let decoded = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if html => html_named_entity(ent),
            _ => ent
                .strip_prefix("#x")
                .or_else(|| ent.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse::<u32>().ok()))
                .and_then(|n| {
                    // &#0; / &#xFFFE; are forbidden in XML (and
                    // replaced in HTML): never emit a raw NUL or
                    // noncharacter into a cell.
                    let valid = matches!(n, 0x9 | 0xA | 0xD)
                        || (0x20..=0xD7FF).contains(&n)
                        || (0xE000..=0xFFFD).contains(&n)
                        || (0x10000..=0x10FFFF).contains(&n);
                    if valid {
                        char::from_u32(n)
                    } else {
                        Some('\u{fffd}')
                    }
                }),
        };
        match decoded {
            Some(c) => out.push(c),
            // Unknown entity: keep it verbatim, never guess/expand.
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn html_named_entity(ent: &str) -> Option<char> {
    Some(match ent {
        "copy" => '\u{a9}', "reg" => '\u{ae}', "trade" => '\u{2122}',
        "hellip" => '\u{2026}', "mdash" => '\u{2014}', "ndash" => '\u{2013}',
        "lsquo" => '\u{2018}', "rsquo" => '\u{2019}', "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}', "laquo" => '\u{ab}', "raquo" => '\u{bb}',
        "deg" => '\u{b0}', "plusmn" => '\u{b1}', "times" => '\u{d7}',
        "divide" => '\u{f7}', "frac12" => '\u{bd}', "micro" => '\u{b5}',
        "para" => '\u{b6}', "middot" => '\u{b7}', "bull" => '\u{2022}',
        "dagger" => '\u{2020}', "permil" => '\u{2030}', "euro" => '\u{20ac}',
        "pound" => '\u{a3}', "yen" => '\u{a5}', "cent" => '\u{a2}',
        "sect" => '\u{a7}', "uml" => '\u{a8}', "ordf" => '\u{aa}',
        "ordm" => '\u{ba}', "iexcl" => '\u{a1}', "iquest" => '\u{bf}',
        "szlig" => '\u{df}', "agrave" => '\u{e0}', "aacute" => '\u{e1}',
        "acirc" => '\u{e2}', "atilde" => '\u{e3}', "auml" => '\u{e4}',
        "aring" => '\u{e5}', "aelig" => '\u{e6}', "ccedil" => '\u{e7}',
        "egrave" => '\u{e8}', "eacute" => '\u{e9}', "ecirc" => '\u{ea}',
        "euml" => '\u{eb}', "igrave" => '\u{ec}', "iacute" => '\u{ed}',
        "icirc" => '\u{ee}', "iuml" => '\u{ef}', "ntilde" => '\u{f1}',
        "ograve" => '\u{f2}', "oacute" => '\u{f3}', "ocirc" => '\u{f4}',
        "otilde" => '\u{f5}', "ouml" => '\u{f6}', "oslash" => '\u{f8}',
        "ugrave" => '\u{f9}', "uacute" => '\u{fa}', "ucirc" => '\u{fb}',
        "uuml" => '\u{fc}', "yacute" => '\u{fd}', "yuml" => '\u{ff}',
        "Agrave" => '\u{c0}', "Aacute" => '\u{c1}', "Acirc" => '\u{c2}',
        "Atilde" => '\u{c3}', "Auml" => '\u{c4}', "Aring" => '\u{c5}',
        "AElig" => '\u{c6}', "Ccedil" => '\u{c7}', "Egrave" => '\u{c8}',
        "Eacute" => '\u{c9}', "Ecirc" => '\u{ca}', "Euml" => '\u{cb}',
        "Igrave" => '\u{cc}', "Iacute" => '\u{cd}', "Icirc" => '\u{ce}',
        "Iuml" => '\u{cf}', "Ntilde" => '\u{d1}', "Ograve" => '\u{d2}',
        "Oacute" => '\u{d3}', "Ocirc" => '\u{d4}', "Otilde" => '\u{d5}',
        "Ouml" => '\u{d6}', "Oslash" => '\u{d8}', "Ugrave" => '\u{d9}',
        "Uacute" => '\u{da}', "Ucirc" => '\u{db}', "Uuml" => '\u{dc}',
        "Yacute" => '\u{dd}',
        _ => return None,
    })
}

fn parse_xml(input: &str) -> DataResult<XmlNode> {
    let s = input.trim_start_matches('\u{feff}');
    let mut stack: Vec<XmlNode> = vec![XmlNode { name: "#root".into(), ..Default::default() }];
    let mut rest = s;
    let parse_err = |m: &str| DataError::Parse { format: "xml", message: m.to_string() };
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after.find("-->").ok_or_else(|| parse_err("unterminated comment"))?;
            rest = &after[end + 3..];
        } else if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>").ok_or_else(|| parse_err("unterminated CDATA"))?;
            stack.last_mut().unwrap().text.push_str(&after[..end]);
            rest = &after[end + 3..];
        } else if rest.starts_with("<!") {
            // DOCTYPE and friends. Entity declarations are refused:
            // expanding them is the XXE / billion-laughs surface.
            let end = rest.find('>').ok_or_else(|| parse_err("unterminated declaration"))?;
            let decl = &rest[..end];
            if decl.to_ascii_uppercase().contains("ENTITY") || decl.contains('[') {
                return Err(DataError::ForbiddenEntity);
            }
            rest = &rest[end + 1..];
        } else if let Some(after) = rest.strip_prefix("<?") {
            let end = after.find("?>").ok_or_else(|| parse_err("unterminated processing instruction"))?;
            rest = &after[end + 2..];
        } else if let Some(after) = rest.strip_prefix("</") {
            let end = after.find('>').ok_or_else(|| parse_err("unterminated closing tag"))?;
            let name = after[..end].trim().to_string();
            if stack.len() < 2 {
                return Err(parse_err(&format!("closing </{name}> with nothing open")));
            }
            let node = stack.pop().unwrap();
            if node.name != name {
                return Err(parse_err(&format!("mismatched </{name}> for <{}>", node.name)));
            }
            stack.last_mut().unwrap().children.push(node);
            rest = &after[end + 1..];
        } else if let Some(after) = rest.strip_prefix('<') {
            let end = find_tag_end(after).ok_or_else(|| parse_err("unterminated tag"))?;
            let inner = &after[..end];
            let self_closing = inner.trim_end().ends_with('/');
            let inner = inner.trim_end().trim_end_matches('/');
            let (name, attrs) = parse_tag(inner);
            if name.is_empty() {
                return Err(parse_err("empty tag name"));
            }
            let node = XmlNode { name, attrs, ..Default::default() };
            if self_closing {
                stack.last_mut().unwrap().children.push(node);
            } else {
                if stack.len() > 256 {
                    return Err(parse_err("element nesting deeper than 256"));
                }
                stack.push(node);
            }
            rest = &after[end + 1..];
        } else {
            let end = rest.find('<').unwrap_or(rest.len());
            let text = decode_entities(&rest[..end]);
            stack.last_mut().unwrap().text.push_str(&text);
            rest = &rest[end..];
        }
    }
    if stack.len() != 1 {
        return Err(parse_err(&format!("unclosed <{}>", stack.last().unwrap().name)));
    }
    let mut root = stack.pop().unwrap();
    match root.children.len() {
        0 => Err(DataError::NoTableFound { format: "xml" }),
        1 => Ok(root.children.pop().unwrap()),
        _ => Ok(root),
    }
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(i),
            None => {}
        }
    }
    None
}

fn parse_tag(inner: &str) -> (String, Vec<(String, String)>) {
    let inner = inner.trim();
    let name_end = inner.find(char::is_whitespace).unwrap_or(inner.len());
    let name = inner[..name_end].to_string();
    let mut attrs = Vec::new();
    let mut rest = inner[name_end..].trim_start();
    while !rest.is_empty() {
        // Key runs to whitespace or '='; whitespace around '=' is
        // legal XML/HTML (`id = "7"`) and used to produce a bogus
        // empty-name attribute holding the value.
        let key_end = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        if key_end == 0 {
            break;
        }
        let key = rest[..key_end].to_string();
        rest = rest[key_end..].trim_start();
        if let Some(after_eq) = rest.strip_prefix('=') {
            let after = after_eq.trim_start();
            if let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') {
                match after[1..].find(q) {
                    Some(end) => {
                        attrs.push((key, decode_entities(&after[1..1 + end])));
                        rest = after[1 + end + 1..].trim_start();
                    }
                    None => break,
                }
            } else {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                attrs.push((key, decode_entities(&after[..end])));
                rest = after[end..].trim_start();
            }
        } else {
            attrs.push((key, String::new()));
        }
    }
    (name, attrs)
}

/// Flatten one XML record element into dotted-key cells.
fn flatten_xml(prefix: &str, node: &XmlNode, out: &mut Vec<(String, Value)>) {
    for (k, v) in &node.attrs {
        let key = if prefix.is_empty() { format!("@{k}") } else { format!("{prefix}.@{k}") };
        out.push((key, parse_scalar(v)));
    }
    if node.children.is_empty() {
        let key = if prefix.is_empty() { node.name.clone() } else { prefix.to_string() };
        out.push((key, parse_scalar(node.text.trim())));
        return;
    }
    // Group repeated children: joined with "; " so nothing is lost.
    let mut groups: BTreeMap<&str, Vec<&XmlNode>> = BTreeMap::new();
    let mut order: Vec<&str> = Vec::new();
    for child in &node.children {
        if !groups.contains_key(child.name.as_str()) {
            order.push(child.name.as_str());
        }
        groups.entry(child.name.as_str()).or_default().push(child);
    }
    for name in order {
        let group = &groups[name];
        let key = if prefix.is_empty() { name.to_string() } else { format!("{prefix}.{name}") };
        if group.len() == 1 {
            flatten_xml(&key, group[0], out);
        } else if group.iter().all(|g| g.children.is_empty() && g.attrs.is_empty()) {
            let joined = group.iter().map(|g| g.text.trim()).collect::<Vec<_>>().join("; ");
            out.push((key, Value::Text(joined)));
        } else {
            for (i, g) in group.iter().enumerate() {
                flatten_xml(&format!("{key}[{i}]"), g, out);
            }
        }
    }
    let own = node.text.trim();
    if !own.is_empty() && !prefix.is_empty() {
        out.push((format!("{prefix}.#text"), parse_scalar(own)));
    }
}

/// Best repeated-element group anywhere in the tree = the records.
fn best_record_group<'a>(node: &'a XmlNode, best: &mut Option<(usize, String, Vec<&'a XmlNode>)>) {
    let mut groups: BTreeMap<&str, Vec<&XmlNode>> = BTreeMap::new();
    for child in &node.children {
        groups.entry(child.name.as_str()).or_default().push(child);
    }
    for (name, group) in groups {
        if group.len() >= 2 {
            let score = group.len() * (1 + group.iter().map(|g| g.children.len() + g.attrs.len()).sum::<usize>());
            if best.as_ref().is_none_or(|(s, _, _)| score > *s) {
                *best = Some((score, name.to_string(), group));
            }
        }
    }
    for child in &node.children {
        best_record_group(child, best);
    }
}

pub fn extract_xml(source_name: &str, input: &str, limits: &Limits) -> DataResult<Extracted> {
    check_limits(input, limits)?;
    let root = parse_xml(input)?;
    let mut warnings = Vec::new();
    let mut best = None;
    best_record_group(&root, &mut best);
    let (name, records): (String, Vec<&XmlNode>) = match best {
        Some((_, name, group)) => (name, group),
        None => {
            warnings.push("no repeated record element; whole document flattened to one row".into());
            (base_name(source_name), vec![&root])
        }
    };
    let mut columns: Vec<String> = Vec::new();
    let mut flat_rows = Vec::new();
    for rec in &records {
        let mut flat = Vec::new();
        // Record's own attributes + children; a leaf record keeps its name.
        if rec.children.is_empty() && rec.attrs.is_empty() {
            flat.push((rec.name.clone(), parse_scalar(rec.text.trim())));
        } else {
            flatten_xml("", rec, &mut flat);
        }
        for (k, _) in &flat {
            if !columns.contains(k) {
                columns.push(k.clone());
            }
        }
        flat_rows.push(flat);
    }
    let rows = flat_rows
        .iter()
        .map(|flat| {
            columns
                .iter()
                .map(|c| flat.iter().find(|(k, _)| k == c).map_or(Value::Null, |(_, v)| v.clone()))
                .collect()
        })
        .collect();
    let (table, mut w) = Table::new(name, columns, rows);
    warnings.append(&mut w);
    finish(source_name, SourceFormat::Xml, vec![table], warnings, limits)
}

// --------------------------------------------------------------- HTML

fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    let lower = html.to_ascii_lowercase();
    let mut offset = 0usize;
    while offset < html.len() {
        let tail = &rest;
        let tail_lower = &lower[offset..];
        let script_like = ["<script", "<style"].iter().any(|open| {
            tail_lower.starts_with(open)
                && !tail_lower[open.len()..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
        });
        if script_like {
            let tag = if tail_lower.starts_with("<script") { "</script" } else { "</style" };
            match tail_lower.find(tag) {
                Some(end) => {
                    let skip = end + tag.len();
                    let gt = tail[skip..].find('>').map_or(tail.len() - skip, |g| g + 1);
                    offset += skip + gt;
                    rest = &html[offset..];
                    continue;
                }
                None => break,
            }
        }
        if let Some(after) = tail.strip_prefix("<!--") {
            match after.find("-->") {
                Some(end) => {
                    offset += 4 + end + 3;
                    rest = &html[offset..];
                    continue;
                }
                None => break,
            }
        }
        if tail.starts_with('<') {
            // Quote-aware: `title="2 > 1"` must not end the tag at
            // the '>' inside the attribute value.
            match find_tag_end(&tail[1..]) {
                Some(end) => {
                    out.push(' ');
                    offset += end + 2;
                    rest = &html[offset..];
                    continue;
                }
                None => break,
            }
        }
        let next = tail.find('<').unwrap_or(tail.len());
        out.push_str(&tail[..next]);
        offset += next;
        rest = &html[offset..];
    }
    let decoded = decode_html_entities(&out);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr_value(tag_inner: &str, attr: &str) -> Option<String> {
    let (_, attrs) = parse_tag(tag_inner);
    attrs.into_iter().find(|(k, _)| k.eq_ignore_ascii_case(attr)).map(|(_, v)| v)
}

/// Find a real `<name …>` / `</name>` tag in lowercased HTML: the
/// name must end at a tag boundary, so `<thead>` is not a `<th>`,
/// `<tablefoo>` is not a `<table>`, and `</trfoo>` closes nothing.
fn find_html_tag(lower: &str, name: &str, closing: bool, from: usize) -> Option<usize> {
    let needle = if closing { format!("</{name}") } else { format!("<{name}") };
    let mut pos = from;
    while let Some(rel) = lower[pos..].find(&needle) {
        let at = pos + rel;
        let after = lower.as_bytes().get(at + needle.len()).copied();
        if matches!(
            after,
            Some(b'>') | Some(b'/') | Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
                | Some(0x0c)
        ) {
            return Some(at);
        }
        pos = at + needle.len();
    }
    None
}

/// Index just past a tag's closing `>` (quote-aware, so an attribute
/// value containing `>` does not end the tag), or end of input.
fn html_tag_end(html: &str, tag_start: usize) -> usize {
    match find_tag_end(&html[tag_start + 1..]) {
        Some(end) => tag_start + 1 + end + 1,
        None => html.len(),
    }
}

/// Split `html` into `<table>…</table>` spans; nested tables are
/// also returned separately because scanning resumes inside each
/// span, so every opener gets its own span.
fn table_spans(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut spans = Vec::new();
    let mut search = 0;
    while let Some(start) = find_html_tag(&lower, "table", false, search) {
        let mut depth = 0usize;
        let mut pos = start;
        let mut end = html.len();
        while pos < html.len() {
            let open = find_html_tag(&lower, "table", false, pos);
            let close = find_html_tag(&lower, "table", true, pos);
            match (open, close) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    pos = html_tag_end(html, o);
                }
                (_, Some(c)) => {
                    depth = depth.saturating_sub(1);
                    pos = html_tag_end(html, c);
                    if depth == 0 {
                        end = pos;
                        break;
                    }
                }
                (Some(o), None) => {
                    depth += 1;
                    pos = html_tag_end(html, o);
                }
                (None, None) => break,
            }
        }
        spans.push(html[start..end].to_string());
        search = html_tag_end(html, start); // continue inside, so nested tables appear too
    }
    spans
}

/// Remove tables nested inside this span's table. A nested table is
/// extracted as its own table (see `table_spans`); leaving it in
/// made its rows duplicate into the outer table and its cell text
/// duplicate into the containing outer cell.
fn strip_nested_tables(span: &str) -> String {
    let lower = span.to_ascii_lowercase();
    let mut out = String::with_capacity(span.len());
    let mut pos = 0usize;
    let mut depth = 0usize;
    while pos < span.len() {
        let open = find_html_tag(&lower, "table", false, pos);
        let close = find_html_tag(&lower, "table", true, pos);
        let (at, is_open) = match (open, close) {
            (Some(o), Some(c)) => {
                if o < c {
                    (o, true)
                } else {
                    (c, false)
                }
            }
            (Some(o), None) => (o, true),
            (None, Some(c)) => (c, false),
            (None, None) => break,
        };
        if is_open {
            depth += 1;
            if depth == 1 {
                out.push_str(&span[pos..html_tag_end(span, at)]);
            } else if depth == 2 {
                // Keep outer content before the nested table, drop
                // the nested table itself.
                out.push_str(&span[pos..at]);
            }
        } else if depth <= 1 {
            out.push_str(&span[pos..html_tag_end(span, at)]);
            depth = 0;
        } else {
            depth -= 1;
        }
        pos = html_tag_end(span, at);
    }
    if depth <= 1 {
        out.push_str(&span[pos..]);
    }
    // depth >= 2: an unclosed nested table swallows the rest of the
    // span, matching how `table_spans` bounds such a span.
    out
}

fn parse_html_table(span: &str, fallback_name: String) -> Option<(Table, Vec<String>)> {
    // Nested tables are separate tables; never let their rows or
    // cell text leak into this one.
    let owned = strip_nested_tables(span);
    let span = owned.as_str();
    let lower = span.to_ascii_lowercase();
    let caption = (|| {
        let s = find_html_tag(&lower, "caption", false, 0)?;
        let gt = html_tag_end(span, s);
        let e = find_html_tag(&lower, "caption", true, gt)?;
        let text = strip_tags(&span[gt..e]);
        (!text.is_empty()).then_some(text)
    })();
    // Rows: <tr …> … </tr>, but HTML makes </tr> optional — the next
    // <tr> (or the span end) closes the row, exactly as a browser
    // implies it. Searching only for </tr> swallowed every following
    // row into the first unclosed one.
    let mut grid: Vec<Vec<Option<String>>> = Vec::new();
    let mut header_flags: Vec<bool> = Vec::new();
    // Logical row counter: a rowspan pre-creates future grid rows, so
    // `grid.len()` is NOT the next row index.
    let mut next_row = 0usize;
    let mut pos = 0;
    while let Some(row_start) = find_html_tag(&lower, "tr", false, pos) {
        let content_start = html_tag_end(span, row_start);
        let close = find_html_tag(&lower, "tr", true, content_start);
        let next = find_html_tag(&lower, "tr", false, content_start);
        let (row_end, next_pos) = match (close, next) {
            (Some(c), Some(n)) if n < c => (n, n),
            (Some(c), _) => (c, html_tag_end(span, c)),
            (None, Some(n)) => (n, n),
            (None, None) => (span.len(), span.len()),
        };
        let row_html = &span[content_start..row_end];
        let row_lower = row_html.to_ascii_lowercase();
        // Cells in order, with colspan/rowspan expansion into the grid.
        let r = next_row;
        next_row += 1;
        while grid.len() <= r {
            grid.push(Vec::new());
        }
        let mut is_header = false;
        let mut cpos = 0;
        let mut col = 0usize;
        while cpos < row_html.len() {
            let td = find_html_tag(&row_lower, "td", false, cpos);
            let th = find_html_tag(&row_lower, "th", false, cpos);
            let (cell_start, is_th) = match (td, th) {
                (Some(a), Some(b)) => if a < b { (a, false) } else { (b, true) },
                (Some(a), None) => (a, false),
                (None, Some(b)) => (b, true),
                (None, None) => break,
            };
            is_header = is_header || is_th;
            let tag_end = html_tag_end(row_html, cell_start);
            let inner_end =
                if row_html[..tag_end].ends_with('>') { tag_end - 1 } else { tag_end };
            let tag_inner = &row_html[cell_start + 1..inner_end];
            // </td>/</th> are optional in HTML too: the next cell
            // (or the row end) closes this cell. Searching only for
            // the close tag swallowed the following cell's text
            // into this one and skipped that cell entirely.
            let close_cell = [
                find_html_tag(&row_lower, "td", true, tag_end),
                find_html_tag(&row_lower, "th", true, tag_end),
            ]
            .into_iter()
            .flatten()
            .min();
            let next_cell = [
                find_html_tag(&row_lower, "td", false, tag_end),
                find_html_tag(&row_lower, "th", false, tag_end),
            ]
            .into_iter()
            .flatten()
            .min();
            let (cell_end, next_cpos) = match (close_cell, next_cell) {
                (Some(c), Some(n)) if n < c => (n, n),
                (Some(c), _) => (c, html_tag_end(row_html, c)),
                (None, Some(n)) => (n, n),
                (None, None) => (row_html.len(), row_html.len()),
            };
            let text = strip_tags(&row_html[tag_end..cell_end]);
            let colspan: usize =
                attr_value(tag_inner, "colspan").and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 64);
            let rowspan: usize =
                attr_value(tag_inner, "rowspan").and_then(|v| v.parse().ok()).unwrap_or(1).clamp(1, 1000);
            // Skip columns already occupied by an earlier rowspan —
            // the whole colspan x rowspan rectangle, not just its
            // first cell (a wide cell used to clobber a held cell).
            while (0..rowspan).any(|dr| {
                (0..colspan).any(|dc| {
                    grid.get(r + dr)
                        .and_then(|row| row.get(col + dc))
                        .is_some_and(|c| c.is_some())
                })
            }) {
                col += 1;
            }
            for dr in 0..rowspan {
                while grid.len() <= r + dr {
                    grid.push(Vec::new());
                    header_flags.push(false);
                }
                for dc in 0..colspan {
                    let cc = col + dc;
                    if grid[r + dr].len() <= cc {
                        grid[r + dr].resize(cc + 1, None);
                    }
                    grid[r + dr][cc] = Some(if dr == 0 && dc == 0 { text.clone() } else { text.clone() });
                }
            }
            col += colspan;
            cpos = next_cpos;
        }
        if header_flags.len() <= r {
            header_flags.resize(r + 1, false);
        }
        header_flags[r] = is_header;
        pos = next_pos;
    }
    // A rowspan past the last real <tr> is clamped by browsers;
    // the pre-created overshoot rows are not records.
    grid.truncate(next_row);
    // Drop entirely-empty rows.
    let mut kept: Vec<(Vec<Option<String>>, bool)> = grid
        .into_iter()
        .zip(header_flags.into_iter().chain(std::iter::repeat(false)))
        .filter(|(row, _)| row.iter().any(|c| c.as_deref().is_some_and(|t| !t.is_empty())))
        .collect();
    if kept.is_empty() {
        return None;
    }
    let width = kept.iter().map(|(r, _)| r.len()).max().unwrap_or(0);
    let has_header = kept[0].1;
    let (columns, data) = if has_header {
        let head = kept.remove(0).0;
        let cols = (0..width)
            .map(|i| head.get(i).cloned().flatten().unwrap_or_else(|| format!("col{}", i + 1)))
            .collect::<Vec<_>>();
        (cols, kept)
    } else {
        ((1..=width).map(|i| format!("col{i}")).collect(), kept)
    };
    let rows = data
        .iter()
        .map(|(r, _)| {
            (0..width)
                .map(|i| parse_scalar(r.get(i).cloned().flatten().as_deref().unwrap_or("")))
                .collect()
        })
        .collect();
    Some(Table::new(caption.unwrap_or(fallback_name), columns, rows))
}

/// Remove `<script>`/`<style>` blocks and HTML comments before
/// scanning, so a `<table>` string inside a script or comment is
/// never mistaken for a real table.
fn strip_script_style_comments(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut pos = 0;
    while pos < html.len() {
        let mut next: Option<(usize, &str)> = None;
        for (open, close) in [("<script", "</script"), ("<style", "</style"), ("<!--", "-->")] {
            if let Some(rel) = lower[pos..].find(open) {
                let at = pos + rel;
                if next.is_none_or(|(n, _)| at < n) {
                    next = Some((at, close));
                }
            }
        }
        match next {
            None => {
                out.push_str(&html[pos..]);
                break;
            }
            Some((at, close)) => {
                out.push_str(&html[pos..at]);
                match lower[at..].find(close) {
                    Some(rel) => {
                        let after_close = at + rel + close.len();
                        pos = if close == "-->" {
                            after_close // comment close already includes '>'
                        } else {
                            lower[after_close..]
                                .find('>')
                                .map_or(html.len(), |g| after_close + g + 1)
                        };
                    }
                    None => break, // unterminated block: drop the rest
                }
            }
        }
    }
    out
}

pub fn extract_html_tables(
    source_name: &str,
    input: &str,
    limits: &Limits,
) -> DataResult<Extracted> {
    check_limits(input, limits)?;
    let cleaned = strip_script_style_comments(input);
    let spans = table_spans(&cleaned);
    if spans.is_empty() {
        return Err(DataError::NoTableFound { format: "html" });
    }
    let mut tables = Vec::new();
    let mut warnings = Vec::new();
    for (i, span) in spans.iter().enumerate() {
        let fallback = if spans.len() == 1 {
            base_name(source_name)
        } else {
            format!("{}_table{}", base_name(source_name), i + 1)
        };
        match parse_html_table(span, fallback) {
            Some((t, mut w)) => {
                warnings.append(&mut w);
                tables.push(t);
            }
            None => warnings.push(format!("table {} had no non-empty rows, skipped", i + 1)),
        }
    }
    finish(source_name, SourceFormat::Html, tables, warnings, limits)
}

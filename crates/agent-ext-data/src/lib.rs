//! # agent-ext-data
//!
//! Clean-room, native-Rust document/data tools for agents (wave 21,
//! DATA-DOCS lane). Patterns were studied from Docling, MarkItDown,
//! Unstructured and DuckDB (all MIT / Apache-2.0 — see
//! `docs/research-wave21/data-tools.md`); **no upstream code, model or
//! text is copied**. Everything here is original, synchronous, offline
//! and dependency-light (`serde`/`serde_json` only, already in the
//! workspace): no Python, no network, no subprocess, no OCR/PDF engine.
//!
//! What an agent gets:
//! - [`extract_csv`], [`extract_json`], [`extract_xml`],
//!   [`extract_html_tables`], [`extract_auto`] — turn a document into
//!   typed [`Table`]s with provenance ([`Extracted`]) and warnings
//!   instead of silently mangling ragged/duplicate input.
//! - [`Table::schema`] — DuckDB-`DESCRIBE`/`SUMMARIZE`-style inference:
//!   type, nullability, distinct count, numeric range, examples.
//! - [`query`], [`aggregate`], [`join_inner`] — filter / select /
//!   sort / limit / distinct, group-by metrics, key join. This is a
//!   small typed query API, deliberately **not** a SQL parser: an agent
//!   builds a struct, so there is no query-string injection surface.
//! - [`markdown_report`], [`table_to_markdown`], [`table_to_csv`],
//!   [`table_to_json`] — MarkItDown-style Markdown for LLM context,
//!   with pipe/newline escaping and an explicit truncation note.
//!
//! Safety: input is untrusted. [`Limits`] caps bytes/rows/columns/cell
//! size and fails closed; XML `<!ENTITY …>` (XXE / entity-expansion)
//! is rejected outright; HTML `<script>`/`<style>` content never
//! reaches a cell. Nothing here fetches a URL or touches the disk —
//! the caller owns I/O and its privileges.

pub mod extract;
pub mod query;
pub mod report;

pub use extract::{
    detect_format, extract_auto, extract_csv, extract_html_tables, extract_json, extract_xml,
    CsvOptions, Extracted, SourceFormat,
};
pub use query::{aggregate, join_inner, query, AggFunc, Filter, Metric, Op, Query};
pub use report::{extracted_to_markdown, markdown_report, table_to_csv, table_to_json, table_to_markdown, ReportOptions};

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;

/// Hard caps for untrusted input. Exceeding one is an error, never a
/// silent truncation (an agent must not reason over half a table
/// believing it saw all of it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub max_input_bytes: usize,
    pub max_rows: usize,
    pub max_columns: usize,
    pub max_cell_chars: usize,
    pub max_tables: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 16 * 1024 * 1024,
            max_rows: 200_000,
            max_columns: 512,
            max_cell_chars: 100_000,
            max_tables: 128,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataError {
    EmptyInput,
    TooLarge { what: &'static str, limit: usize, got: usize },
    Parse { format: &'static str, message: String },
    NoTableFound { format: &'static str },
    UnknownColumn(String),
    InvalidQuery(String),
    /// XML entity declarations: refused, not expanded.
    ForbiddenEntity,
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => write!(f, "empty input"),
            Self::TooLarge { what, limit, got } => {
                write!(f, "{what} too large: {got} > limit {limit}")
            }
            Self::Parse { format, message } => write!(f, "{format} parse error: {message}"),
            Self::NoTableFound { format } => write!(f, "no table found in {format} input"),
            Self::UnknownColumn(c) => write!(f, "unknown column: {c}"),
            Self::InvalidQuery(m) => write!(f, "invalid query: {m}"),
            Self::ForbiddenEntity => {
                write!(f, "XML entity declarations are forbidden (XXE protection)")
            }
        }
    }
}
impl std::error::Error for DataError {}
pub type DataResult<T> = Result<T, DataError>;

/// One typed cell. Text formats (CSV/XML/HTML) are scalar-typed on the
/// way in via [`parse_scalar`]; JSON keeps its native types, so a JSON
/// string `"42"` stays text — inference must not invent numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(x) if x.is_finite() => Some(*x),
            _ => None,
        }
    }
    /// Stable display used in Markdown/CSV/group keys.
    pub fn display(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(x) => {
                if !x.is_finite() {
                    // NaN / inf / -inf: name them, never a blank or 0.
                    return x.to_string();
                }
                if *x == 0.0 {
                    return "0.0".to_string(); // also normalises -0.0
                }
                if x.fract() == 0.0 && x.abs() < 1e15 {
                    format!("{x:.1}")
                } else if x.abs() < 1e-4 || x.abs() >= 1e15 {
                    // Fixed-point here collapsed 1e-11 to "0" and
                    // printed 1e20 as a 21-digit string of noise.
                    format!("{x:e}")
                } else {
                    // Trim float noise without hiding precision that matters.
                    let s = format!("{x:.10}");
                    s.trim_end_matches('0').trim_end_matches('.').to_string()
                }
            }
            Value::Text(s) => s.clone(),
        }
    }
    fn rank(&self) -> u8 {
        match self {
            Value::Null => 0,
            Value::Bool(_) => 1,
            Value::Int(_) | Value::Float(_) => 2,
            Value::Text(_) => 3,
        }
    }
    /// Total order for sort/min/max: null < bool < number < text;
    /// ints and floats compare numerically across types.
    pub fn cmp_total(&self, other: &Value) -> Ordering {
        // Numbers compare mathematically, not through f64: an i64
        // above 2^53 must not compare equal to its rounded float.
        match (self, other) {
            (Value::Int(a), Value::Int(b)) => return a.cmp(b),
            (Value::Int(a), Value::Float(b)) => return cmp_int_float(*a, *b),
            (Value::Float(a), Value::Int(b)) => return cmp_int_float(*b, *a).reverse(),
            (Value::Float(a), Value::Float(b)) => {
                // Total order incl. non-finite: -inf < finite < inf < NaN.
                let key = |x: f64| if x.is_nan() { f64::INFINITY } else { x };
                return match (a.is_nan(), b.is_nan()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    _ => key(*a).partial_cmp(&key(*b)).unwrap_or(Ordering::Equal),
                };
            }
            _ => {}
        }
        match self.rank().cmp(&other.rank()) {
            Ordering::Equal => self.display().cmp(&other.display()),
            o => o,
        }
    }
    /// One identity for grouping/distinct/join/schema: Int(2) and
    /// Float(2.0) are the same number, but Bool(true) is not the
    /// text "true" and Int(2) is not the text "2" (display-string
    /// keys conflated those and split 2 from 2.0).
    pub(crate) fn canonical_key(&self) -> String {
        match self {
            Value::Null => "null".to_string(),
            Value::Bool(b) => format!("bool:{b}"),
            Value::Int(i) => format!("num:{i}"),
            Value::Float(x) if x.is_nan() => "num:nan".to_string(),
            Value::Float(x) if x.fract() == 0.0 && *x >= i64::MIN as f64 && *x < 9.223372036854776e18 => {
                format!("num:{}", *x as i64)
            }
            Value::Float(x) => format!("num:f{:016x}", (x + 0.0).to_bits()),
            Value::Text(t) => format!("text:{t}"),
        }
    }
}

fn cmp_int_float(i: i64, x: f64) -> Ordering {
    if x.is_nan() {
        return Ordering::Less; // NaN sorts after every number
    }
    if x >= 9.223372036854776e18 {
        return Ordering::Less; // x > i64::MAX >= i
    }
    if x < i64::MIN as f64 {
        return Ordering::Greater;
    }
    // x is in i64 range: compare against its truncation, then the
    // fractional part decides (exact for negative x too, since
    // truncation is toward zero and fract() keeps the sign).
    match i.cmp(&(x as i64)) {
        Ordering::Equal => {
            let f = x.fract();
            if f > 0.0 { Ordering::Less } else if f < 0.0 { Ordering::Greater } else { Ordering::Equal }
        }
        o => o,
    }
}

/// Type a raw text cell. Conservative on purpose: leading-zero digit
/// strings (`007`, phone/ID-like) and date-like strings stay text, so
/// identifiers are never silently renumbered.
pub fn parse_scalar(raw: &str) -> Value {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("null") {
        return Value::Null;
    }
    if s.eq_ignore_ascii_case("true") {
        return Value::Bool(true);
    }
    if s.eq_ignore_ascii_case("false") {
        return Value::Bool(false);
    }
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    let leading_zero_id =
        digits.len() > 1 && digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
    if !leading_zero_id {
        if let Ok(i) = s.parse::<i64>() {
            return Value::Int(i);
        }
        // Only float-shaped text (must contain '.' or exponent) so that
        // "NaN"/"inf"/"1_000" never become numbers.
        if (s.contains('.') || s.contains(['e', 'E']))
            && s.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))
        {
            if let Ok(x) = s.parse::<f64>() {
                if x.is_finite() {
                    return Value::Float(x);
                }
            }
        }
    }
    Value::Text(s.to_string())
}

pub(crate) fn is_date_like(s: &str) -> bool {
    let b = s.as_bytes();
    // YYYY-MM-DD optionally followed by [T ]HH:MM[:SS]
    // Byte-only checks: slicing `s` at fixed offsets panics when a
    // multibyte char straddles an offset (e.g. "2026-12-xا" from an
    // untrusted CSV cell), so never index the str itself here.
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let num = |r: std::ops::Range<usize>| b[r].iter().all(|c| c.is_ascii_digit());
    if !(num(0..4) && num(5..7) && num(8..10)) {
        return false;
    }
    let two = |i: usize| (b[i] - b'0') * 10 + (b[i + 1] - b'0');
    (1..=12).contains(&two(5)) && (1..=31).contains(&two(8))
        && (b.len() == 10 || matches!(b[10], b'T' | b' '))
}

/// A typed table: the single intermediate representation every
/// extractor produces and every query/report consumes (the Docling
/// "one unified document model" pattern, reduced to tables).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

impl Table {
    /// Normalises row width (pads with nulls, truncates overflow) and
    /// de-duplicates column names (`a`, `a_2`, …) so column lookup is
    /// never ambiguous. Returns the table plus human warnings.
    pub fn new(
        name: impl Into<String>,
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
    ) -> (Table, Vec<String>) {
        let mut warnings = Vec::new();
        let columns = dedupe_columns(columns, &mut warnings);
        let width = columns.len();
        let mut ragged = 0usize;
        let rows = rows
            .into_iter()
            .map(|mut r| {
                if r.len() != width {
                    ragged += 1;
                    r.resize(width, Value::Null);
                }
                r
            })
            .collect();
        if ragged > 0 {
            warnings.push(format!("{ragged} ragged row(s) padded/truncated to {width} columns"));
        }
        (Table { name: name.into(), columns, rows }, warnings)
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
    pub fn column_index(&self, name: &str) -> DataResult<usize> {
        if let Some(i) = self.columns.iter().position(|c| c == name) {
            return Ok(i);
        }
        // Case-insensitive fallback only when unambiguous.
        let hits: Vec<usize> = self
            .columns
            .iter()
            .enumerate()
            .filter(|(_, c)| c.eq_ignore_ascii_case(name))
            .map(|(i, _)| i)
            .collect();
        match hits.as_slice() {
            [i] => Ok(*i),
            _ => Err(DataError::UnknownColumn(name.to_string())),
        }
    }
    pub fn cell(&self, row: usize, column: &str) -> Option<&Value> {
        let i = self.column_index(column).ok()?;
        self.rows.get(row).and_then(|r| r.get(i))
    }
    /// Rows that are exact duplicates of an earlier row.
    pub fn duplicate_row_count(&self) -> usize {
        let mut seen = HashSet::new();
        let mut dup = 0;
        for r in &self.rows {
            let key: Vec<String> = r.iter().map(|v| v.canonical_key()).collect();
            if !seen.insert(key) {
                dup += 1;
            }
        }
        dup
    }
    pub fn schema(&self) -> Vec<ColumnSchema> {
        infer_schema(self)
    }
    pub fn profile(&self) -> TableProfile {
        TableProfile {
            name: self.name.clone(),
            rows: self.rows.len(),
            columns: self.columns.len(),
            duplicate_rows: self.duplicate_row_count(),
            null_cells: self.rows.iter().flatten().filter(|v| v.is_null()).count(),
            schema: self.schema(),
        }
    }
}

pub(crate) fn dedupe_columns(columns: Vec<String>, warnings: &mut Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    columns
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let base = {
                let t = c.trim();
                if t.is_empty() { format!("col{}", i + 1) } else { t.to_string() }
            };
            if seen.insert(base.clone()) {
                return base;
            }
            warnings.push(format!("duplicate column name '{base}' renamed"));
            let mut n = 2;
            loop {
                let cand = format!("{base}_{n}");
                if seen.insert(cand.clone()) {
                    return cand;
                }
                n += 1;
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnType {
    Null,
    Bool,
    Int,
    Float,
    Date,
    Text,
    Mixed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnSchema {
    pub name: String,
    pub inferred_type: ColumnType,
    pub nullable: bool,
    pub null_count: usize,
    /// Distinct non-null values, capped (see `distinct_capped`).
    pub distinct_count: usize,
    pub distinct_capped: bool,
    pub numeric_min: Option<f64>,
    pub numeric_max: Option<f64>,
    pub max_text_len: usize,
    /// Up to 3 example non-null values, display form.
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableProfile {
    pub name: String,
    pub rows: usize,
    pub columns: usize,
    pub duplicate_rows: usize,
    pub null_cells: usize,
    pub schema: Vec<ColumnSchema>,
}

const DISTINCT_CAP: usize = 10_000;

pub fn infer_schema(table: &Table) -> Vec<ColumnSchema> {
    table
        .columns
        .iter()
        .enumerate()
        .map(|(ci, name)| {
            let mut kinds: HashSet<&'static str> = HashSet::new();
            let mut null_count = 0;
            let mut distinct: HashSet<String> = HashSet::new();
            let mut distinct_capped = false;
            let (mut nmin, mut nmax) = (None::<f64>, None::<f64>);
            let mut max_text_len = 0;
            let mut examples: Vec<String> = Vec::new();
            for row in &table.rows {
                // Table's fields are pub, so a caller can build a
                // ragged table without Table::new's normalisation;
                // a missing cell is a null, never an index panic.
                let v = row.get(ci).unwrap_or(&Value::Null);
                match v {
                    Value::Null => null_count += 1,
                    Value::Bool(_) => {
                        kinds.insert("bool");
                    }
                    Value::Int(_) => {
                        kinds.insert("int");
                    }
                    Value::Float(_) => {
                        kinds.insert("float");
                    }
                    Value::Text(s) => {
                        kinds.insert(if is_date_like(s) { "date" } else { "text" });
                        max_text_len = max_text_len.max(s.chars().count());
                    }
                }
                if !v.is_null() {
                    let key = v.canonical_key();
                    if distinct.len() < DISTINCT_CAP || distinct.contains(&key) {
                        distinct.insert(key);
                    } else {
                        distinct_capped = true;
                    }
                    if examples.len() < 3 && !examples.contains(&v.display()) {
                        examples.push(v.display());
                    }
                }
                if let Some(x) = v.as_f64() {
                    nmin = Some(nmin.map_or(x, |m: f64| m.min(x)));
                    nmax = Some(nmax.map_or(x, |m: f64| m.max(x)));
                }
            }
            let inferred_type = match kinds.len() {
                0 => ColumnType::Null,
                1 => match *kinds.iter().next().unwrap() {
                    "bool" => ColumnType::Bool,
                    "int" => ColumnType::Int,
                    "float" => ColumnType::Float,
                    "date" => ColumnType::Date,
                    _ => ColumnType::Text,
                },
                // int+float widens to float (DuckDB-style), anything
                // else is honestly Mixed rather than a guessed type.
                _ if kinds.iter().all(|k| matches!(*k, "int" | "float")) => ColumnType::Float,
                _ => ColumnType::Mixed,
            };
            ColumnSchema {
                name: name.clone(),
                inferred_type,
                nullable: null_count > 0,
                null_count,
                distinct_count: distinct.len(),
                distinct_capped,
                numeric_min: nmin,
                numeric_max: nmax,
                max_text_len,
                examples,
            }
        })
        .collect()
}

pub(crate) fn check_limits(input: &str, limits: &Limits) -> DataResult<()> {
    if input.trim().is_empty() {
        return Err(DataError::EmptyInput);
    }
    if input.len() > limits.max_input_bytes {
        return Err(DataError::TooLarge {
            what: "input bytes",
            limit: limits.max_input_bytes,
            got: input.len(),
        });
    }
    Ok(())
}

pub(crate) fn check_table_limits(table: &Table, limits: &Limits) -> DataResult<()> {
    if table.rows.len() > limits.max_rows {
        return Err(DataError::TooLarge { what: "rows", limit: limits.max_rows, got: table.rows.len() });
    }
    if table.columns.len() > limits.max_columns {
        return Err(DataError::TooLarge {
            what: "columns",
            limit: limits.max_columns,
            got: table.columns.len(),
        });
    }
    for row in &table.rows {
        for v in row {
            if let Value::Text(s) = v {
                if s.chars().count() > limits.max_cell_chars {
                    return Err(DataError::TooLarge {
                        what: "cell chars",
                        limit: limits.max_cell_chars,
                        got: s.chars().count(),
                    });
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    use super::*;

    #[test]
    fn date_like_never_panics_on_multibyte_cells() {
        // Regression: fixed-offset str slicing panicked when a
        // multibyte char straddled byte 10 ("end byte index 10 is
        // not a char boundary"). Untrusted CSV/JSON cells reach here
        // through infer_schema.
        assert!(!is_date_like("2026-12-xا"));
        assert!(!is_date_like("2026-1ا-01"));
        assert!(!is_date_like("۲۰۲۶-12-01"));
        assert!(is_date_like("2026-12-01"));
        assert!(is_date_like("2026-12-01T10:30:00"));
        assert!(!is_date_like("2026-13-01"));
        assert!(!is_date_like("2026-12-32"));
        assert!(!is_date_like("2026-00-10"));
    }

    #[test]
    fn infer_schema_tolerates_ragged_pub_field_table() {
        // Regression: row[ci] panicked on a ragged table built via
        // the pub fields instead of Table::new.
        let table = Table {
            name: "t".into(),
            columns: vec!["a".into(), "b".into()],
            rows: vec![vec![Value::Text("2026-12-xا".into())]],
        };
        let schema = infer_schema(&table);
        assert_eq!(schema.len(), 2);
        assert_eq!(schema[0].inferred_type, ColumnType::Text);
        assert_eq!(schema[1].inferred_type, ColumnType::Null);
        assert!(schema[1].nullable);
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;
    #[test]
    fn float_display_never_collapses_to_zero_or_loses_magnitude() {
        assert_ne!(Value::Float(1e-11).display(), "0");
        assert!(Value::Float(1e-11).display().contains("e-11"), "{}", Value::Float(1e-11).display());
        assert_ne!(Value::Float(-1e-11).display(), "0");
        assert_eq!(Value::Float(2.0).display(), "2.0");
        assert_eq!(Value::Float(f64::NAN).display(), "NaN");
        // Exact int/float comparison beyond f64 integer precision.
        assert_eq!(Value::Int(9_007_199_254_740_993).cmp_total(&Value::Float(9_007_199_254_740_992.0)), Ordering::Greater);
        assert_eq!(Value::Int(-9_007_199_254_740_993).cmp_total(&Value::Float(-9_007_199_254_740_992.0)), Ordering::Less);
    }
}

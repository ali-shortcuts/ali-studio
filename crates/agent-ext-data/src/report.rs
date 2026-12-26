//! Markdown / CSV / JSON rendering — the MarkItDown pattern (clean
//! Markdown an LLM can read) with honest truncation notes.

use crate::extract::Extracted;
use crate::{ColumnType, Table, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportOptions {
    pub title: Option<String>,
    /// Preview rows in the report body (schema always covers all rows).
    pub preview_rows: usize,
    pub include_schema: bool,
}
impl Default for ReportOptions {
    fn default() -> Self {
        Self { title: None, preview_rows: 20, include_schema: true }
    }
}

fn escape_md(s: &str) -> String {
    // Cell/title text is data, not markup: escape HTML and Markdown
    // link syntax too, or `<img onerror>` / `[x](javascript:...)`
    // in a cell renders live in the report.
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('[', "\\[")
        .replace(']', "\\]")
        .replace(['\n', '\r'], "<br>")
}

/// Single-line escaped heading text (a raw newline in a title used
/// to break out of the H1 and inject report structure).
fn escape_title(s: &str) -> String {
    escape_md(s).replace("<br>", " ")
}

pub fn table_to_markdown(table: &Table, max_rows: Option<usize>) -> String {
    let mut out = String::new();
    if table.columns.is_empty() {
        return out;
    }
    out.push_str(&format!(
        "| {} |\n",
        table.columns.iter().map(|c| escape_md(c)).collect::<Vec<_>>().join(" | ")
    ));
    out.push_str(&format!("| {} |\n", vec!["---"; table.columns.len()].join(" | ")));
    let limit = max_rows.unwrap_or(usize::MAX);
    for row in table.rows.iter().take(limit) {
        out.push_str(&format!(
            "| {} |\n",
            (0..table.columns.len()).map(|i| escape_md(&row.get(i).map(|v| v.display()).unwrap_or_default())).collect::<Vec<_>>().join(" | ")
        ));
    }
    if table.rows.len() > limit {
        out.push_str(&format!(
            "\n_… {} more row(s) not shown ({} total)._\n",
            table.rows.len() - limit,
            table.rows.len()
        ));
    }
    out
}

fn type_name(t: ColumnType) -> &'static str {
    match t {
        ColumnType::Null => "null",
        ColumnType::Bool => "bool",
        ColumnType::Int => "int",
        ColumnType::Float => "float",
        ColumnType::Date => "date",
        ColumnType::Text => "text",
        ColumnType::Mixed => "mixed",
    }
}

/// Full agent-facing report: shape, profile, inferred schema, preview.
pub fn markdown_report(table: &Table, options: &ReportOptions) -> String {
    let profile = table.profile();
    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", escape_title(options.title.as_deref().unwrap_or(&table.name))));
    out.push_str(&format!(
        "- Rows: {}\n- Columns: {}\n- Duplicate rows: {}\n- Null cells: {}\n\n",
        profile.rows, profile.columns, profile.duplicate_rows, profile.null_cells
    ));
    if options.include_schema {
        out.push_str("## Schema (inferred)\n\n");
        out.push_str("| Column | Type | Nullable | Nulls | Distinct | Min | Max | Examples |\n");
        out.push_str("| --- | --- | --- | --- | --- | --- | --- | --- |\n");
        for col in &profile.schema {
            let fmt_num = |x: Option<f64>| x.map_or_else(|| "—".to_string(), |v| Value::Float(v).display());
            out.push_str(&format!(
                "| {} | {} | {} | {} | {}{} | {} | {} | {} |\n",
                escape_md(&col.name),
                type_name(col.inferred_type),
                if col.nullable { "yes" } else { "no" },
                col.null_count,
                col.distinct_count,
                if col.distinct_capped { "+" } else { "" },
                fmt_num(col.numeric_min),
                fmt_num(col.numeric_max),
                escape_md(&col.examples.join(", ")),
            ));
        }
        out.push('\n');
    }
    out.push_str("## Preview\n\n");
    out.push_str(&table_to_markdown(table, Some(options.preview_rows)));
    out
}

/// Report for a whole extraction, warnings first — an agent should
/// see what was repaired before it trusts the numbers.
pub fn extracted_to_markdown(extracted: &Extracted, options: &ReportOptions) -> String {
    let mut out = format!(
        "# {}\n\nSource format: `{}` · {} table(s)\n\n",
        escape_title(options.title.as_deref().unwrap_or(&extracted.source_name)),
        extracted.format.as_str(),
        extracted.tables.len()
    );
    if !extracted.warnings.is_empty() {
        out.push_str("## Warnings\n\n");
        for w in &extracted.warnings {
            out.push_str(&format!("- {}\n", escape_md(w)));
        }
        out.push('\n');
    }
    for table in &extracted.tables {
        let sub = ReportOptions { title: Some(table.name.clone()), ..options.clone() };
        // Demote the per-table H1 to H2 inside the combined report.
        out.push_str(&markdown_report(table, &sub).replacen("# ", "## ", 1));
        out.push('\n');
    }
    out
}

fn csv_escape(s: &str) -> String {
    // Formula injection: a cell starting with = + - @ (or tab/CR
    // before one) executes as a formula in Excel/Sheets. Neutralise
    // with a leading apostrophe, the standard spreadsheet guard.
    let trimmed = s.trim_start_matches(['\t', '\r', ' ']);
    let s_owned;
    // `=`/`@` always start a formula; `+`/`-` only when the rest is
    // not a plain number (so -5 stays a number, -2+3 does not).
    let plain_number = trimmed.len() > 1
        && trimmed[1..].chars().all(|c| c.is_ascii_digit() || c == '.');
    let s = if trimmed.len() > 1
        && (trimmed.starts_with(['=', '@'])
            || (trimmed.starts_with(['+', '-']) && !plain_number))
    {
        s_owned = format!("'{s}");
        &s_owned
    } else {
        s
    };
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn table_to_csv(table: &Table) -> String {
    let mut out = String::new();
    out.push_str(
        &table.columns.iter().map(|c| csv_escape(c)).collect::<Vec<_>>().join(","),
    );
    out.push('\n');
    for row in &table.rows {
        out.push_str(
            &(0..table.columns.len()).map(|i| csv_escape(&row.get(i).map(|v| v.display()).unwrap_or_default())).collect::<Vec<_>>().join(","),
        );
        out.push('\n');
    }
    out
}

/// Array-of-objects JSON, types and **column order** preserved.
/// Serialised manually because `serde_json::Map` without the
/// `preserve_order` feature sorts keys alphabetically, which would
/// silently reorder columns on a round-trip.
pub fn table_to_json(table: &Table) -> String {
    fn json_value(v: &Value) -> String {
        match v {
            Value::Null => "null".to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(x) if x.is_finite() => {
                serde_json::Number::from_f64(*x).map_or("null".into(), |n| n.to_string())
            }
            Value::Float(_) => "null".to_string(),
            Value::Text(s) => serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()),
        }
    }
    let mut out = String::from("[\n");
    for (ri, row) in table.rows.iter().enumerate() {
        out.push_str("  {");
        for (ci, col) in table.columns.iter().enumerate() {
            // Ragged rows (pub fields / deserialized JSON): a missing
            // cell is null, never a dropped key — Markdown/CSV
            // already pad this way.
            let v = row.get(ci).unwrap_or(&Value::Null);
            if ci > 0 {
                out.push_str(", ");
            }
            out.push_str(&serde_json::to_string(col).unwrap_or_else(|_| "\"\"".into()));
            out.push_str(": ");
            out.push_str(&json_value(v));
        }
        out.push('}');
        if ri + 1 < table.rows.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push(']');
    out
}


#[cfg(test)]
mod injection_tests {
    use super::*;
    fn table(cell: &str) -> Table {
        Table { name: "t".into(), columns: vec!["c".into()],
                rows: vec![vec![Value::Text(cell.into())]] }
    }
    #[test]
    fn markdown_cell_and_title_cannot_inject() {
        let md = table_to_markdown(&table("<img src=x onerror=alert(1)> [x](javascript:alert(1))"), None);
        assert!(!md.contains("<img"), "{md}");
        assert!(!md.contains("[x]("), "{md}");
        assert!(md.lines().nth(1).unwrap() == "| --- |", "{md}");
        let opts = ReportOptions { title: Some("Hi\n\n# INJECTED".into()), ..Default::default() };
        let rep = markdown_report(&table("v"), &opts);
        assert!(!rep.contains("\n# INJECTED"), "{rep}");
    }
    #[test]
    fn csv_formula_cells_neutralised_numbers_kept() {
        for f in ["=2+5+cmd|' /C calc'!A0", "@SUM(1+1)", "+2+3", "-2+3"] {
            let csv = table_to_csv(&table(f));
            assert!(csv.lines().nth(1).unwrap().starts_with('\''), "{f}: {csv}");
        }
        let csv = table_to_csv(&table("-5"));
        assert_eq!(csv.lines().nth(1).unwrap(), "-5");
    }
}

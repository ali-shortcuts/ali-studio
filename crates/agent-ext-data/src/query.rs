//! Typed query / aggregate / join — the DuckDB pattern (filter,
//! project, group-by, aggregate over a table) without a SQL string:
//! an agent fills structs, so there is nothing to inject into.

use crate::{DataError, DataResult, Limits, Table, Value};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
    Contains,
    StartsWith,
    IsNull,
    NotNull,
    In,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub column: String,
    pub op: Op,
    /// Compared value (`In`: use `values`). Ignored for IsNull/NotNull.
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub values: Vec<Value>,
}

impl Filter {
    pub fn new(column: impl Into<String>, op: Op, value: Value) -> Self {
        Self { column: column.into(), op, value: Some(value), values: Vec::new() }
    }
    pub fn is_null(column: impl Into<String>) -> Self {
        Self { column: column.into(), op: Op::IsNull, value: None, values: Vec::new() }
    }
    fn matches(&self, cell: &Value) -> bool {
        // SQL-like null semantics: comparisons against null are false,
        // only IsNull/NotNull (and Ne of a non-null) see nulls.
        match self.op {
            Op::IsNull => cell.is_null(),
            Op::NotNull => !cell.is_null(),
            Op::In => !cell.is_null() && self.values.iter().any(|v| values_equal(cell, v)),
            Op::Contains | Op::StartsWith => {
                // A missing needle is a malformed filter, not
                // "match everything" (empty needle matched all rows).
                let Some(needle) = self.value.as_ref().map(|v| v.display()) else {
                    return false;
                };
                if needle.is_empty() {
                    return false; // empty needle matched every row
                }
                let hay = cell.display().to_lowercase();
                let needle = needle.to_lowercase();
                !cell.is_null()
                    && match self.op {
                        Op::Contains => hay.contains(&needle),
                        _ => hay.starts_with(&needle),
                    }
            }
            _ => {
                let Some(v) = &self.value else { return false };
                if cell.is_null() || v.is_null() {
                    return self.op == Op::Ne && cell.is_null() != v.is_null();
                }
                if self.op == Op::Eq {
                    return values_equal(cell, v);
                }
                if self.op == Op::Ne {
                    return !values_equal(cell, v);
                }
                match cmp_filter(cell, v) {
                    Ordering::Greater => matches!(self.op, Op::Gt | Op::Ge),
                    Ordering::Less => matches!(self.op, Op::Lt | Op::Le),
                    Ordering::Equal => matches!(self.op, Op::Ge | Op::Le),
                }
            }
        }
    }
}

/// Numeric-aware equality: Int(2) == Float(2.0); text compares exact,
/// but a text cell equals a numeric filter only via its parsed form
/// when the text is itself numeric-shaped (agent convenience).
fn values_equal(a: &Value, b: &Value) -> bool {
    // Typed equality (Bool(true) != Text("true")), with one agent
    // convenience: numeric-shaped text equals the number it denotes.
    // Numeric comparison is exact (cmp_total), not via f64.
    let numeric = |v: &Value| matches!(v, Value::Int(_) | Value::Float(_));
    if numeric(a) && numeric(b) {
        return a.cmp_total(b) == Ordering::Equal;
    }
    for (text, other) in [(a, b), (b, a)] {
        if let Value::Text(t) = text {
            if numeric(other) {
                let parsed = crate::parse_scalar(t);
                return matches!(parsed, Value::Int(_) | Value::Float(_))
                    && parsed.cmp_total(other) == Ordering::Equal;
            }
        }
    }
    a.canonical_key() == b.canonical_key()
}

/// Ordering counterpart of `values_equal`: numeric-shaped text
/// compares as the number it denotes against a numeric filter, so
/// Eq and Gt cannot disagree about the same cell ("1" was not
/// equal to 2 yet sorted above it by type rank).
fn cmp_filter(a: &Value, b: &Value) -> Ordering {
    let numeric = |v: &Value| matches!(v, Value::Int(_) | Value::Float(_));
    for (text, other, flip) in [(a, b, false), (b, a, true)] {
        if let Value::Text(t) = text {
            if numeric(other) {
                let parsed = crate::parse_scalar(t);
                if numeric(&parsed) {
                    let ord = parsed.cmp_total(other);
                    return if flip { ord.reverse() } else { ord };
                }
            }
        }
    }
    a.cmp_total(b)
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Query {
    /// Columns to keep, in order. Empty = all.
    #[serde(default)]
    pub select: Vec<String>,
    /// ANDed filters.
    #[serde(default)]
    pub filters: Vec<Filter>,
    /// `(column, ascending)` keys, applied in order. Nulls sort first
    /// ascending (and therefore last descending).
    #[serde(default)]
    pub sort: Vec<(String, bool)>,
    #[serde(default)]
    pub distinct: bool,
    #[serde(default)]
    pub offset: usize,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Ragged rows (shorter than `columns`; possible via the pub fields
/// or deserialized JSON) read missing cells as Null — the same
/// semantics `infer_schema` already uses — instead of panicking.
fn cell(row: &[Value], i: usize) -> &Value {
    static NULL: Value = Value::Null;
    row.get(i).unwrap_or(&NULL)
}

pub fn query(table: &Table, q: &Query) -> DataResult<Table> {
    let filter_idx: Vec<(usize, &Filter)> = q
        .filters
        .iter()
        .map(|f| Ok((table.column_index(&f.column)?, f)))
        .collect::<DataResult<_>>()?;
    let sort_idx: Vec<(usize, bool)> = q
        .sort
        .iter()
        .map(|(c, asc)| Ok((table.column_index(c)?, *asc)))
        .collect::<DataResult<_>>()?;
    let select_idx: Vec<usize> = if q.select.is_empty() {
        (0..table.columns.len()).collect()
    } else {
        q.select.iter().map(|c| table.column_index(c)).collect::<DataResult<_>>()?
    };

    let mut rows: Vec<Vec<Value>> = table
        .rows
        .iter()
        .filter(|r| filter_idx.iter().all(|(i, f)| f.matches(cell(r, *i))))
        .cloned()
        .collect();

    if !sort_idx.is_empty() {
        rows.sort_by(|a, b| {
            for (i, asc) in &sort_idx {
                let ord = cell(a, *i).cmp_total(cell(b, *i));
                if ord != Ordering::Equal {
                    return if *asc { ord } else { ord.reverse() };
                }
            }
            Ordering::Equal
        });
    }

    let mut rows: Vec<Vec<Value>> =
        rows.into_iter().map(|r| select_idx.iter().map(|i| cell(&r, *i).clone()).collect()).collect();

    if q.distinct {
        let mut seen = std::collections::HashSet::new();
        rows.retain(|r| seen.insert(r.iter().map(|v| v.canonical_key()).collect::<Vec<_>>()));
    }
    let rows: Vec<Vec<Value>> = rows
        .into_iter()
        .skip(q.offset)
        .take(q.limit.unwrap_or(usize::MAX))
        .collect();
    let columns = select_idx.iter().map(|i| table.columns[*i].clone()).collect();
    Ok(Table::new(table.name.clone(), columns, rows).0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggFunc {
    Count,
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metric {
    pub func: AggFunc,
    /// `None` only for `Count` (count rows).
    pub column: Option<String>,
    pub alias: String,
}

impl Metric {
    pub fn count(alias: impl Into<String>) -> Self {
        Self { func: AggFunc::Count, column: None, alias: alias.into() }
    }
    pub fn of(func: AggFunc, column: impl Into<String>, alias: impl Into<String>) -> Self {
        Self { func, column: Some(column.into()), alias: alias.into() }
    }
}

/// Group-by aggregation. Output rows are sorted by group key so
/// reports are deterministic. Sum/Avg/Min/Max ignore nulls,
/// non-numerics and non-finite floats; a group with no usable input
/// yields Null (not a fake 0), except Count which counts rows /
/// non-null values. Output is capped at the same row limit
/// extraction enforces (`Limits::default().max_rows`): exceeding it
/// is an explicit `TooLarge` error, never a silent truncation.
pub fn aggregate(table: &Table, group_by: &[String], metrics: &[Metric]) -> DataResult<Table> {
    if metrics.is_empty() {
        return Err(DataError::InvalidQuery("aggregate needs at least one metric".into()));
    }
    let group_idx: Vec<usize> =
        group_by.iter().map(|c| table.column_index(c)).collect::<DataResult<_>>()?;
    let metric_idx: Vec<Option<usize>> = metrics
        .iter()
        .map(|m| match (&m.column, m.func) {
            (Some(c), _) => table.column_index(c).map(Some),
            (None, AggFunc::Count) => Ok(None),
            (None, f) => Err(DataError::InvalidQuery(format!("{f:?} needs a column"))),
        })
        .collect::<DataResult<_>>()?;

    // Preserve first-seen group order, then sort for determinism.
    // Fail closed as soon as the group count passes the output row
    // cap, instead of materialising an unbounded output table from
    // a caller-built input that never went through extraction limits.
    let max_output_rows = Limits::default().max_rows;
    let mut order: Vec<Vec<Value>> = Vec::new();
    let mut groups: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
    for (ri, row) in table.rows.iter().enumerate() {
        let key: Vec<Value> = group_idx.iter().map(|i| cell(row, *i).clone()).collect();
        let map_key: Vec<String> = key.iter().map(|v| v.canonical_key()).collect();
        if !groups.contains_key(&map_key) {
            if groups.len() >= max_output_rows {
                return Err(DataError::TooLarge {
                    what: "aggregate output rows",
                    limit: max_output_rows,
                    got: groups.len() + 1,
                });
            }
            order.push(key);
        }
        groups.entry(map_key).or_default().push(ri);
    }
    if group_by.is_empty() && order.is_empty() {
        order.push(Vec::new());
        groups.insert(Vec::new(), Vec::new());
    }
    order.sort_by(|a, b| {
        for (x, y) in a.iter().zip(b.iter()) {
            match x.cmp_total(y) {
                Ordering::Equal => continue,
                o => return o,
            }
        }
        Ordering::Equal
    });

    let mut out_rows = Vec::new();
    for key in &order {
        let map_key: Vec<String> = key.iter().map(|v| v.canonical_key()).collect();
        let member_rows = &groups[&map_key];
        let mut out = key.clone();
        for (m, idx) in metrics.iter().zip(metric_idx.iter()) {
            let value = compute_metric(table, member_rows, m, *idx);
            out.push(value);
        }
        out_rows.push(out);
    }
    let mut columns: Vec<String> = group_by.to_vec();
    columns.extend(metrics.iter().map(|m| m.alias.clone()));
    Ok(Table::new(format!("{}_agg", table.name), columns, out_rows).0)
}

fn compute_metric(table: &Table, rows: &[usize], m: &Metric, idx: Option<usize>) -> Value {
    let cells: Vec<&Value> = match idx {
        Some(i) => rows.iter().map(|r| cell(&table.rows[*r], i)).collect(),
        None => Vec::new(),
    };
    let non_null: Vec<&Value> = cells.iter().copied().filter(|v| !v.is_null()).collect();
    match m.func {
        AggFunc::Count => {
            Value::Int(if idx.is_none() { rows.len() } else { non_null.len() } as i64)
        }
        AggFunc::CountDistinct => {
            let set: std::collections::HashSet<String> =
                non_null.iter().map(|v| v.canonical_key()).collect();
            Value::Int(set.len() as i64)
        }
        AggFunc::Sum => {
            // Exact integer accumulation even when floats are mixed
            // in: routing Int cells through f64 rounded values above
            // 2^53 before the float part was added (9007199254740993
            // + 1 + 0.0 came back as ...992.0, and a cancelling pair
            // lost its residual 1). i128 cannot overflow for any row
            // count a table can hold. Non-finite floats are excluded,
            // as `as_f64` already did.
            let mut int_sum: i128 = 0;
            let mut has_int = false;
            // Neumaier-compensated float part, so 1e16 + 1 - 1e16
            // keeps the 1 instead of rounding it away.
            let (mut float_sum, mut compensation) = (0.0f64, 0.0f64);
            let mut has_float = false;
            for v in &non_null {
                match v {
                    Value::Int(i) => {
                        int_sum += *i as i128;
                        has_int = true;
                    }
                    Value::Float(x) if x.is_finite() => {
                        has_float = true;
                        let t = float_sum + x;
                        if t.is_finite() {
                            compensation += if float_sum.abs() >= x.abs() {
                                (float_sum - t) + x
                            } else {
                                (x - t) + float_sum
                            };
                        }
                        float_sum = t;
                    }
                    _ => {}
                }
            }
            if !has_int && !has_float {
                Value::Null
            } else if !has_float {
                // Pure-integer sum stays an exact Int when it fits;
                // Float only when the true sum leaves i64 range.
                i64::try_from(int_sum)
                    .map_or_else(|_| Value::Float(int_sum as f64), Value::Int)
            } else {
                let float_part = float_sum + compensation;
                // Fold the float part's integral component into the
                // exact i128 sum before the single final rounding to
                // f64, so Int(2^53 + 1) + Float(1.0) is exact too.
                // A float part beyond i128 range dwarfs any integer
                // part, so plain f64 addition loses nothing there.
                let split = float_part.is_finite()
                    && float_part.abs() < 1.7e38
                    && int_sum.checked_add(float_part.trunc() as i128).is_some();
                if split {
                    let total_int = int_sum + float_part.trunc() as i128;
                    Value::Float(total_int as f64 + (float_part - float_part.trunc()))
                } else {
                    Value::Float(int_sum as f64 + float_part)
                }
            }
        }
        AggFunc::Avg => {
            let nums: Vec<f64> = non_null.iter().filter_map(|v| v.as_f64()).collect();
            if nums.is_empty() {
                Value::Null
            } else {
                // Incremental mean: sum-then-divide overflowed to
                // inf for two 1e308 values whose mean is 1e308.
                let mut mean = 0.0f64;
                for (i, x) in nums.iter().enumerate() {
                    mean = mean * (i as f64 / (i + 1) as f64) + x / (i + 1) as f64;
                }
                Value::Float(mean)
            }
        }
        AggFunc::Min | AggFunc::Max => {
            // Exclude non-finite floats, exactly as Sum/Avg do via
            // `as_f64`: NaN used to win Max and -inf Min, so the
            // same column reported a finite sum but an infinite
            // extreme. Text/bool ordering is unchanged.
            let best = non_null
                .iter()
                .copied()
                .filter(|v| !matches!(v, Value::Float(x) if !x.is_finite()))
                .reduce(|a, b| {
                    let ord = a.cmp_total(b);
                    if (m.func == AggFunc::Min && ord == Ordering::Less)
                        || (m.func == AggFunc::Max && ord == Ordering::Greater)
                    {
                        a
                    } else {
                        b
                    }
                });
            best.cloned().unwrap_or(Value::Null)
        }
    }
}

/// Inner join on one key column per side. Null keys never match
/// (SQL semantics). Right-side columns that collide with left names
/// are suffixed `_r`; the right key column is dropped when it has the
/// same name as the left key. Duplicate keys multiply rows, so the
/// output is capped at the same row limit extraction enforces
/// (`Limits::default().max_rows`): the match count is checked
/// before any output row is built, and exceeding it is an explicit
/// `TooLarge` error, never a silent truncation or a cartesian
/// blowup materialised in memory.
pub fn join_inner(
    left: &Table,
    right: &Table,
    left_key: &str,
    right_key: &str,
) -> DataResult<Table> {
    let li = left.column_index(left_key)?;
    let ri = right.column_index(right_key)?;
    let mut index: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, row) in right.rows.iter().enumerate() {
        if !cell(row, ri).is_null() {
            index.entry(cell(row, ri).canonical_key()).or_default().push(i);
        }
    }
    let right_cols: Vec<usize> = (0..right.columns.len())
        .filter(|i| !(*i == ri && right.columns[*i] == left.columns[li]))
        .collect();
    let mut columns = left.columns.clone();
    for i in &right_cols {
        let mut name = right.columns[*i].clone();
        while columns.contains(&name) {
            name = format!("{name}_r");
        }
        columns.push(name);
    }
    // Count matches first (u128 so the product of two duplicate-key
    // counts cannot overflow): a 500x500 duplicate-key join must
    // error here, not after allocating 250,000 rows.
    let max_output_rows = Limits::default().max_rows;
    let mut total_matches: u128 = 0;
    for lrow in &left.rows {
        if cell(lrow, li).is_null() {
            continue;
        }
        if let Some(matches) = index.get(&cell(lrow, li).canonical_key()) {
            total_matches += matches.len() as u128;
        }
    }
    if total_matches > max_output_rows as u128 {
        return Err(DataError::TooLarge {
            what: "join output rows",
            limit: max_output_rows,
            got: usize::try_from(total_matches).unwrap_or(usize::MAX),
        });
    }
    let mut rows = Vec::with_capacity(total_matches as usize);
    for lrow in &left.rows {
        if cell(lrow, li).is_null() {
            continue;
        }
        if let Some(matches) = index.get(&cell(lrow, li).canonical_key()) {
            for mi in matches {
                let mut out: Vec<Value> =
                    (0..left.columns.len()).map(|i| cell(lrow, i).clone()).collect();
                out.extend(right_cols.iter().map(|i| cell(&right.rows[*mi], *i).clone()));
                rows.push(out);
            }
        }
    }
    Ok(Table::new(format!("{}_join_{}", left.name, right.name), columns, rows).0)
}


#[cfg(test)]
mod ragged_tests {
    use super::*;
    fn ragged() -> Table {
        // Pub fields / deserialized JSON can carry short rows.
        Table { name: "t".into(), columns: vec!["a".into(), "b".into()],
                rows: vec![vec![Value::Int(1)], vec![Value::Int(2), Value::Text("x".into())]] }
    }
    #[test]
    fn ragged_rows_read_as_null_not_panic() {
        let t = ragged();
        let q = Query { select: vec!["b".into()], ..Default::default() };
        let out = query(&t, &q).unwrap();
        assert_eq!(out.rows[0][0], Value::Null);
        let agg = aggregate(&t, &["b".into()], &[Metric::count("n")]).unwrap();
        assert_eq!(agg.rows.len(), 2);
        let joined = join_inner(&t, &t, "b", "b").unwrap();
        assert_eq!(joined.rows.len(), 1); // only the non-null key matches
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;
    fn t(cols: Vec<&str>, rows: Vec<Vec<Value>>) -> Table {
        Table { name: "t".into(), columns: cols.iter().map(|s| s.to_string()).collect(), rows }
    }
    #[test]
    fn numeric_identity_consistent_across_join_group_distinct() {
        // Int(2) and Float(2.0) are the same number everywhere;
        // Bool(true)/Text("true") and Int(2)/Text("2") are not.
        let left = t(vec!["id", "v"], vec![vec![Value::Int(2), Value::Text("a".into())],
                                           vec![Value::Bool(true), Value::Text("b".into())]]);
        let right = t(vec!["id", "w"], vec![vec![Value::Float(2.0), Value::Text("x".into())],
                                            vec![Value::Text("true".into()), Value::Text("y".into())]]);
        let joined = join_inner(&left, &right, "id", "id").unwrap();
        assert_eq!(joined.rows.len(), 1, "only the numeric key matches: {:?}", joined.rows);
        assert_eq!(joined.rows[0][1], Value::Text("a".into()));

        let mixed = t(vec!["g"], vec![vec![Value::Int(2)], vec![Value::Float(2.0)],
                                      vec![Value::Bool(true)], vec![Value::Text("true".into())]]);
        let agg = aggregate(&mixed, &["g".into()], &[Metric::count("n")]).unwrap();
        assert_eq!(agg.rows.len(), 3, "2/2.0 one group, true/\"true\" separate: {:?}", agg.rows);
        let cd = aggregate(&mixed, &[], &[Metric::of(AggFunc::CountDistinct, "g", "n")]).unwrap();
        assert_eq!(cd.rows[0][0], Value::Int(3));
        let q = Query { distinct: true, ..Default::default() };
        assert_eq!(query(&mixed, &q).unwrap().rows.len(), 3);
        assert_eq!(mixed.duplicate_row_count(), 1);
        assert_eq!(mixed.schema()[0].distinct_count, 3);
    }
    #[test]
    fn filter_equality_is_typed_but_numeric_text_still_matches() {
        let table = t(vec!["a"], vec![vec![Value::Bool(true)], vec![Value::Int(2)]]);
        let f = Filter::new("a", Op::Eq, Value::Text("true".into()));
        let q = Query { filters: vec![f], ..Default::default() };
        assert_eq!(query(&table, &q).unwrap().rows.len(), 0);
        // Agent convenience kept: numeric text filter matches numeric cell.
        let f = Filter::new("a", Op::Eq, Value::Text("2".into()));
        let q = Query { filters: vec![f], ..Default::default() };
        assert_eq!(query(&table, &q).unwrap().rows.len(), 1);
        // Missing needle must not match everything.
        let f = Filter { column: "a".into(), op: Op::Contains, value: None, values: vec![] };
        let q = Query { filters: vec![f], ..Default::default() };
        assert_eq!(query(&table, &q).unwrap().rows.len(), 0);
    }
    #[test]
    fn int_sum_exact_and_avg_does_not_overflow() {
        let big = t(vec!["g", "x"], vec![
            vec![Value::Int(1), Value::Int(9_007_199_254_740_993)],
            vec![Value::Int(1), Value::Int(1)],
        ]);
        let agg = aggregate(&big, &["g".into()], &[Metric::of(AggFunc::Sum, "x", "s")]).unwrap();
        assert_eq!(agg.rows[0][1], Value::Int(9_007_199_254_740_994));
        let huge = t(vec!["x"], vec![vec![Value::Float(1e308)], vec![Value::Float(1e308)]]);
        let agg = aggregate(&huge, &[], &[Metric::of(AggFunc::Avg, "x", "a")]).unwrap();
        assert_eq!(agg.rows[0][0], Value::Float(1e308));
    }
}

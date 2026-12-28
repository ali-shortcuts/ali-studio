use agent_ext_data::{
    aggregate, extract_csv, extract_html_tables, extract_json, extract_xml, join_inner, query,
    table_to_json, AggFunc, CsvOptions, DataError, Filter, Limits, Metric, Op, Query, Table,
    Value,
};

fn t(cols: Vec<&str>, rows: Vec<Vec<Value>>) -> Table {
    Table {
        name: "t".into(),
        columns: cols.iter().map(|s| s.to_string()).collect(),
        rows,
    }
}

#[test]
fn html_rowspan_past_last_row_makes_no_phantom_rows() {
    let html = "<table><tr><th>City</th><th>Item</th></tr>\
        <tr><td rowspan=\"5\">Kabul</td><td>tea</td></tr>\
        <tr><td>rice</td></tr></table>";
    let ex = extract_html_tables("x.html", html, &Limits::default()).unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(table.rows.len(), 2, "rowspan overshoot invented rows: {:?}", table.rows);
    assert_eq!(table.cell(1, "City"), Some(&Value::Text("Kabul".into())));
}

#[test]
fn html_colspan_does_not_overwrite_rowspan_cell() {
    // Row 2's colspan=2 cell starts at col 0; col 1 is held by the
    // rowspan from row 1 and must survive (the wide cell shifts right
    // past the occupied slot instead of clobbering it).
    let html = "<table>\
        <tr><td>a</td><td rowspan=\"2\">held</td></tr>\
        <tr><td colspan=\"2\">wide</td></tr></table>";
    let ex = extract_html_tables("x.html", html, &Limits::default()).unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(table.rows.len(), 2, "{:?}", table.rows);
    let row2: Vec<String> = table.rows[1].iter().map(|v| v.display()).collect();
    assert!(row2.contains(&"held".to_string()), "rowspan cell clobbered: {row2:?}");
    assert!(row2.contains(&"wide".to_string()), "{row2:?}");
}

#[test]
fn html_common_entities_and_attr_gt_in_cells() {
    let html = "<table><tr><th>Name</th></tr>\
        <tr><td><a title=\"2 > 1\">caf&eacute; &copy; 2026</a></td></tr></table>";
    let ex = extract_html_tables("x.html", html, &Limits::default()).unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(
        table.cell(0, "Name"),
        Some(&Value::Text("café © 2026".into())),
        "{:?}",
        table.rows
    );
}

#[test]
fn json_flatten_key_collision_is_not_silent_loss() {
    let ex = extract_json(
        "x.json",
        r#"[{"a":{"b":1},"a.b":2}]"#,
        &Limits::default(),
    )
    .unwrap();
    let table = ex.first_table().unwrap();
    let displays: Vec<String> = table.rows[0].iter().map(|v| v.display()).collect();
    assert!(displays.contains(&"1".to_string()), "{table:?}");
    assert!(displays.contains(&"2".to_string()), "colliding value lost: {table:?}");
    assert!(
        ex.warnings.iter().any(|w| w.contains("a.b")),
        "collision must be warned: {:?}",
        ex.warnings
    );
}

#[test]
fn table_to_json_ragged_row_keeps_every_column() {
    let table = t(
        vec!["a", "b"],
        vec![vec![Value::Int(1)], vec![Value::Int(2), Value::Text("x".into()), Value::Int(9)]],
    );
    let json = table_to_json(&table);
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed[0]["a"], 1);
    assert!(parsed[0].as_object().unwrap().contains_key("b"), "missing column dropped: {json}");
    assert!(parsed[0]["b"].is_null(), "{json}");
    assert_eq!(parsed[1]["b"], "x");
}

#[test]
fn filter_empty_needle_and_numeric_text_ordering() {
    let table = t(
        vec!["a"],
        vec![vec![Value::Text("10".into())], vec![Value::Text("1".into())]],
    );
    // Empty needle is a malformed filter, not "match everything".
    let q = Query {
        filters: vec![Filter::new("a", Op::Contains, Value::Text(String::new()))],
        ..Default::default()
    };
    assert_eq!(query(&table, &q).unwrap().rows.len(), 0);
    // Equality already treats numeric text as the number it denotes;
    // ordering must agree ("10" > 2, "1" is not).
    let q = Query {
        filters: vec![Filter::new("a", Op::Gt, Value::Int(2))],
        ..Default::default()
    };
    let out = query(&table, &q).unwrap();
    assert_eq!(out.rows.len(), 1, "{:?}", out.rows);
    assert_eq!(out.rows[0][0], Value::Text("10".into()));
}

#[test]
fn csv_unterminated_quote_warns_and_quoted_empty_row_kept() {
    let ex = extract_csv(
        "x.csv",
        "name,note\na,\"never closed\nb,2\n",
        &CsvOptions::default(),
        &Limits::default(),
    )
    .unwrap();
    assert!(
        ex.warnings.iter().any(|w| w.to_lowercase().contains("unterminated")),
        "unterminated quote silently accepted: {:?}",
        ex.warnings
    );
    // A quoted empty field is a record, not a blank line.
    let ex = extract_csv("x.csv", "name\n\"\"\nx\n", &CsvOptions::default(), &Limits::default())
        .unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(table.rows.len(), 2, "quoted-empty row dropped: {:?}", table.rows);
    assert_eq!(table.rows[0][0], Value::Null);
}

#[test]
fn xml_spaced_equals_attr_and_forbidden_numeric_entities() {
    let ex = extract_xml(
        "x.xml",
        "<root><item id = \"7\"><name>a&#0;b&#00000000068;c</name></item>\
         <item id = \"8\"><name>d</name></item></root>",
        &Limits::default(),
    )
    .unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(table.cell(0, "@id"), Some(&Value::Int(7)), "{table:?}");
    let name = table.cell(0, "name").unwrap().display();
    assert!(!name.contains('\0'), "NUL entity decoded into cell: {name:?}");
    assert!(name.contains('D'), "long zero-padded entity not decoded: {name:?}");
}

#[test]
fn join_and_aggregate_output_rows_are_capped() {
    // Duplicate keys on both sides: 500 x 500 = 250,000 output rows
    // from only 1,000 input rows. The output must fail closed at the
    // same row cap extraction uses (Limits::default().max_rows),
    // not materialise the cartesian blowup.
    let dup = |n: usize| {
        t(vec!["id", "v"], (0..n).map(|i| vec![Value::Int(1), Value::Int(i as i64)]).collect())
    };
    let err = join_inner(&dup(500), &dup(500), "id", "id").unwrap_err();
    assert!(
        matches!(err, DataError::TooLarge { limit, got, .. }
            if limit == Limits::default().max_rows && got == 250_000),
        "join blowup not capped explicitly: {err:?}"
    );
    // A join under the cap still works.
    assert_eq!(join_inner(&dup(10), &dup(10), "id", "id").unwrap().rows.len(), 100);

    // Aggregate: one group per row past the cap is likewise an
    // explicit error, never a silently huge output table.
    let many = t(
        vec!["g"],
        (0..=Limits::default().max_rows).map(|i| vec![Value::Int(i as i64)]).collect(),
    );
    let err = aggregate(&many, &["g".into()], &[Metric::count("n")]).unwrap_err();
    assert!(
        matches!(err, DataError::TooLarge { limit, .. } if limit == Limits::default().max_rows),
        "aggregate blowup not capped explicitly: {err:?}"
    );
}

#[test]
fn mixed_int_float_sum_keeps_integer_precision() {
    // 2^53 + 1 is not representable in f64; routing the Int cells
    // through f64 rounded it before the float part was even added.
    let table = t(
        vec!["x"],
        vec![
            vec![Value::Int(9_007_199_254_740_993)],
            vec![Value::Int(1)],
            vec![Value::Float(0.0)],
        ],
    );
    let agg = aggregate(&table, &[], &[Metric::of(AggFunc::Sum, "x", "s")]).unwrap();
    assert_eq!(agg.rows[0][0], Value::Float(9_007_199_254_740_994.0), "{:?}", agg.rows);
    // Cancellation: exact integer part is 1, plus the 0.5 float part.
    let table = t(
        vec!["x"],
        vec![
            vec![Value::Int(9_007_199_254_740_993)],
            vec![Value::Int(-9_007_199_254_740_992)],
            vec![Value::Float(0.5)],
        ],
    );
    let agg = aggregate(&table, &[], &[Metric::of(AggFunc::Sum, "x", "s")]).unwrap();
    assert_eq!(agg.rows[0][0], Value::Float(1.5), "{:?}", agg.rows);
    // Integral float part joins the exact integer accumulation too.
    let table = t(
        vec!["x"],
        vec![vec![Value::Int(9_007_199_254_740_993)], vec![Value::Float(1.0)]],
    );
    let agg = aggregate(&table, &[], &[Metric::of(AggFunc::Sum, "x", "s")]).unwrap();
    assert_eq!(agg.rows[0][0], Value::Float(9_007_199_254_740_994.0), "{:?}", agg.rows);
}

#[test]
fn min_max_exclude_non_finite_like_sum_avg() {
    let table = t(
        vec!["x"],
        vec![
            vec![Value::Float(f64::NAN)],
            vec![Value::Float(f64::INFINITY)],
            vec![Value::Float(f64::NEG_INFINITY)],
            vec![Value::Int(5)],
            vec![Value::Float(2.5)],
        ],
    );
    let agg = aggregate(
        &table,
        &[],
        &[
            Metric::of(AggFunc::Min, "x", "lo"),
            Metric::of(AggFunc::Max, "x", "hi"),
            Metric::of(AggFunc::Sum, "x", "s"),
        ],
    )
    .unwrap();
    assert_eq!(agg.rows[0][0], Value::Float(2.5), "min kept -inf: {:?}", agg.rows);
    assert_eq!(agg.rows[0][1], Value::Int(5), "max kept NaN/inf: {:?}", agg.rows);
    assert_eq!(agg.rows[0][2], Value::Float(7.5), "{:?}", agg.rows);
    // Only non-finite input: Null, exactly as Sum/Avg already do.
    let table = t(vec!["x"], vec![vec![Value::Float(f64::INFINITY)], vec![Value::Float(f64::NAN)]]);
    let agg = aggregate(
        &table,
        &[],
        &[Metric::of(AggFunc::Min, "x", "lo"), Metric::of(AggFunc::Max, "x", "hi")],
    )
    .unwrap();
    assert_eq!(agg.rows[0], vec![Value::Null, Value::Null], "{:?}", agg.rows);
}

#[test]
fn html_unclosed_rows_and_cells_do_not_swallow_following_rows() {
    // Browsers imply </td>/</th> at the next cell and </tr> at the
    // next row; the parser used to merge everything into one row.
    let html = "<table><tr><th>A<th>B<tr><td>1<td>2<tr><td>3<td>4</table>";
    let ex = extract_html_tables("x.html", html, &Limits::default()).unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(table.columns, vec!["A", "B"], "{table:?}");
    assert_eq!(
        table.rows,
        vec![vec![Value::Int(1), Value::Int(2)], vec![Value::Int(3), Value::Int(4)]],
        "{table:?}"
    );
    // Mixed: cells closed, rows unclosed (and vice versa).
    let html = "<table><tr><td>a</td><td>b</td><tr><td>c<td>d</tr></table>";
    let ex = extract_html_tables("x.html", html, &Limits::default()).unwrap();
    let table = ex.first_table().unwrap();
    assert_eq!(table.rows.len(), 2, "{table:?}");
    assert_eq!(table.rows[1][0], Value::Text("c".into()), "{table:?}");
    assert_eq!(table.rows[1][1], Value::Text("d".into()), "{table:?}");
}

#[test]
fn html_nested_table_rows_are_not_duplicated_into_outer() {
    let html = "<table><tr><th>Name</th><th>Detail</th></tr>\
        <tr><td>outer1</td><td><table><tr><th>X</th></tr>\
        <tr><td>inner1</td></tr><tr><td>inner2</td></tr></table></td></tr>\
        <tr><td>outer2</td><td>plain</td></tr></table>";
    let ex = extract_html_tables("x.html", html, &Limits::default()).unwrap();
    assert_eq!(ex.tables.len(), 2, "{:?}", ex.tables);
    let outer = &ex.tables[0];
    assert_eq!(outer.rows.len(), 2, "inner rows leaked into outer: {:?}", outer.rows);
    assert_eq!(outer.cell(0, "Name"), Some(&Value::Text("outer1".into())));
    assert_eq!(outer.cell(1, "Name"), Some(&Value::Text("outer2".into())));
    let outer_text: Vec<String> =
        outer.rows.iter().flatten().map(|v| v.display()).collect();
    assert!(
        !outer_text.iter().any(|s| s.contains("inner1") || s.contains("inner2")),
        "inner cell text duplicated into outer: {outer_text:?}"
    );
    let inner = &ex.tables[1];
    assert_eq!(inner.columns, vec!["X"], "{inner:?}");
    assert_eq!(inner.rows.len(), 2, "{inner:?}");
    assert_eq!(inner.rows[0][0], Value::Text("inner1".into()));
}

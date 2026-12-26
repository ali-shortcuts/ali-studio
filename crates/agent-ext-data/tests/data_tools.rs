use agent_ext_data::*;

fn lim() -> Limits {
    Limits::default()
}

const SALES: &str = "city,product,units,price,day\n\
Kabul,tea,10,2.5,2026-12-01\n\
Herat,tea,4,2.5,2026-12-01\n\
Kabul,rice,7,10,2026-12-02\n\
Kabul,tea,,2.5,2026-12-03\n";

#[test]
fn csv_typed_schema_and_profile() {
    let ex = extract_csv("sales.csv", SALES, &CsvOptions::default(), &lim()).unwrap();
    let t = ex.first_table().unwrap();
    assert_eq!(t.name, "sales");
    assert_eq!(t.row_count(), 4);
    assert_eq!(t.cell(0, "units"), Some(&Value::Int(10)));
    assert_eq!(t.cell(3, "units"), Some(&Value::Null));
    let schema = t.schema();
    let by = |n: &str| schema.iter().find(|c| c.name == n).unwrap().clone();
    assert_eq!(by("city").inferred_type, ColumnType::Text);
    assert_eq!(by("units").inferred_type, ColumnType::Int);
    assert!(by("units").nullable);
    assert_eq!(by("price").inferred_type, ColumnType::Float);
    assert_eq!(by("day").inferred_type, ColumnType::Date);
    assert_eq!(by("city").distinct_count, 2);
    assert_eq!(by("units").numeric_max, Some(10.0));
    assert_eq!(t.profile().null_cells, 1);
}

#[test]
fn csv_quotes_delimiter_sniff_bom_ragged_dup_header() {
    let input = "\u{feff}name;note;name\n\"A; B\";\"said \"\"hi\"\"\";x\nshort;row\n";
    let ex = extract_csv("x.csv", input, &CsvOptions::default(), &lim()).unwrap();
    let t = ex.first_table().unwrap();
    assert_eq!(t.columns, vec!["name", "note", "name_2"]);
    assert_eq!(t.cell(0, "name"), Some(&Value::Text("A; B".into())));
    assert_eq!(t.cell(0, "note"), Some(&Value::Text("said \"hi\"".into())));
    assert_eq!(t.cell(1, "name_2"), Some(&Value::Null)); // ragged padded
    assert!(ex.warnings.iter().any(|w| w.contains("duplicate")));
    assert!(ex.warnings.iter().any(|w| w.contains("ragged")));
}

#[test]
fn csv_no_header_tsv_and_leading_zero_id_stays_text() {
    let opts = CsvOptions { delimiter: Some(b'\t'), has_header: false };
    let ex = extract_csv("ids.tsv", "007\ttrue\n042\tfalse\n", &opts, &lim()).unwrap();
    let t = ex.first_table().unwrap();
    assert_eq!(t.columns, vec!["col1", "col2"]);
    assert_eq!(t.cell(0, "col1"), Some(&Value::Text("007".into())));
    assert_eq!(t.cell(0, "col2"), Some(&Value::Bool(true)));
    assert_eq!(t.schema()[1].inferred_type, ColumnType::Bool);
}

#[test]
fn json_array_objects_union_keys_and_flatten() {
    let input = r#"[
      {"id":1,"user":{"name":"Ali","city":"Kabul"},"tags":["a","b"],"score":9.5},
      {"id":2,"user":{"name":"Noor"},"extra":true}
    ]"#;
    let ex = extract_json("people.json", input, &lim()).unwrap();
    let t = ex.first_table().unwrap();
    assert!(t.columns.contains(&"user.city".to_string()));
    assert_eq!(t.cell(0, "user.name"), Some(&Value::Text("Ali".into())));
    assert_eq!(t.cell(1, "user.city"), Some(&Value::Null));
    assert_eq!(t.cell(0, "tags"), Some(&Value::Text("[\"a\",\"b\"]".into())));
    assert_eq!(t.cell(0, "score"), Some(&Value::Float(9.5)));
    // JSON string numbers stay text.
    let ex2 = extract_json("n.json", r#"[{"a":"42"}]"#, &lim()).unwrap();
    assert_eq!(ex2.first_table().unwrap().cell(0, "a"), Some(&Value::Text("42".into())));
}

#[test]
fn json_object_of_arrays_and_ndjson_and_array_of_arrays() {
    let ex = extract_json(
        "shop.json",
        r#"{"shop":"x","items":[{"sku":"a","qty":2},{"sku":"b","qty":3}]}"#,
        &lim(),
    )
    .unwrap();
    assert_eq!(ex.tables.len(), 2);
    assert_eq!(ex.table_named("items").unwrap().row_count(), 2);

    let nd = "{\"a\":1}\n{\"a\":2,\"b\":\"x\"}\n";
    let ex = extract_json("log.ndjson", nd, &lim()).unwrap();
    assert_eq!(ex.first_table().unwrap().row_count(), 2);
    assert!(ex.warnings.iter().any(|w| w.contains("NDJSON")));

    let ex = extract_json("grid.json", r#"[["a","b"],[1,2],[3,4]]"#, &lim()).unwrap();
    let t = ex.first_table().unwrap();
    assert_eq!(t.columns, vec!["a", "b"]);
    assert_eq!(t.row_count(), 2);
}

#[test]
fn xml_repeated_records_attrs_nested_entities() {
    let input = r#"<?xml version="1.0"?>
<catalog>
  <book id="1"><title>Tea &amp; Rice</title><price>12.5</price><tag>a</tag><tag>b</tag></book>
  <book id="2"><title>Herat</title><price>7</price></book>
</catalog>"#;
    let ex = extract_xml("catalog.xml", input, &lim()).unwrap();
    let t = ex.first_table().unwrap();
    assert_eq!(t.name, "book");
    assert_eq!(t.row_count(), 2);
    assert_eq!(t.cell(0, "@id"), Some(&Value::Int(1)));
    assert_eq!(t.cell(0, "title"), Some(&Value::Text("Tea & Rice".into())));
    assert_eq!(t.cell(0, "tag"), Some(&Value::Text("a; b".into())));
    assert_eq!(t.cell(1, "tag"), Some(&Value::Null));
    assert_eq!(t.schema().iter().find(|c| c.name == "price").unwrap().inferred_type, ColumnType::Float);
}

#[test]
fn xml_entity_declaration_is_refused() {
    let evil = r#"<?xml version="1.0"?><!DOCTYPE r [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><r><a>&xxe;</a></r>"#;
    assert_eq!(extract_xml("e.xml", evil, &lim()), Err(DataError::ForbiddenEntity));
    // Mismatched tags are a parse error, not a panic.
    assert!(matches!(
        extract_xml("e.xml", "<a><b></a>", &lim()),
        Err(DataError::Parse { .. })
    ));
}

#[test]
fn html_tables_caption_colspan_rowspan_entities_script() {
    let input = r#"<html><body>
<script>var x = "<table><tr><td>evil</td></tr></table>";</script>
<table>
  <caption>Sales &amp; Stock</caption>
  <tr><th>City</th><th colspan="2">Item</th></tr>
  <tr><td rowspan="2">Kabul</td><td>tea</td><td>10</td></tr>
  <tr><td>rice</td><td>7</td></tr>
</table>
<table><tr><td>only</td><td>2</td></tr></table>
</body></html>"#;
    let ex = extract_html_tables("page.html", input, &lim()).unwrap();
    assert_eq!(ex.tables.len(), 2);
    let t = &ex.tables[0];
    assert_eq!(t.name, "Sales & Stock");
    assert_eq!(t.row_count(), 2);
    assert_eq!(t.cell(1, "City"), Some(&Value::Text("Kabul".into()))); // rowspan fill
    assert_eq!(t.rows[0][2], Value::Int(10));
    assert_eq!(ex.tables[1].columns, vec!["col1", "col2"]);
    assert!(extract_html_tables("p.html", "<p>none</p>", &lim()).is_err());
}

#[test]
fn query_filter_sort_select_limit_distinct_null_semantics() {
    let ex = extract_csv("sales.csv", SALES, &CsvOptions::default(), &lim()).unwrap();
    let t = ex.first_table().unwrap();
    let q = Query {
        select: vec!["city".into(), "units".into()],
        filters: vec![
            Filter::new("city", Op::Eq, Value::Text("Kabul".into())),
            Filter::new("units", Op::Gt, Value::Int(5)),
        ],
        sort: vec![("units".into(), false)],
        ..Default::default()
    };
    let out = query(t, &q).unwrap();
    assert_eq!(out.row_count(), 2); // null units row excluded by Gt
    assert_eq!(out.cell(0, "units"), Some(&Value::Int(10)));

    let q = Query {
        filters: vec![Filter::is_null("units")],
        ..Default::default()
    };
    assert_eq!(query(t, &q).unwrap().row_count(), 1);

    let q = Query {
        select: vec!["city".into()],
        distinct: true,
        sort: vec![("city".into(), true)],
        limit: Some(1),
        ..Default::default()
    };
    let out = query(t, &q).unwrap();
    assert_eq!(out.rows, vec![vec![Value::Text("Herat".into())]]);

    let q = Query {
        filters: vec![Filter {
            column: "product".into(),
            op: Op::In,
            value: None,
            values: vec![Value::Text("tea".into())],
        }],
        ..Default::default()
    };
    assert_eq!(query(t, &q).unwrap().row_count(), 3);
    assert!(matches!(
        query(t, &Query { select: vec!["nope".into()], ..Default::default() }),
        Err(DataError::UnknownColumn(_))
    ));
}

#[test]
fn aggregate_group_by_metrics() {
    let ex = extract_csv("sales.csv", SALES, &CsvOptions::default(), &lim()).unwrap();
    let t = ex.first_table().unwrap();
    let agg = aggregate(
        t,
        &["city".to_string()],
        &[
            Metric::count("rows"),
            Metric::of(AggFunc::Sum, "units", "total_units"),
            Metric::of(AggFunc::Avg, "price", "avg_price"),
            Metric::of(AggFunc::CountDistinct, "product", "products"),
            Metric::of(AggFunc::Max, "units", "max_units"),
        ],
    )
    .unwrap();
    assert_eq!(agg.row_count(), 2);
    // Sorted by group key: Herat, Kabul.
    assert_eq!(agg.cell(1, "city"), Some(&Value::Text("Kabul".into())));
    assert_eq!(agg.cell(1, "rows"), Some(&Value::Int(3)));
    assert_eq!(agg.cell(1, "total_units"), Some(&Value::Int(17))); // null ignored
    assert_eq!(agg.cell(1, "products"), Some(&Value::Int(2)));
    assert_eq!(agg.cell(0, "avg_price"), Some(&Value::Float(2.5)));

    // Whole-table aggregate (no group-by).
    let all = aggregate(t, &[], &[Metric::count("n")]).unwrap();
    assert_eq!(all.cell(0, "n"), Some(&Value::Int(4)));
}

#[test]
fn join_inner_null_keys_never_match() {
    let a = extract_csv("a.csv", "id,name\n1,Ali\n2,Noor\n, Ghost\n", &CsvOptions::default(), &lim())
        .unwrap();
    let b = extract_csv("b.csv", "id,city\n1,Kabul\n1,Herat\n,Nowhere\n", &CsvOptions::default(), &lim())
        .unwrap();
    let joined = join_inner(a.first_table().unwrap(), b.first_table().unwrap(), "id", "id").unwrap();
    assert_eq!(joined.columns, vec!["id", "name", "city"]);
    assert_eq!(joined.row_count(), 2);
}

#[test]
fn markdown_report_escapes_and_truncation_note() {
    let ex = extract_csv(
        "x.csv",
        "a,b\n\"p|pe\",\"line1\nline2\"\n2,3\n4,5\n",
        &CsvOptions::default(),
        &lim(),
    )
    .unwrap();
    let t = ex.first_table().unwrap();
    let md = table_to_markdown(t, Some(1));
    assert!(md.contains("p\\|pe"));
    assert!(md.contains("line1<br>line2"));
    assert!(md.contains("2 more row(s) not shown"));
    let report = markdown_report(t, &ReportOptions { preview_rows: 2, ..Default::default() });
    assert!(report.contains("## Schema (inferred)"));
    assert!(report.contains("Rows: 3"));
    let combined = extracted_to_markdown(&ex, &ReportOptions::default());
    assert!(combined.contains("Source format: `csv`"));
}

#[test]
fn round_trip_csv_and_json() {
    let ex = extract_csv("sales.csv", SALES, &CsvOptions::default(), &lim()).unwrap();
    let t = ex.first_table().unwrap();
    let csv = table_to_csv(t);
    let back = extract_csv("sales.csv", &csv, &CsvOptions::default(), &lim()).unwrap();
    assert_eq!(back.first_table().unwrap().rows, t.rows);

    let json = table_to_json(t);
    let back = extract_json("sales.json", &json, &lim()).unwrap();
    assert_eq!(back.first_table().unwrap().rows, t.rows);
}

#[test]
fn auto_detect_and_limits_fail_closed() {
    assert_eq!(detect_format("x", "{\"a\":1}"), Some(SourceFormat::Json));
    assert_eq!(detect_format("x", "<html><table></table>"), Some(SourceFormat::Html));
    assert_eq!(detect_format("x", "<root><a>1</a></root>"), Some(SourceFormat::Xml));
    assert_eq!(detect_format("data.csv", "whatever"), Some(SourceFormat::Csv));
    // Regression: byte 512 inside a multibyte char must not panic
    // the 512-byte sniff window (Persian HTML/XML pages).
    let html = format!("<html>{}خ{}", "a".repeat(505), "b".repeat(64));
    assert_eq!(detect_format("x", &html), Some(SourceFormat::Html));
    let xml = format!("<{}خ{}", "a".repeat(510), "b".repeat(64));
    assert_eq!(detect_format("x", &xml), Some(SourceFormat::Xml));
    let ex = extract_auto("sales", SALES, &lim()).unwrap();
    assert_eq!(ex.format, SourceFormat::Csv);

    let tiny = Limits { max_input_bytes: 4, ..Limits::default() };
    assert!(matches!(
        extract_csv("s.csv", SALES, &CsvOptions::default(), &tiny),
        Err(DataError::TooLarge { .. })
    ));
    let few_rows = Limits { max_rows: 2, ..Limits::default() };
    assert!(matches!(
        extract_csv("s.csv", SALES, &CsvOptions::default(), &few_rows),
        Err(DataError::TooLarge { what: "rows", .. })
    ));
    assert_eq!(extract_csv("s.csv", "  \n", &CsvOptions::default(), &lim()), Err(DataError::EmptyInput));
}

#[test]
fn mixed_type_column_is_honest() {
    let ex = extract_json("m.json", r#"[{"v":1},{"v":"x"},{"v":2.5}]"#, &lim()).unwrap();
    assert_eq!(ex.first_table().unwrap().schema()[0].inferred_type, ColumnType::Mixed);
    // int+float widens to float.
    let ex = extract_json("m.json", r#"[{"v":1},{"v":2.5}]"#, &lim()).unwrap();
    assert_eq!(ex.first_table().unwrap().schema()[0].inferred_type, ColumnType::Float);
}

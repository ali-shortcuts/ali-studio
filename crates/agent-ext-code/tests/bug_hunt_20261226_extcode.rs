use agent_ext_code::walk::walk_files;
use agent_ext_code::*;
use std::path::PathBuf;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("extcode-bughunt-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn write(root: &PathBuf, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

#[test]
fn gitignore_anchored_slash_glob_and_multidot_extension() {
    let root = tmpdir("ignore");
    write(&root, ".gitignore", "/gen\n/doc/*.txt\n*.tar.gz\n\\#hash.txt\n");
    for f in ["gen/x.txt", "src/gen/y.txt", "doc/a.txt", "doc/sub/b.txt",
              "keep.tar.gz", "#hash.txt", "src/main.rs"] {
        write(&root, f, "x\n");
    }
    let got: Vec<String> = walk_files(&root, false, 100)
        .iter().map(|p| p.to_string_lossy().replace('\\', "/")).collect();
    assert!(got.contains(&"src/gen/y.txt".to_string()), "{got:?}");
    assert!(got.contains(&"doc/sub/b.txt".to_string()), "{got:?}");
    assert!(!got.contains(&"gen/x.txt".to_string()), "{got:?}");
    assert!(!got.contains(&"doc/a.txt".to_string()), "{got:?}");
    assert!(!got.contains(&"keep.tar.gz".to_string()), "{got:?}");
    assert!(!got.contains(&"#hash.txt".to_string()), "{got:?}");
    // Cap subset must be deterministic alphabetical, not reverse-dir DFS.
    let root2 = tmpdir("walkcap");
    write(&root2, "a_dir/a.txt", "x\n");
    write(&root2, "z_dir/z.txt", "x\n");
    let one = walk_files(&root2, false, 1);
    assert_eq!(one[0].to_string_lossy().replace('\\', "/"), "a_dir/a.txt");
}

#[test]
fn search_rejects_newline_query_and_huge_context_is_safe() {
    let root = tmpdir("search");
    write(&root, "a.txt", "one\nneedle\nthree\n");
    assert!(search_text(&root, "nee\ndle", &SearchOptions::default()).is_err());
    let hits = search_text(&root, "needle", &SearchOptions {
        context_lines: usize::MAX, ..SearchOptions::default()
    }).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].context_before, vec!["one".to_string()]);
    assert_eq!(hits[0].context_after, vec!["three".to_string()]);
}

#[test]
fn repo_map_budget_focus_and_symbol_forms() {
    let entry = |path: &str, rank: f64, syms: Vec<Symbol>| FileEntry {
        path: PathBuf::from(path), language: "rust", lines: 3, bytes: 10,
        symbols: syms, rank,
    };
    let sym = Symbol { name: "alpha".into(), kind: SymbolKind::Function,
        line: 1, signature: "fn alpha()".into() };
    let map = RepoMap { root: PathBuf::from("."), files: vec![
        entry("src/a.rs", 0.0, vec![sym]),
        entry("src/alpha.rs", 6.0, vec![]),
    ]};
    assert_eq!(map.render(0, &[]), "");
    assert!(map.render(10, &[]).len() <= 10, "{:?}", map.render(10, &[]));
    // Duplicate focus terms must not double-boost.
    let ranked = map.ranked_files(&["alpha".into(), "alpha".into()]);
    assert_eq!(ranked[0].path, PathBuf::from("src/alpha.rs"));

    let rust = extract_symbols("rust",
        "pub const fn make() {}\nstatic COUNT: u32 = 1;\npub extern \"C\" fn ffi() {}\n");
    let names: Vec<&str> = rust.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"make"), "{names:?}");
    assert!(names.contains(&"COUNT"), "{names:?}");
    assert!(names.contains(&"ffi"), "{names:?}");
    assert!(!names.contains(&"fn"), "{names:?}");
    let js = extract_symbols("javascript",
        "function* gen() {}\nvar run = () => 1;\n");
    let names: Vec<&str> = js.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"gen"), "{names:?}");
    assert!(names.contains(&"run"), "{names:?}");
    let sh = extract_symbols("shell", "function deploy {\n}\n");
    assert_eq!(sh[0].name, "deploy");
}

#[test]
fn review_latest_is_code_and_secret_shapes_are_caught() {
    let diff = "\
--- a/src/latest.rs
+++ b/src/latest.rs
@@ -1,1 +1,6 @@
 fn f() {}
+fn g() { todo!() }
+let s = sprint(x);
+let x = \"short\"; let api_key = \"abcd1234efgh5678\";
+let k = \"sk_live_1234567890abcdef\";
+let p = \"-----BEGIN PRIVATE KEY-----\";
";
    let report = review_diff(diff);
    let rules: Vec<&str> = report.findings.iter().map(|f| f.rule).collect();
    assert!(rules.contains(&"panic-prone"), "{rules:?}");
    assert!(!rules.contains(&"debug-output"), "{rules:?}");
    let secrets = rules.iter().filter(|r| **r == "possible-secret").count();
    assert!(secrets >= 3, "{rules:?}");
    let diff2 = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,2 @@\n fn f() {}\n+let TODOLIST = 1;\n";
    let r2 = review_diff(diff2);
    assert!(!r2.findings.iter().any(|f| f.rule == "todo-added"), "{:?}", r2.findings);
}

#[test]
fn patch_overlapping_anchor_and_executable_modes() {
    let root = tmpdir("patch");
    write(&root, "a.txt", "aaa\n");
    // "aa" occurs twice in "aaa" (overlapping); uniqueness must fail.
    assert!(apply_search_replace(&root, "a.txt", "aa", "b", false).is_err());
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "aaa\n");

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let create = "diff --git a/run.sh b/run.sh\nnew file mode 100755\n\
                      --- /dev/null\n+++ b/run.sh\n@@ -0,0 +1 @@\n+echo hi\n";
        apply_patch(&root, create, &PatchOptions::new()).unwrap();
        let mode = std::fs::metadata(root.join("run.sh")).unwrap().permissions().mode();
        assert!(mode & 0o111 != 0, "created script not executable: {mode:o}");
        let rename = "diff --git a/run.sh b/run2.sh\nsimilarity index 100%\n\
                      rename from run.sh\nrename to run2.sh\n";
        let applied = apply_patch(&root, rename, &PatchOptions::new()).unwrap();
        let mode = std::fs::metadata(root.join("run2.sh")).unwrap().permissions().mode();
        assert!(mode & 0o111 != 0, "renamed script lost executable bit: {mode:o}");
        applied.rollback(&root).unwrap();
        let mode = std::fs::metadata(root.join("run.sh")).unwrap().permissions().mode();
        assert!(mode & 0o111 != 0, "rollback lost executable bit: {mode:o}");
    }
}

#[test]
fn test_parsers_do_not_inflate_counts() {
    let jest = parse_test_output(Framework::Jest,
        "Tests: 1 failed, 2 passed, 3 total\nTests: 0 failed, 5 passed, 5 total\n", "", Some(1));
    assert_eq!((jest.passed, jest.failed), (7, 1));

    let py = parse_test_output(Framework::Pytest,
        "captured: 10 passed in the other suite\n1 failed, 2 passed in 0.10s\n", "", Some(1));
    assert_eq!((py.passed, py.failed), (2, 1));
    let py_err = parse_test_output(Framework::Pytest,
        "1 error in 0.10s\n", "", Some(1));
    assert_eq!(py_err.failed, 1);

    let go = parse_test_output(Framework::GoTest,
        "--- PASS: TestA (0.00s)\n    --- PASS: TestA/sub (0.00s)\n\
         --- FAIL: TestB (0.00s)\n    --- FAIL: TestB/sub (0.00s)\n", "", Some(1));
    assert_eq!((go.passed, go.failed, go.failures.len()), (1, 1, 1));

    let cargo = parse_test_output(Framework::Cargo,
        "test alpha ... FAILED\ntest beta ... FAILED\n\
         failures:\n---- alpha stdout ----\nthread 'alpha' panicked at src/a.rs:1:1:\nfirst boom\n\
         ---- beta stdout ----\nthread 'beta' panicked at src/b.rs:2:2:\nsecond boom\n\
         test result: FAILED. 0 passed; 2 failed; 0 ignored\n", "", Some(101));
    assert!(cargo.failures[0].detail.contains("first boom"), "{:?}", cargo.failures);
    assert!(cargo.failures[1].detail.contains("second boom"), "{:?}", cargo.failures);
}

#[test]
fn detect_requires_files_and_huge_timeout_is_safe() {
    let root = tmpdir("detect");
    std::fs::create_dir_all(root.join("Cargo.toml")).unwrap();
    write(&root, "package.json", "{}\n");
    let cmd = detect_test_command(&root).unwrap();
    assert_eq!(cmd.framework, Framework::Jest);
    let quick = TestCommand { framework: Framework::Unknown,
        program: "true".into(), args: vec![] };
    let r = run_tests(&root, &quick, u64::MAX).unwrap();
    assert_eq!(r.exit_code, Some(0));
}

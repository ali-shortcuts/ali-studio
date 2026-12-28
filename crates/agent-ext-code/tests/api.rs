use agent_ext_code::*;
use std::fs;
use std::path::PathBuf;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("agent-ext-code-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn seed(root: &PathBuf) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join(".gitignore"), "ignored.txt\n*.log\n").unwrap();
    fs::write(root.join("src/lib.rs"),
        "pub fn greet(name: &str) -> String {\n    format!(\"hi {name}\")\n}\npub struct Greeter;\n").unwrap();
    fs::write(root.join("src/main.rs"),
        "fn main() {\n    println!(\"{}\", greet(\"ali\"));\n}\n").unwrap();
    fs::write(root.join("app.py"),
        "class Service:\n    pass\n\ndef run_service():\n    return Service()\n").unwrap();
    fs::write(root.join("ignored.txt"), "greet secret\n").unwrap();
    fs::write(root.join("debug.log"), "greet\n").unwrap();
}

#[test]
fn repo_map_ranks_and_renders_within_budget() {
    let root = tmpdir("map");
    seed(&root);
    let map = build_repo_map(&root, &RepoMapOptions::default()).unwrap();
    let paths: Vec<String> = map.files.iter().map(|f| f.path.to_string_lossy().into_owned()).collect();
    assert!(paths.iter().any(|p| p == "src/lib.rs"), "{paths:?}");
    assert!(!paths.iter().any(|p| p == "ignored.txt"), "gitignore honoured: {paths:?}");
    assert!(!paths.iter().any(|p| p == "debug.log"));
    assert!(map.total_symbols() >= 4, "symbols: {}", map.total_symbols());
    let rendered = map.render(4000, &["greet".into()]);
    assert!(rendered.contains("greet"), "{rendered}");
    assert!(map.render(120, &[]).len() <= 400, "budget roughly honoured");
    // lib.rs is referenced by main.rs => ranks above app.py
    let rank = |p: &str| map.files.iter().find(|f| f.path.to_string_lossy() == p).unwrap().rank;
    assert!(rank("src/lib.rs") > rank("app.py"));
    assert!(map.to_json().contains("\"greet\""));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn symbol_and_text_search() {
    let root = tmpdir("search");
    seed(&root);
    let defs = find_symbol_definitions(&root, "greet", false).unwrap();
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].1.kind, SymbolKind::Function);
    let refs = find_references(&root, "greet", 50).unwrap();
    assert!(refs.len() >= 2, "def + call site: {refs:?}");
    assert!(refs.iter().all(|h| h.path.to_string_lossy() != "ignored.txt"));
    let hits = search_text(&root, "GREET", &SearchOptions {
        case_sensitive: false, include_glob: Some("*.rs".into()), ..Default::default()
    }).unwrap();
    assert!(!hits.is_empty() && hits.iter().all(|h| h.path.to_string_lossy().ends_with(".rs")));
    assert!(search_text(&root, "", &SearchOptions::default()).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_apply_rollback_create_delete_and_escape() {
    let root = tmpdir("patch");
    seed(&root);
    let diff = "\
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,3 @@
 pub fn greet(name: &str) -> String {
-    format!(\"hi {name}\")
+    format!(\"hello {name}\")
 }
--- a/new.txt
+++ b/new.txt
@@ -0,0 +1 @@
+created
";
    // fix create header: unified create uses /dev/null
    let diff = diff.replace("--- a/new.txt", "--- /dev/null");
    let applied = apply_patch(&root, &diff, &PatchOptions::new()).unwrap();
    assert!(fs::read_to_string(root.join("src/lib.rs")).unwrap().contains("hello"));
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "created\n");
    applied.rollback(&root).unwrap();
    assert!(fs::read_to_string(root.join("src/lib.rs")).unwrap().contains("\"hi"));
    assert!(!root.join("new.txt").exists());

    // dry run writes nothing
    let dry = apply_patch(&root, &diff, &PatchOptions { dry_run: true, max_offset: 50 }).unwrap();
    assert!(dry.dry_run && !root.join("new.txt").exists());

    // context mismatch => error, file untouched
    let bad = "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,1 +1,1 @@\n-not present\n+x\n";
    assert!(apply_patch(&root, bad, &PatchOptions::new()).is_err());
    assert!(fs::read_to_string(root.join("src/lib.rs")).unwrap().contains("\"hi"));

    // offset relocation: stated line wrong by 2, context still found
    let shifted = "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -10,3 +10,3 @@\n fn main() {\n-    println!(\"{}\", greet(\"ali\"));\n+    println!(\"{}\", greet(\"world\"));\n }\n";
    apply_patch(&root, shifted, &PatchOptions::new()).unwrap();
    assert!(fs::read_to_string(root.join("src/main.rs")).unwrap().contains("world"));

    // path escape rejected
    let evil = "--- a/../evil.txt\n+++ b/../evil.txt\n@@ -1 +1 @@\n-a\n+b\n";
    assert!(apply_patch(&root, evil, &PatchOptions::new()).is_err());

    // delete file + rollback restores it
    let del = "--- a/app.py\n+++ /dev/null\n@@ -1,5 +0,0 @@\n-class Service:\n-    pass\n-\n-def run_service():\n-    return Service()\n";
    let applied = apply_patch(&root, del, &PatchOptions::new()).unwrap();
    assert!(!root.join("app.py").exists());
    applied.rollback(&root).unwrap();
    assert!(root.join("app.py").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn search_replace_anchor_rules() {
    let root = tmpdir("sr");
    seed(&root);
    let applied = apply_search_replace(&root, "src/lib.rs", "\"hi {name}\"", "\"hey {name}\"", false).unwrap();
    assert!(fs::read_to_string(root.join("src/lib.rs")).unwrap().contains("hey"));
    applied.rollback(&root).unwrap();
    assert!(fs::read_to_string(root.join("src/lib.rs")).unwrap().contains("\"hi"));
    // ambiguous anchor (greet appears in lib once, Greeter contains? exact substring "greet" once) use "pub" twice
    assert!(apply_search_replace(&root, "src/lib.rs", "pub", "pub", false).is_err());
    assert!(apply_search_replace(&root, "src/lib.rs", "absent", "x", false).is_err());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_output_parsers() {
    let cargo = parse_test_output(Framework::Cargo,
        "test a ... ok\ntest b ... FAILED\ntest result: FAILED. 1 passed; 1 failed; 2 ignored; 0 measured\nthread 'b' panicked at src/lib.rs:3: assertion failed",
        "", Some(101));
    assert_eq!((cargo.passed, cargo.failed, cargo.ignored), (1, 1, 2));
    assert_eq!(cargo.failures[0].name, "b");
    assert!(cargo.failures[0].detail.contains("panicked"));
    assert!(!cargo.success());

    let py = parse_test_output(Framework::Pytest,
        "FAILED tests/test_x.py::test_a - assert 1 == 2\n1 failed, 3 passed, 1 skipped in 0.1s",
        "", Some(1));
    assert_eq!((py.passed, py.failed, py.ignored), (3, 1, 1));
    assert_eq!(py.failures[0].name, "tests/test_x.py::test_a");

    let go = parse_test_output(Framework::GoTest,
        "--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.00s)\n--- SKIP: TestC (0.00s)\nFAIL",
        "", Some(1));
    assert_eq!((go.passed, go.failed, go.ignored), (1, 1, 1));

    let jest = parse_test_output(Framework::Jest,
        "FAIL src/a.test.js\nTests:       1 failed, 9 passed, 10 total", "", Some(1));
    assert_eq!((jest.passed, jest.failed), (9, 1));
    assert!(jest.to_json().contains("\"failed\":1"));
}

#[test]
fn detect_and_run_real_command() {
    let root = tmpdir("run");
    fs::write(root.join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
    assert_eq!(detect_test_command(&root).unwrap().framework, Framework::Cargo);
    // Run a trivial real command through the runner (not cargo itself).
    // Portable trivial command: sh on Unix, cmd.exe on Windows (no sh there).
    let (shell, flag, ok_cmd, slow_cmd) = if cfg!(windows) {
        ("cmd", "/C", "echo ok", "ping -n 6 127.0.0.1 >NUL")
    } else {
        ("sh", "-c", "echo ok", "sleep 5")
    };
    let cmd = TestCommand { framework: Framework::Unknown, program: shell.into(),
        args: vec![flag.into(), ok_cmd.into()] };
    let report = run_tests(&root, &cmd, 10).unwrap();
    assert!(report.success(), "{}", report.summary());
    let slow = TestCommand { framework: Framework::Unknown, program: shell.into(),
        args: vec![flag.into(), slow_cmd.into()] };
    assert!(run_tests(&root, &slow, 1).is_err(), "timeout enforced");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn diff_review_flags_risks() {
    let diff = "\
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,1 +1,4 @@
 pub fn f() {}
+const API_KEY: &str = \"supersecretvalue123\";
+pub fn g() { todo!() }
+// TODO finish this
";
    let report = review_diff(diff);
    assert_eq!(report.additions, 3);
    assert!(report.has_errors(), "{}", report.render());
    assert!(report.findings.iter().any(|f| f.rule == "possible-secret"));
    assert!(report.findings.iter().any(|f| f.rule == "panic-prone"));
    assert!(report.findings.iter().any(|f| f.rule == "todo-added"));
    let clean = review_diff("--- a/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b\n");
    assert!(!clean.has_errors());
    assert!(review_diff("not a diff").has_errors());
}

#[test]
fn extract_symbols_languages() {
    assert_eq!(extract_symbols("go", "func (s *Server) Start() {}\ntype Config struct {}\n").len(), 2);
    assert_eq!(extract_symbols("python", "async def fetch():\n    pass\n").len(), 1);
    assert_eq!(extract_symbols("typescript", "export const go = () => 1;\ninterface User {}\n").len(), 2);
    assert_eq!(extract_symbols("shell", "deploy() {\n echo hi\n}\n").len(), 1);
}

#[test]
fn parse_diff_never_panics_on_multibyte_lines() {
    // Regression: &raw[1..] / &s[1..] panicked when a malformed
    // (LLM-written) diff had a multibyte first char in a hunk line
    // or hunk header.
    let diff = "--- a/x.txt\n+++ b/x.txt\n@@ -2 +2 @@\n-سلام\nااین خط خراب است\n+درود\n";
    let files = parse_unified_diff(diff).expect("diff parses");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].hunks.len(), 1);
    // Malformed header ranges degrade to (0, 1), not a panic.
    let bad = "--- a/x\n+++ b/x\n@@ اا بب @@\n-a\n+b\n";
    let files = parse_unified_diff(bad).expect("bad header still parses");
    assert_eq!(files[0].hunks[0].old_start, 0);
}

#[test]
fn whole_word_search_never_panics_on_multibyte_text() {
    // Regression: a rejected whole-word match advanced the scan by
    // one byte, landing inside a multibyte char; the next slice
    // panicked. "éé" searching whole-word "é" hits exactly that.
    let root = tmpdir("mbsearch");
    fs::write(root.join("notes.txt"), "éé and é alone\n").unwrap();
    let hits = search_text(&root, "é", &SearchOptions {
        whole_word: true, ..Default::default()
    }).unwrap();
    assert_eq!(hits.len(), 1, "only the standalone é is a whole word: {hits:?}");
    assert_eq!(hits[0].line, 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn case_insensitive_column_is_original_byte_offset() {
    // Regression: 'İ' lowercases to "i̇" (2 -> 3 bytes), so the match
    // offset in the folded line drifted from the original byte column.
    // "İİ needle": needle starts at original byte 5 (column 6), not 7/8.
    let root = tmpdir("cicolumn");
    fs::write(root.join("notes.txt"), "İİ needle here\n").unwrap();
    let hits = search_text(&root, "NEEDLE", &SearchOptions {
        case_sensitive: false, whole_word: true, ..Default::default()
    }).unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].column, 6, "1-based byte column in the original line");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_rename_onto_existing_file_fails_closed() {
    // Regression: rename onto an existing target silently overwrote
    // it, and rollback then deleted it (backup said "did not
    // exist"), destroying the target's original contents.
    let root = tmpdir("rename");
    fs::write(root.join("a.txt"), "alpha\n").unwrap();
    fs::write(root.join("b.txt"), "precious\n").unwrap();
    let diff = "--- a/a.txt\n+++ b/b.txt\n@@ -1 +1 @@\n-alpha\n+alpha2\n";
    assert!(apply_patch(&root, diff, &PatchOptions::new()).is_err());
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "alpha\n");
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "precious\n");

    // Rename to a free target still works, and rollback restores it.
    let diff = "--- a/a.txt\n+++ b/c.txt\n@@ -1 +1 @@\n-alpha\n+alpha2\n";
    let applied = apply_patch(&root, diff, &PatchOptions::new()).unwrap();
    assert!(!root.join("a.txt").exists());
    assert_eq!(fs::read_to_string(root.join("c.txt")).unwrap(), "alpha2\n");
    applied.rollback(&root).unwrap();
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "alpha\n");
    assert!(!root.join("c.txt").exists());
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "precious\n");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_header_like_content_lines_stay_in_hunk() {
    // Regression: removing "-- old" / adding "++ new" produces the
    // lines "--- old" / "+++ new", which the parser mistook for new
    // file headers, splitting one edit into bogus extra files.
    let root = tmpdir("hdrcontent");
    fs::write(root.join("doc.txt"), "-- old\nkeep\n").unwrap();
    let diff = "--- a/doc.txt\n+++ b/doc.txt\n@@ -1,2 +1,2 @@\n--- old\n+++ new\n keep\n";
    let files = parse_unified_diff(diff).unwrap();
    assert_eq!(files.len(), 1, "{files:?}");
    apply_patch(&root, diff, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read_to_string(root.join("doc.txt")).unwrap(), "++ new\nkeep\n");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_partial_delete_and_duplicate_target_fail_closed() {
    let root = tmpdir("partialdel");
    fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
    // Hunk removes only the first line: must not delete the rest.
    let del = "--- a/a.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-one\n";
    assert!(apply_patch(&root, del, &PatchOptions::new()).is_err());
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one\ntwo\n");
    // Two entries for one file: second used to silently discard first.
    let dup = "\
--- a/a.txt
+++ b/a.txt
@@ -1,1 +1,1 @@
-one
+ONE
--- a/a.txt
+++ b/a.txt
@@ -2,1 +2,1 @@
-two
+TWO
";
    assert!(apply_patch(&root, dup, &PatchOptions::new()).is_err());
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "one\ntwo\n");
    // Create hunk with a context line is not a creation.
    let bad_create = "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1 @@\n context\n";
    assert!(apply_patch(&root, bad_create, &PatchOptions::new()).is_err());
    assert!(!root.join("new.txt").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_preserves_crlf_line_endings() {
    let root = tmpdir("crlf");
    fs::write(root.join("win.txt"), "alpha\r\nbeta\r\n").unwrap();
    let diff = "--- a/win.txt\n+++ b/win.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+BETA\n";
    apply_patch(&root, diff, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("win.txt")).unwrap(), b"alpha\r\nBETA\r\n");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_rejects_non_utf8_and_malformed_hunks() {
    let root = tmpdir("utf8hunk");
    // Latin-1 byte 0xe9: lossy conversion used to rewrite it as U+FFFD.
    fs::write(root.join("a.txt"), b"caf\xe9\nline\n").unwrap();
    let diff = "--- a/a.txt\n+++ b/a.txt\n@@ -2,1 +2,1 @@\n-line\n+LINE\n";
    assert!(apply_patch(&root, diff, &PatchOptions::new()).is_err());
    assert!(apply_search_replace(&root, "a.txt", "line", "LINE", false).is_err());
    assert_eq!(fs::read(root.join("a.txt")).unwrap(), b"caf\xe9\nline\n");
    // Truncated hunk: declares 3 old/new lines, supplies 1 each.
    fs::write(root.join("b.txt"), "one\ntwo\nthree\n").unwrap();
    let trunc = "--- a/b.txt\n+++ b/b.txt\n@@ -1,3 +1,3 @@\n-one\n+ONE\n";
    assert!(apply_patch(&root, trunc, &PatchOptions::new()).is_err());
    // old_start 0 with a non-zero old_count is not a real position.
    let zero = "--- a/b.txt\n+++ b/b.txt\n@@ -0,1 +1,1 @@\n-one\n+ONE\n";
    assert!(apply_patch(&root, zero, &PatchOptions::new()).is_err());
    // Overlapping hunks: second hunk re-edits the first hunk's output.
    let overlap = "\
--- a/b.txt
+++ b/b.txt
@@ -1,1 +1,1 @@
-one
+ONE
@@ -1,1 +1,1 @@
-ONE
+UNO
";
    assert!(apply_patch(&root, overlap, &PatchOptions::new()).is_err());
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "one\ntwo\nthree\n");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_pure_rename_copy_and_empty_file() {
    let root = tmpdir("renamecopy");
    fs::write(root.join("old.txt"), "keep me\n").unwrap();
    let rename = "\
diff --git a/old.txt b/new.txt
similarity index 100%
rename from old.txt
rename to new.txt
";
    let applied = apply_patch(&root, rename, &PatchOptions::new()).unwrap();
    assert!(!root.join("old.txt").exists());
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "keep me\n");
    applied.rollback(&root).unwrap();
    assert_eq!(fs::read_to_string(root.join("old.txt")).unwrap(), "keep me\n");
    assert!(!root.join("new.txt").exists());
    // Copy keeps the source.
    let copy = "\
diff --git a/old.txt b/copy.txt
similarity index 100%
copy from old.txt
copy to copy.txt
";
    apply_patch(&root, copy, &PatchOptions::new()).unwrap();
    assert!(root.join("old.txt").exists());
    assert_eq!(fs::read_to_string(root.join("copy.txt")).unwrap(), "keep me\n");
    // Git empty-file creation has no ---/+++ and no hunks.
    let empty = "\
diff --git a/empty.txt b/empty.txt
new file mode 100644
index 0000000..e69de29
";
    apply_patch(&root, empty, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("empty.txt")).unwrap(), b"");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_no_newline_marker_mode_applies_and_binary_fails_closed() {
    let root = tmpdir("nonewline");
    // Creation whose last line has no trailing newline.
    let create = "--- /dev/null\n+++ b/x.txt\n@@ -0,0 +1 @@\n+abc\n\\ No newline at end of file\n";
    apply_patch(&root, create, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("x.txt")).unwrap(), b"abc");
    // Gaining a trailing newline.
    let gain = "--- a/x.txt\n+++ b/x.txt\n@@ -1 +1 @@\n-abc\n\\ No newline at end of file\n+abc\n";
    apply_patch(&root, gain, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("x.txt")).unwrap(), b"abc\n");
    // Losing it again.
    let lose = "--- a/x.txt\n+++ b/x.txt\n@@ -1 +1 @@\n-abc\n+abc\n\\ No newline at end of file\n";
    apply_patch(&root, lose, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("x.txt")).unwrap(), b"abc");
    // A mode-only entry applies the chmod (a no-op on Windows,
    // never an error) and leaves the content byte-identical;
    // rollback restores the prior mode.
    let mode = "\
diff --git a/x.txt b/x.txt
old mode 100644
new mode 100755
";
    let applied = apply_patch(&root, mode, &PatchOptions::new()).unwrap();
    assert_eq!(applied.changed, vec!["x.txt".to_string()]);
    assert_eq!(fs::read(root.join("x.txt")).unwrap(), b"abc");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = fs::metadata(root.join("x.txt")).unwrap().permissions().mode() & 0o777;
        assert_eq!(m, 0o755, "mode-only change not applied: {m:o}");
    }
    applied.rollback(&root).unwrap();
    assert_eq!(fs::read(root.join("x.txt")).unwrap(), b"abc");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = fs::metadata(root.join("x.txt")).unwrap().permissions().mode() & 0o777;
        assert_ne!(m, 0o755, "rollback did not restore prior mode: {m:o}");
    }
    // Binary entries still fail closed with an explicit error and
    // must not touch the file.
    let binary = "\
diff --git a/x.txt b/x.txt
index 1234567..89abcde 100644
Binary files a/x.txt and b/x.txt differ
";
    let err = apply_patch(&root, binary, &PatchOptions::new()).unwrap_err();
    assert!(err.to_string().contains("binary"), "{err}");
    assert_eq!(fs::read(root.join("x.txt")).unwrap(), b"abc");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn patch_mode_creation_rename_mode_only_and_rollback() {
    let root = tmpdir("modes");
    #[cfg(unix)]
    let mode_of = |rel: &str| -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(root.join(rel)).unwrap().permissions().mode() & 0o777
    };
    #[cfg(unix)]
    let set_mode_of = |rel: &str, m: u32| {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.join(rel), fs::Permissions::from_mode(m)).unwrap();
    };

    // The parser records the exact git modes, not just a flag.
    let parsed = parse_unified_diff(
        "diff --git a/x.sh b/x.sh\nold mode 100644\nnew mode 100755\n").unwrap();
    assert!(parsed[0].mode_change && parsed[0].executable);
    assert_eq!(parsed[0].old_mode, Some(0o100644));
    assert_eq!(parsed[0].new_mode, Some(0o100755));

    // Creation: 100755 makes an executable script, 100644 is
    // applied exactly (not left to the umask), empty files too.
    let create = "diff --git a/run.sh b/run.sh\nnew file mode 100755\n\
                  --- /dev/null\n+++ b/run.sh\n@@ -0,0 +1 @@\n+echo hi\n";
    let applied = apply_patch(&root, create, &PatchOptions::new()).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("run.sh"), 0o755);
    applied.rollback(&root).unwrap();
    assert!(!root.join("run.sh").exists());
    apply_patch(&root, create, &PatchOptions::new()).unwrap();
    let plain = "diff --git a/plain.txt b/plain.txt\nnew file mode 100644\n\
                 --- /dev/null\n+++ b/plain.txt\n@@ -0,0 +1 @@\n+hi\n";
    apply_patch(&root, plain, &PatchOptions::new()).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("plain.txt"), 0o644);
    let empty_exec = "diff --git a/empty.sh b/empty.sh\nnew file mode 100755\n\
                      index 0000000..e69de29\n";
    apply_patch(&root, empty_exec, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("empty.sh")).unwrap(), b"");
    #[cfg(unix)]
    assert_eq!(mode_of("empty.sh"), 0o755);

    // Mode-only: upgrade then downgrade, content untouched, and
    // rollback restores the exact prior mode (0o600 here), not
    // merely the mode named in the header.
    fs::write(root.join("tool.sh"), "echo tool\n").unwrap();
    #[cfg(unix)]
    set_mode_of("tool.sh", 0o600);
    let upgrade = "diff --git a/tool.sh b/tool.sh\nold mode 100644\nnew mode 100755\n";
    let applied = apply_patch(&root, upgrade, &PatchOptions::new()).unwrap();
    assert_eq!(applied.changed, vec!["tool.sh".to_string()]);
    assert_eq!(fs::read_to_string(root.join("tool.sh")).unwrap(), "echo tool\n");
    #[cfg(unix)]
    assert_eq!(mode_of("tool.sh"), 0o755);
    applied.rollback(&root).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("tool.sh"), 0o600);
    apply_patch(&root, upgrade, &PatchOptions::new()).unwrap();
    let downgrade = "diff --git a/tool.sh b/tool.sh\nold mode 100755\nnew mode 100644\n";
    let applied = apply_patch(&root, downgrade, &PatchOptions::new()).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("tool.sh"), 0o644);
    applied.rollback(&root).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("tool.sh"), 0o755);

    // Dry run reports the change but must not chmod.
    let mut dry = PatchOptions::new();
    dry.dry_run = true;
    let dry_mode = "diff --git a/plain.txt b/plain.txt\nold mode 100644\nnew mode 100755\n";
    let applied = apply_patch(&root, dry_mode, &dry).unwrap();
    assert_eq!(applied.changed, vec!["plain.txt".to_string()]);
    #[cfg(unix)]
    assert_eq!(mode_of("plain.txt"), 0o644);
    applied.rollback(&root).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("plain.txt"), 0o644);

    // Mode-only on non-UTF-8 content: no read/rewrite, bytes and
    // rollback mode are exact.
    fs::write(root.join("blob.bin"), [0xff, 0x00, 0xfe]).unwrap();
    #[cfg(unix)]
    set_mode_of("blob.bin", 0o644);
    let blob_mode = "diff --git a/blob.bin b/blob.bin\nold mode 100644\nnew mode 100755\n";
    let applied = apply_patch(&root, blob_mode, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read(root.join("blob.bin")).unwrap(), [0xff, 0x00, 0xfe]);
    #[cfg(unix)]
    assert_eq!(mode_of("blob.bin"), 0o755);
    applied.rollback(&root).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("blob.bin"), 0o644);

    // Mode pair combined with a content hunk: both apply, and
    // rollback restores content and mode together.
    fs::write(root.join("edit.sh"), "echo old\n").unwrap();
    #[cfg(unix)]
    set_mode_of("edit.sh", 0o644);
    let edit = "\
diff --git a/edit.sh b/edit.sh
old mode 100644
new mode 100755
--- a/edit.sh
+++ b/edit.sh
@@ -1 +1 @@
-echo old
+echo new
";
    let applied = apply_patch(&root, edit, &PatchOptions::new()).unwrap();
    assert_eq!(fs::read_to_string(root.join("edit.sh")).unwrap(), "echo new\n");
    #[cfg(unix)]
    assert_eq!(mode_of("edit.sh"), 0o755);
    applied.rollback(&root).unwrap();
    assert_eq!(fs::read_to_string(root.join("edit.sh")).unwrap(), "echo old\n");
    #[cfg(unix)]
    assert_eq!(mode_of("edit.sh"), 0o644);

    // Rename with a mode pair: the explicit new mode wins over
    // the source mode, in both directions; rollback restores the
    // original path with its original mode.
    fs::write(root.join("a.sh"), "echo a\n").unwrap();
    #[cfg(unix)]
    set_mode_of("a.sh", 0o644);
    let rename_up = "\
diff --git a/a.sh b/b.sh
old mode 100644
new mode 100755
similarity index 100%
rename from a.sh
rename to b.sh
";
    let applied = apply_patch(&root, rename_up, &PatchOptions::new()).unwrap();
    assert!(!root.join("a.sh").exists());
    #[cfg(unix)]
    assert_eq!(mode_of("b.sh"), 0o755);
    applied.rollback(&root).unwrap();
    assert!(!root.join("b.sh").exists());
    #[cfg(unix)]
    assert_eq!(mode_of("a.sh"), 0o644);
    #[cfg(unix)]
    set_mode_of("a.sh", 0o755);
    let rename_down = "\
diff --git a/a.sh b/b.sh
old mode 100755
new mode 100644
similarity index 100%
rename from a.sh
rename to b.sh
";
    let applied = apply_patch(&root, rename_down, &PatchOptions::new()).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("b.sh"), 0o644);
    applied.rollback(&root).unwrap();
    #[cfg(unix)]
    assert_eq!(mode_of("a.sh"), 0o755);

    // Copy with a mode pair: copy gets the new mode, source and
    // its mode stay, rollback removes only the copy.
    fs::write(root.join("src.txt"), "echo src\n").unwrap();
    #[cfg(unix)]
    set_mode_of("src.txt", 0o644);
    let copy = "\
diff --git a/src.txt b/dst.sh
old mode 100644
new mode 100755
similarity index 100%
copy from src.txt
copy to dst.sh
";
    let applied = apply_patch(&root, copy, &PatchOptions::new()).unwrap();
    #[cfg(unix)]
    {
        assert_eq!(mode_of("dst.sh"), 0o755);
        assert_eq!(mode_of("src.txt"), 0o644);
    }
    applied.rollback(&root).unwrap();
    assert!(!root.join("dst.sh").exists());
    assert!(root.join("src.txt").exists());

    // Unsupported, incomplete and malformed modes fail closed
    // with explicit errors and touch nothing; so do binary
    // entries and mode changes on missing/non-file targets.
    #[cfg(unix)]
    set_mode_of("plain.txt", 0o644);
    for (diff, needle) in [
        ("diff --git a/plain.txt b/plain.txt\nold mode 100644\nnew mode 120000\n",
         "unsupported git mode"),
        ("diff --git a/link b/link\nnew file mode 120000\n--- /dev/null\n+++ b/link\n@@ -0,0 +1 @@\n+plain.txt\n",
         "unsupported git mode"),
        ("diff --git a/plain.txt b/plain.txt\nnew mode 100755\n",
         "incomplete mode change"),
        ("diff --git a/plain.txt b/plain.txt\nold mode 100644\n",
         "incomplete mode change"),
        ("diff --git a/plain.txt b/plain.txt\nold mode 100644\nnew mode abc\n",
         "malformed git mode"),
        ("diff --git a/plain.txt b/plain.txt\nindex 1234567..89abcde 100644\nGIT binary patch\nliteral 3\nKcmZQzU|?*v\n",
         "binary"),
    ] {
        let err = apply_patch(&root, diff, &PatchOptions::new()).unwrap_err();
        assert!(err.to_string().contains(needle), "{needle}: {err}");
    }
    assert!(!root.join("link").exists());
    #[cfg(unix)]
    assert_eq!(mode_of("plain.txt"), 0o644);
    let missing = "diff --git a/nope.sh b/nope.sh\nold mode 100644\nnew mode 100755\n";
    assert!(apply_patch(&root, missing, &PatchOptions::new()).is_err());
    fs::create_dir_all(root.join("subdir")).unwrap();
    let dir_mode = "diff --git a/subdir b/subdir\nold mode 100644\nnew mode 100755\n";
    assert!(apply_patch(&root, dir_mode, &PatchOptions::new()).is_err());

    // All-or-nothing: a mode-only entry paired with a failing
    // content entry leaves the mode unchanged.
    fs::write(root.join("keep.txt"), "keep\n").unwrap();
    #[cfg(unix)]
    set_mode_of("keep.txt", 0o644);
    fs::write(root.join("other.txt"), "one\n").unwrap();
    let multi = "\
diff --git a/keep.txt b/keep.txt
old mode 100644
new mode 100755
diff --git a/other.txt b/other.txt
--- a/other.txt
+++ b/other.txt
@@ -1 +1 @@
-nope
+yep
";
    assert!(apply_patch(&root, multi, &PatchOptions::new()).is_err());
    #[cfg(unix)]
    assert_eq!(mode_of("keep.txt"), 0o644);
    assert_eq!(fs::read_to_string(root.join("other.txt")).unwrap(), "one\n");

    // All-or-nothing mid-write: the chmod lands first, then the
    // creation under a regular file fails, so rollback must undo
    // the already-applied mode change.
    fs::write(root.join("blocker"), "x\n").unwrap();
    let multi2 = "\
diff --git a/keep.txt b/keep.txt
old mode 100644
new mode 100755
diff --git a/blocker/inner.txt b/blocker/inner.txt
new file mode 100644
--- /dev/null
+++ b/blocker/inner.txt
@@ -0,0 +1 @@
+inner
";
    assert!(apply_patch(&root, multi2, &PatchOptions::new()).is_err());
    #[cfg(unix)]
    assert_eq!(mode_of("keep.txt"), 0o644);
    assert_eq!(fs::read_to_string(root.join("blocker")).unwrap(), "x\n");
    let _ = fs::remove_dir_all(&root);
}

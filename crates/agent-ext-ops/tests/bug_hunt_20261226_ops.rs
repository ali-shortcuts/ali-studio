use agent_ext_ops::{eval_score::*, inventory::*, sandbox_policy::*, secret_scan::*, trajectory::*};

#[test]
fn licence_empty_or_dangling_is_not_permissive() {
    assert_eq!(classify_licence(""), LicenceClass::Unknown);
    assert_eq!(classify_licence("GPL-3.0-only OR"), LicenceClass::Unknown);
    assert_eq!(classify_licence("OR MIT"), LicenceClass::Unknown);
    assert_eq!(classify_licence("MIT AND"), LicenceClass::Unknown);
}

#[test]
fn trajectory_hash_separator_forgery_and_name_secret() {
    // Moving the '|' boundary between kind and name must break the chain.
    let mut r = Recorder::new();
    r.record("a|b", "c", "payload");
    let mut steps = r.steps().to_vec();
    steps[0].kind = "a".into();
    steps[0].name = "b|c".into();
    assert!(verify_chain(&steps).is_err(), "boundary move kept hash valid");
    // A secret in kind/name is stored verbatim today.
    let fake = format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let mut r2 = Recorder::new();
    r2.record("tool_call", &fake, "x");
    assert!(!r2.steps()[0].name.contains("A1b2C3"), "{}", r2.steps()[0].name);
    assert!(verify_chain(r2.steps()).is_ok());
}

#[test]
fn sandbox_empty_control_and_windows_dot_segments() {
    let p = Policy { read_roots: vec![".".into()], write_roots: vec!["out".into()],
        ask_on_write: false, ..Default::default() };
    assert_eq!(check(&p, &Action::ReadFile { path: "".into() }).decision, Decision::Deny);
    assert_eq!(check(&p, &Action::ReadFile { path: "   ".into() }).decision, Decision::Deny);
    assert_eq!(check(&p, &Action::WriteFile { path: "".into() }).decision, Decision::Deny);
    assert_eq!(check(&p, &Action::ReadFile { path: "src/\u{0}evil".into() }).decision, Decision::Deny);
    // Windows strips trailing dots/spaces per segment: ".. " climbs.
    let drive = Policy { read_roots: vec!["C:\\work".into()], ..Default::default() };
    assert_eq!(check(&drive, &Action::ReadFile { path: "C:\\work\\.. \\secret".into() }).decision, Decision::Deny);
    assert_eq!(check(&drive, &Action::ReadFile { path: "C:\\work\\...\\secret".into() }).decision, Decision::Deny);
    assert_eq!(check(&drive, &Action::ReadFile { path: "C:\\work\\a.txt".into() }).decision, Decision::Allow);
    // Credential-file env vars.
    for name in ["KUBECONFIG", "NETRC", "PGPASSFILE", "GIT_ASKPASS", "SSH_ASKPASS"] {
        assert_eq!(check(&p, &Action::EnvRead { name: name.into() }).decision, Decision::Deny, "{name}");
    }
    // Repeated executable extension must not dodge the deny list.
    assert_eq!(check(&p, &Action::RunCommand { argv: vec!["rm.exe.exe".into()] }).decision, Decision::Deny);
}

#[test]
fn secret_prefix_charset_and_quoted_passphrase() {
    // Punctuation runs are not credentials of these shapes.
    for text in [
        format!("ghp_{}", ".".repeat(36)),
        format!("sk-{}", "/".repeat(30)),
        format!("AIza{}", ".".repeat(35)),
        format!("xoxb-{}", ".".repeat(20)),
    ] {
        assert!(scan_text(&text, &ScanConfig::default()).is_empty(), "{text}");
    }
    // Quoted passphrase with spaces in an assignment is still a secret,
    // and redaction must mask the whole quoted value.
    let line = "password = \"correct horse battery staple 42\"";
    let f = scan_text(line, &ScanConfig::default());
    assert_eq!(f.len(), 1, "{f:?}");
    let out = redact_payload(line);
    assert!(!out.contains("horse"), "{out}");
    assert!(!out.contains("staple"), "{out}");
}

#[test]
fn eval_aggregate_and_axis_names() {
    // Duplicate / blank axis names make reports ambiguous.
    let dup = vec![Axis { name: "a".into(), weight: 1.0, score: 1.0 },
                   Axis { name: "a".into(), weight: 1.0, score: 0.0 }];
    assert!(score(dup, &Gates::default(), 0.5).is_err());
    let blank = vec![Axis { name: "  ".into(), weight: 1.0, score: 1.0 }];
    assert!(score(blank, &Gates::default(), 0.5).is_err());
    // Hand-built/deserialised results: aggregate must stay finite and in range.
    let mut bad = score(default_axes(1.0, 1.0, 1.0, 1.0, 1.0), &Gates::default(), 0.6).unwrap();
    bad.terminal_reward = f64::NAN;
    let mut huge = bad.clone();
    huge.terminal_reward = 1e308;
    let a = aggregate(&[bad, huge.clone(), huge]);
    assert!(a.mean.is_finite() && (0.0..=1.0).contains(&a.mean), "{a:?}");
    assert!(a.median.is_finite() && (0.0..=1.0).contains(&a.median), "{a:?}");
}

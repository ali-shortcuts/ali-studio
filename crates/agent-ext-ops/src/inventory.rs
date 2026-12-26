//! Dependency inventory: parse common manifests (Cargo.toml subset,
//! package.json, requirements.txt, go.mod), classify licences, emit
//! CycloneDX-1.6-shaped and SPDX-2.3-shaped JSON subsets.
//! Concept after Trivy/Syft (Apache-2.0) SBOM generation; no code copied.
//! No vulnerability database, no network — inventory only, honestly labelled.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LicenceClass { Permissive, WeakCopyleft, StrongCopyleft, Unknown }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Component {
    pub name: String,
    pub version: String,
    pub ecosystem: String, // cargo | npm | pypi | go
    pub licence: Option<String>,
    pub licence_class: LicenceClass,
    pub purl: String,
}

fn licence_rank(c: LicenceClass) -> u8 {
    match c { LicenceClass::Permissive => 0, LicenceClass::Unknown => 1,
              LicenceClass::WeakCopyleft => 2, LicenceClass::StrongCopyleft => 3 }
}

/// Classify one licence id (no AND/OR), token-aware so e.g. a random
/// string merely containing "MIT" is not permissive.
fn classify_one(id: &str) -> LicenceClass {
    let e = id.trim().trim_matches(['(', ')']).to_ascii_uppercase();
    // WITH exception does not change the base licence's class.
    let e = e.split(" WITH ").next().unwrap_or("").trim();
    if e.starts_with("AGPL") || e.starts_with("SSPL") || e.starts_with("EUPL") {
        return LicenceClass::StrongCopyleft;
    }
    if e.starts_with("LGPL") || e.starts_with("MPL") || e.starts_with("EPL")
        || e.starts_with("CDDL") || e.starts_with("CPL") {
        return LicenceClass::WeakCopyleft;
    }
    if e.starts_with("GPL") { return LicenceClass::StrongCopyleft; }
    if ["MIT", "APACHE", "BSD", "ISC", "ZLIB", "UNLICENSE", "CC0", "0BSD",
        "BSL", "PYTHON", "POSTGRESQL", "WTFPL", "BLUEOAK"]
        .iter().any(|k| e == *k || e.starts_with(&format!("{k}-")) || e.starts_with(&format!("{k} ")))
    {
        return LicenceClass::Permissive;
    }
    LicenceClass::Unknown
}

/// SPDX expression: `A OR B` lets the licensee pick the least
/// restrictive branch; `A AND B` applies both, so the most
/// restrictive part wins. (Parentheses are flattened, which is
/// conservative for mixed expressions.)
pub fn classify_licence(expr: &str) -> LicenceClass {
    let upper = expr.to_ascii_uppercase();
    // A malformed expression (empty, dangling/doubled operator) is
    // Unknown, never permissive: "GPL-3.0-only OR" must not read as
    // a free choice, and "" is not a licence at all.
    let tokens: Vec<&str> = upper.split_whitespace()
        .map(|t| t.trim_matches(['(', ')'])).filter(|t| !t.is_empty()).collect();
    let is_op = |t: &str| matches!(t, "OR" | "AND");
    if tokens.is_empty() || is_op(tokens[0]) || is_op(tokens[tokens.len() - 1])
        || tokens.windows(2).any(|w| is_op(w[0]) && is_op(w[1])) {
        return LicenceClass::Unknown;
    }
    let mut best: Option<LicenceClass> = None;
    for branch in upper.split(" OR ") {
        let mut worst = LicenceClass::Permissive;
        for part in branch.split(" AND ") {
            let c = classify_one(part);
            if licence_rank(c) > licence_rank(worst) { worst = c; }
        }
        if best.map_or(true, |b| licence_rank(worst) < licence_rank(b)) { best = Some(worst); }
    }
    best.unwrap_or(LicenceClass::Unknown)
}

fn comp(name: &str, version: &str, eco: &str, licence: Option<String>) -> Component {
    let licence_class = licence.as_deref().map(classify_licence).unwrap_or(LicenceClass::Unknown);
    // purl rules: npm scope "@" is percent-encoded, PyPI names are
    // normalised (lowercase, -_. runs -> -), empty version omits "@".
    let purl_name = match eco {
        "npm" => name.replacen('@', "%40", 1),
        "pypi" => {
            let mut s = String::new(); let mut dash = false;
            for ch in name.chars() {
                if matches!(ch, '-' | '_' | '.') { if !dash { s.push('-'); } dash = true; }
                else { s.push(ch.to_ascii_lowercase()); dash = false; }
            }
            s
        }
        _ => name.to_string(),
    };
    let purl = if version.is_empty() { format!("pkg:{eco}/{purl_name}") }
               else { format!("pkg:{eco}/{purl_name}@{version}") };
    Component { name: name.into(), version: version.into(), ecosystem: eco.into(),
        purl, licence, licence_class }
}

/// Cargo.toml subset: entries under [dependencies]/[dev-dependencies]/
/// [build-dependencies] (incl. target-specific tables and the
/// [dependencies.<name>] sub-table form), `name = "1.2"`,
/// `name = { version = "1.2", ... }` (possibly multi-line).
/// Path/git-only deps have no version and are skipped rather than
/// reporting their path/URL as a version.
pub fn parse_cargo_toml(text: &str) -> Vec<Component> {
    // Join multi-line inline tables / arrays first.
    let mut logical: Vec<String> = Vec::new();
    for raw in text.lines() {
        match logical.last_mut() {
            Some(prev) if bracket_depth(prev) > 0 && !prev.trim_start().starts_with('[') => {
                prev.push(' '); prev.push_str(raw.trim());
            }
            _ => logical.push(raw.to_string()),
        }
    }
    let mut out = Vec::new();
    // None = not a deps table; Some(None) = deps table;
    // Some(Some(name)) = [dependencies.<name>] sub-table.
    let mut section: Option<Option<String>> = None;
    let mut pending: Option<(String, Option<String>)> = None; // sub-table name, version
    let flush = |pending: &mut Option<(String, Option<String>)>, out: &mut Vec<Component>| {
        if let Some((name, Some(version))) = pending.take() {
            if !version.is_empty() { out.push(comp(&name, &version, "cargo", None)); }
        }
    };
    for raw in &logical {
        let line = raw.trim();
        if line.starts_with('[') {
            flush(&mut pending, &mut out);
            section = cargo_deps_section(line);
            if let Some(Some(name)) = &section { pending = Some((name.clone(), None)); }
            continue;
        }
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some((name, rest)) = line.split_once('=') else { continue };
        let name = name.trim().trim_matches(['"', '\'']);
        let rest = rest.trim();
        match &section {
            None => {}
            Some(Some(_)) => {
                // Inside [dependencies.<name>]: only its keys.
                if let Some((n, version)) = &mut pending {
                    if name == "version" { *version = first_quoted(rest); }
                    if name == "package" {
                        if let Some(pkg) = first_quoted(rest) { *n = pkg; }
                    }
                }
            }
            Some(None) => {
                if rest.starts_with('{') {
                    // Inline table: version only from the version key;
                    // a path/git value is never a version. Renamed
                    // deps report the real package name.
                    if let Some(version) = extract_quoted_after(rest, "version") {
                        let real = extract_quoted_after(rest, "package")
                            .unwrap_or_else(|| name.to_string());
                        if !real.is_empty() && !version.is_empty() {
                            out.push(comp(&real, &version, "cargo", None));
                        }
                    }
                } else if let Some(version) = first_quoted(rest) {
                    if !name.is_empty() && !version.is_empty() {
                        out.push(comp(name, &version, "cargo", None));
                    }
                }
            }
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// Net {}/[] depth outside quoted strings (for joining lines).
fn bracket_depth(s: &str) -> i32 {
    let mut depth = 0i32; let mut quote: Option<char> = None;
    for ch in s.chars() {
        match quote {
            Some(q) => if ch == q { quote = None; },
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '{' | '[' => depth += 1,
                '}' | ']' => depth -= 1,
                '#' => break,
                _ => {}
            },
        }
    }
    depth
}

/// Classify a TOML table header: deps table, deps sub-table, or other.
fn cargo_deps_section(header: &str) -> Option<Option<String>> {
    let inner = header.trim().trim_start_matches('[').trim_end_matches(']');
    // Strip a trailing comment outside quotes (approx: after ']').
    let inner = inner.split(']').next().unwrap_or(inner).trim();
    // Split on '.' outside quotes: [target.'cfg(x)'.dependencies]
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new(); let mut quote: Option<char> = None;
    for ch in inner.chars() {
        match quote {
            Some(q) => { if ch == q { quote = None; } else { cur.push(ch); } }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '.' => { parts.push(cur.trim().to_string()); cur = String::new(); }
                _ => cur.push(ch),
            },
        }
    }
    parts.push(cur.trim().to_string());
    let is_deps = |s: &str| matches!(s, "dependencies" | "dev-dependencies" | "build-dependencies");
    match parts.last().map(String::as_str) {
        Some(last) if is_deps(last) => Some(None),
        _ if parts.len() >= 2 && is_deps(&parts[parts.len() - 2]) => {
            Some(Some(parts[parts.len() - 1].clone()))
        }
        _ => None,
    }
}
fn first_quoted(s: &str) -> Option<String> {
    let start = s.find(['"', '\''])?;
    let q = s[start..].chars().next()?;
    let rest = &s[start + q.len_utf8()..];
    let b = rest.find(q)?;
    Some(rest[..b].to_string())
}
/// Quoted value of `key = "..."` where key is a whole TOML key
/// (preceded by start/{/,/whitespace, followed by optional space + =),
/// so e.g. `myversion =` or a feature named "version" cannot match.
fn extract_quoted_after(s: &str, key: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut from = 0;
    while let Some(rel) = s[from..].find(key) {
        let p = from + rel;
        let before_ok = p == 0 || matches!(bytes[p - 1], b'{' | b',' | b' ' | b'\t');
        let after = s[p + key.len()..].trim_start();
        if before_ok && after.starts_with('=') {
            return first_quoted(after);
        }
        from = p + key.len();
    }
    None
}

pub fn parse_package_json(text: &str) -> Result<Vec<Component>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let mut out: Vec<Component> = Vec::new();
    for section in ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"] {
        if let Some(obj) = v.get(section).and_then(|x| x.as_object()) {
            for (name, ver) in obj {
                // Non-string specs are not versions; skip, don't
                // invent an empty-version component.
                let Some(spec) = ver.as_str() else { continue };
                let version = npm_version(spec);
                if out.iter().any(|c| c.name == *name && c.version == version) { continue; }
                out.push(comp(name, &version, "npm", None));
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// First concrete version in an npm range (">=1.2.3 <2" -> "1.2.3",
/// "^1.0.0" -> "1.0.0"); non-registry specs (file:, git+, workspace:,
/// "*", "latest") are kept verbatim so they are not mistaken for one.
fn npm_version(spec: &str) -> String {
    let spec = spec.trim();
    let first = spec.split(['|', ' ']).next().unwrap_or("").trim();
    let cleaned = first.trim_start_matches(['^', '~', '>', '<', '=', 'v', ' ']);
    if cleaned.chars().next().map_or(false, |c| c.is_ascii_digit()) {
        cleaned.to_string()
    } else {
        spec.to_string()
    }
}

pub fn parse_requirements_txt(text: &str) -> Vec<Component> {
    // Join backslash continuations (e.g. --hash lines) first.
    let mut logical: Vec<String> = Vec::new();
    for raw in text.lines() {
        match logical.last_mut() {
            Some(prev) if prev.trim_end().ends_with('\\') => {
                let p = prev.trim_end().trim_end_matches('\\').to_string();
                *prev = format!("{p} {}", raw.trim());
            }
            _ => logical.push(raw.to_string()),
        }
    }
    let mut out = Vec::new();
    for raw in &logical {
        let mut line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') { continue; }
        // Environment marker and inline comment are not part of the spec.
        if let Some((head, _)) = line.split_once(';') { line = head.trim(); }
        if let Some(pos) = line.find(" #") { line = line[..pos].trim(); }
        // Direct reference: name @ url
        let (name_part, version) = if let Some((n, url)) = line.split_once(" @ ") {
            (n.trim(), url.trim().to_string())
        } else {
            // First version operator wins; bare names stay listed
            // with an empty version instead of vanishing.
            let ops = ["===", "==", ">=", "<=", "~=", "!=", ">", "<"];
            let found = ops.iter().filter_map(|op| line.find(op).map(|p| (p, *op)))
                .min_by_key(|(p, _)| *p);
            match found {
                Some((p, op)) => {
                    let ver = line[p + op.len()..].trim()
                        .split(',').next().unwrap_or("").trim()
                        .trim_end_matches(".*").to_string();
                    (line[..p].trim(), ver)
                }
                None => (line, String::new()),
            }
        };
        // Strip extras: requests[security] -> requests. PyPI names
        // are case-insensitive; report the normalised form.
        let name = name_part.split('[').next().unwrap_or("").trim().to_ascii_lowercase();
        if !name.is_empty() { out.push(comp(&name, &version, "pypi", None)); }
    }
    out
}

pub fn parse_go_mod(text: &str) -> Vec<Component> {
    let mut out = Vec::new(); let mut in_require = false; let mut in_other = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") { continue; }
        if in_require || in_other {
            if line.starts_with(')') { in_require = false; in_other = false; continue; }
            if in_other { continue; }
            push_go(&mut out, line);
            continue;
        }
        let mut words = line.split_whitespace();
        match words.next() {
            Some("require") => {
                let rest = line["require".len()..].trim();
                if rest.starts_with('(') { in_require = true; }
                else { push_go(&mut out, rest); }
            }
            // replace/exclude/retract blocks list modules that are
            // NOT requirements; never report them as dependencies.
            Some("replace" | "exclude" | "retract") => {
                if line.contains('(') { in_other = true; }
            }
            _ => {}
        }
    }
    out
}
fn push_go(out: &mut Vec<Component>, body: &str) {
    let mut parts = body.split_whitespace();
    if let (Some(name), Some(ver)) = (parts.next(), parts.next()) {
        if !name.starts_with("//") {
            out.push(comp(name, ver.trim_start_matches('v'), "go", None));
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct InventorySummary { pub total: usize, pub permissive: usize, pub weak_copyleft: usize, pub strong_copyleft: usize, pub unknown: usize }
pub fn summarize(cs: &[Component]) -> InventorySummary {
    let mut s = InventorySummary { total: cs.len(), ..Default::default() };
    for c in cs { match c.licence_class {
        LicenceClass::Permissive => s.permissive += 1,
        LicenceClass::WeakCopyleft => s.weak_copyleft += 1,
        LicenceClass::StrongCopyleft => s.strong_copyleft += 1,
        LicenceClass::Unknown => s.unknown += 1,
    } }
    s
}

/// Flag components whose licence class is not in `allowed` (policy gate,
/// concept after Trivy licence classification; classification here is ours).
pub fn licence_violations<'a>(cs: &'a [Component], allowed: &[LicenceClass]) -> Vec<&'a Component> {
    cs.iter().filter(|c| !allowed.contains(&c.licence_class)).collect()
}

/// Components de-duplicated by purl (duplicate bom-refs are invalid).
fn deduped(cs: &[Component]) -> Vec<&Component> {
    let mut seen = std::collections::HashSet::new();
    cs.iter().filter(|c| seen.insert(c.purl.as_str())).collect()
}

/// CycloneDX 1.6-shaped subset (bomFormat/specVersion/components/purl).
pub fn to_cyclonedx_subset(cs: &[Component], subject: &str) -> serde_json::Value {
    serde_json::json!({ "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": { "component": { "type": "application", "name": subject },
                      "tools": [{ "vendor": "agent-ext-ops", "name": "inventory", "version": "0.1" }] },
        "components": deduped(cs).iter().map(|c| {
            let mut obj = serde_json::json!({
                "type": "library", "bom-ref": c.purl, "name": c.name, "version": c.version, "purl": c.purl
            });
            // Omit "licenses" entirely when unknown; an empty array
            // is not a valid licence choice.
            if let Some(l) = &c.licence {
                obj["licenses"] = serde_json::json!([{ "expression": l }]);
            }
            obj
        }).collect::<Vec<_>>() })
}

/// SPDX 2.3-shaped subset (packages + DESCRIBES relationship).
pub fn to_spdx_subset(cs: &[Component], subject: &str) -> serde_json::Value {
    let cs = deduped(cs);
    // Namespace must be a valid URI: keep only unreserved characters.
    let ns_subject: String = subject.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~') { c } else { '-' })
        .collect();
    let relationships = if cs.is_empty() { Vec::new() } else {
        vec![serde_json::json!({ "spdxElementId": "SPDXRef-DOCUMENT",
            "relationshipType": "DESCRIBES", "relatedSpdxElement": "SPDXRef-Package-0" })]
    };
    serde_json::json!({ "spdxVersion": "SPDX-2.3", "dataLicense": "CC0-1.0",
        "SPDXID": "SPDXRef-DOCUMENT", "name": subject,
        "documentNamespace": format!("https://example.invalid/spdx/{ns_subject}"),
        "creationInfo": { "created": "1970-01-01T00:00:00Z", "creators": ["Tool: agent-ext-ops-0.1"] },
        "packages": cs.iter().enumerate().map(|(i, c)| serde_json::json!({
            "SPDXID": format!("SPDXRef-Package-{i}"), "name": c.name, "versionInfo": c.version,
            "licenseConcluded": c.licence.clone().unwrap_or_else(|| "NOASSERTION".into()),
            "externalRefs": [{ "referenceCategory": "PACKAGE-MANAGER", "referenceType": "purl", "referenceLocator": c.purl }]
        })).collect::<Vec<_>>(),
        "relationships": relationships })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn cargo_parse() {
        let cs = parse_cargo_toml("[package]\nname=\"x\"\n[dependencies]\nserde = { version = \"1\", features=[\"derive\"] }\nanyhow = \"1.0\"\n[dev-dependencies]\nproptest = \"1\"\n");
        assert_eq!(cs.len(), 3); assert_eq!(cs[0].purl, "pkg:cargo/serde@1");
    }
    #[test] fn npm_pypi_go_parse() {
        assert_eq!(parse_package_json(r#"{"dependencies":{"left-pad":"^1.3.0"}}"#).unwrap()[0].version, "1.3.0");
        assert_eq!(parse_requirements_txt("requests==2.32.0\n# c\nflask>=3.0\n").len(), 2);
        let go = parse_go_mod("module x\nrequire github.com/a/b v1.2.3\nrequire (\n github.com/c/d v0.1.0 // indirect\n)\n");
        assert_eq!(go.len(), 2); assert_eq!(go[0].version, "1.2.3");
    }
    #[test] fn licence_classes_and_gate() {
        assert_eq!(classify_licence("MIT OR Apache-2.0"), LicenceClass::Permissive);
        assert_eq!(classify_licence("LGPL-2.1"), LicenceClass::WeakCopyleft);
        assert_eq!(classify_licence("AGPL-3.0"), LicenceClass::StrongCopyleft);
        assert_eq!(classify_licence("Proprietary"), LicenceClass::Unknown);
        let cs = vec![comp("a", "1", "cargo", Some("MIT".into())), comp("b", "1", "cargo", Some("GPL-3.0".into()))];
        assert_eq!(licence_violations(&cs, &[LicenceClass::Permissive]).len(), 1);
        assert_eq!(summarize(&cs).strong_copyleft, 1);
    }
    #[test] fn cargo_path_subtable_and_multiline() {
        // Path/git deps have no version: the path must not become one.
        // [dependencies.serde] is one dep named serde, not a dep
        // literally named "version". Multiline inline tables and
        // single-quoted strings are valid TOML.
        let cs = parse_cargo_toml(
            "[dependencies]\nlocal = { path = \"../local\" }\n\
             renamed = { package = \"real-crate\", version = \"2\" }\n\
             multi = {\n  version = \"3\",\n  features = [\"x\"],\n}\n\
             single = '4'\n\
             [dependencies.serde]\nversion = \"1\"\nfeatures = [\"derive\"]\n\
             [target.'cfg(windows)'.dependencies]\nwinapi = \"0.3\"\n");
        let names: Vec<(&str, &str)> = cs.iter().map(|c| (c.name.as_str(), c.version.as_str())).collect();
        assert_eq!(names, vec![("real-crate", "2"), ("multi", "3"), ("single", "4"),
                                ("serde", "1"), ("winapi", "0.3")], "{names:?}");
    }
    #[test] fn npm_scoped_range_and_dupes() {
        let cs = parse_package_json(
            r#"{"dependencies":{"@scope/pkg":">=1.2.3 <2","a":"^1.0.0"},
                "devDependencies":{"a":"^1.0.0","b":123}}"#).unwrap();
        assert_eq!(cs.len(), 2, "{cs:?}");
        assert_eq!(cs[0].purl, "pkg:npm/%40scope/pkg@1.2.3");
        assert_eq!(cs[1].version, "1.0.0");
    }
    #[test] fn requirements_extras_markers_comments() {
        let cs = parse_requirements_txt(
            "Requests[security]==2.32.0 ; python_version < \"3.13\"  # pinned\n\
             flask~=3.0\nbare-package\nold!=1.0\n");
        let names: Vec<(&str, &str)> = cs.iter().map(|c| (c.name.as_str(), c.version.as_str())).collect();
        assert_eq!(names, vec![("requests", "2.32.0"), ("flask", "3.0"),
                                ("bare-package", ""), ("old", "1.0")], "{names:?}");
        assert_eq!(cs[2].purl, "pkg:pypi/bare-package");
    }
    #[test] fn go_mod_comments_and_other_blocks() {
        let cs = parse_go_mod(
            "module x\nrequire (\n\t// a comment\n\tgithub.com/a/b v1.0.0\n) // done\n\
             replace github.com/a/b => ../local\n\
             exclude (\n\tgithub.com/bad v0.0.1\n)\n\
             require github.com/c/d v2.0.0\n");
        let names: Vec<&str> = cs.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["github.com/a/b", "github.com/c/d"], "{names:?}");
    }
    #[test] fn licence_or_choice_and_and() {
        // OR = licensee may pick the permissive branch; AND = both apply.
        assert_eq!(classify_licence("GPL-3.0-only OR MIT"), LicenceClass::Permissive);
        assert_eq!(classify_licence("MIT AND GPL-3.0-only"), LicenceClass::StrongCopyleft);
        assert_eq!(classify_licence("Apache-2.0 WITH LLVM-exception"), LicenceClass::Permissive);
        assert_eq!(classify_licence("GPL-2.0-only WITH Classpath-exception-2.0"), LicenceClass::StrongCopyleft);
    }
    #[test] fn sbom_empty_and_duplicate_refs() {
        let spdx = to_spdx_subset(&[], "my app/v1");
        assert_eq!(spdx["relationships"].as_array().unwrap().len(), 0, "{spdx}");
        assert!(!spdx["documentNamespace"].as_str().unwrap().contains(' '));
        let dup = vec![comp("serde", "1", "cargo", None), comp("serde", "1", "cargo", None)];
        let cdx = to_cyclonedx_subset(&dup, "app");
        assert_eq!(cdx["components"].as_array().unwrap().len(), 1, "{cdx}");
        assert!(cdx["components"][0].get("licenses").is_none(), "{cdx}");
    }
    #[test] fn sbom_subsets() {
        let cs = vec![comp("serde", "1", "cargo", Some("MIT".into()))];
        assert_eq!(to_cyclonedx_subset(&cs, "app")["components"][0]["purl"], "pkg:cargo/serde@1");
        assert_eq!(to_spdx_subset(&cs, "app")["packages"][0]["licenseConcluded"], "MIT");
    }
}

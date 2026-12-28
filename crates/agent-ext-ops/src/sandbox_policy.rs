//! Sandbox policy checker: deny-by-default allow/ask/deny decisions for
//! agent tool actions (concept after MCP capability brokers / pre-action
//! policy engines in public descriptions). Pure checker — it decides,
//! it does not execute anything.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision { Allow, Ask, Deny }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Action {
    ReadFile { path: String },
    WriteFile { path: String },
    RunCommand { argv: Vec<String> },
    Network { host: String, port: u16 },
    EnvRead { name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Policy {
    pub read_roots: Vec<String>,
    pub write_roots: Vec<String>,
    pub allowed_hosts: Vec<String>,   // exact or "*.example.com"
    pub allowed_commands: Vec<String>, // program basenames
    pub denied_commands: Vec<String>,
    pub ask_on_write: bool,
    pub ask_on_network: bool,
    pub max_timeout_secs: u64,
}
impl Default for Policy {
    fn default() -> Self { Self { read_roots: vec![], write_roots: vec![], allowed_hosts: vec![],
        allowed_commands: vec![], denied_commands: vec!["rm", "sudo", "shutdown", "mkfs", "dd", "curl", "wget"].iter().map(|s| s.to_string()).collect(),
        ask_on_write: true, ask_on_network: true, max_timeout_secs: 120 } }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Verdict { pub decision: Decision, pub reason: String }
fn v(d: Decision, r: impl Into<String>) -> Verdict { Verdict { decision: d, reason: r.into() } }

/// Lexically normalise (no fs access): resolve `.`/`..` segments.
/// Leading `..` of a relative path is preserved (it escapes the cwd, so
/// dropping it would make `../etc` indistinguishable from `etc`), a
/// Windows drive letter and a UNC `//server/share` prefix act as anchors
/// that `..` cannot pop past, and UNC stays distinct from a local path.
pub fn normalise_path(p: &str) -> String {
    let p = p.trim();
    let unc = p.starts_with("\\\\") || p.starts_with("//");
    let drive = {
        let b = p.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    };
    let abs = unc || drive || p.starts_with('/') || p.starts_with('\\');
    // Windows strips trailing dots/spaces from each segment, so
    // ".. " climbs and "..." is a parent hop there; only apply that
    // reading to Windows-shaped paths (drive/UNC/backslash), where
    // the executor would resolve it that way.
    let windows = unc || drive || p.contains('\\');
    let mut parts: Vec<&str> = Vec::new();
    // Segments that `..` must never pop: UNC server+share, drive letter.
    let mut anchor = 0usize;
    for seg in p.split(['/', '\\']) {
        let seg = if windows {
            let core = seg.trim_end_matches(' ');
            if core.len() >= 2 && core.chars().all(|c| c == '.') { ".." }
            else if core == "." { "." }
            else { core.trim_end_matches(['.', ' ']) }
        } else { seg };
        match seg {
            "" | "." => {}
            ".." => {
                if parts.len() > anchor && parts.last() != Some(&"..") {
                    parts.pop();
                } else if !abs {
                    parts.push("..");
                }
            }
            s => {
                parts.push(s);
                if (unc && parts.len() <= 2) || (drive && parts.len() == 1) {
                    anchor = parts.len();
                }
            }
        }
    }
    let prefix = if unc { "//" } else if abs && !drive { "/" } else { "" };
    format!("{}{}", prefix, parts.join("/"))
}
fn under_roots(path: &str, roots: &[String]) -> bool {
    // Empty/blank and control-char paths are never inside a root:
    // "" normalised into the cwd root, and a NUL truncates the path
    // for C-level executors while the checker saw the full string.
    if path.trim().is_empty() || path.chars().any(|c| c.is_control()) { return false; }
    let np = normalise_path(path);
    roots.iter().any(|r| {
        let nr = normalise_path(r);
        if nr.is_empty() {
            // Root "" / "." means the cwd: only plain relative paths that
            // do not climb out of it. (Previously the `format!("{nr}/")`
            // prefix was "/" and silently allowed every absolute path.)
            return !np.starts_with('/')
                && np != ".."
                && !np.starts_with("../")
                && !is_drive_path(&np);
        }
        if nr == "/" {
            // Local filesystem root; UNC paths are a different namespace.
            return np.starts_with('/') && !np.starts_with("//");
        }
        np == nr || np.starts_with(&format!("{nr}/"))
    })
}
fn is_drive_path(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}
fn valid_hostname(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && !h.starts_with(['.', '-'])
        && !h.ends_with('-')
        && h.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}
fn host_allowed(host: &str, allowed: &[String]) -> bool {
    // A trailing dot is the same host (FQDN root); anything carrying a
    // scheme, userinfo, port or path is not a bare host and never matches.
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if !valid_hostname(&h) { return false; }
    allowed.iter().any(|a| {
        let a = a.trim().trim_end_matches('.').to_ascii_lowercase();
        if let Some(domain) = a.strip_prefix("*.") {
            // Only the documented "*.example.com" shape widens; a bare
            // "*" or "*example.com" must not match arbitrary hosts.
            valid_hostname(domain)
                && h.len() > domain.len() + 1
                && h.ends_with(domain)
                && h.as_bytes()[h.len() - domain.len() - 1] == b'.'
        } else {
            !a.contains('*') && valid_hostname(&a) && h == a
        }
    })
}
/// Whole `_`-separated segments that mark a secret-bearing env var, so
/// `MONKEY`/`TURKEY` are not denied for containing "KEY" while
/// `DATABASE_URL`-style connection strings and session/cookie/auth vars
/// (previously allowed) are.
const SECRET_ENV_SEGMENTS: &[&str] = &[
    "KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "PASSPHRASE", "CREDENTIAL",
    "CREDENTIALS", "PRIVATE", "AUTH", "SESSION", "COOKIE", "BEARER", "DSN",
    "CERT", "SIGNING", "PAT", "MNEMONIC", "OTP", "TOTP", "ASKPASS",
];
const SECRET_ENV_COMPOUNDS: &[&str] = &[
    "APIKEY", "ACCESSTOKEN", "AUTHTOKEN", "CLIENTSECRET", "DATABASEURL",
    "DBURL", "REDISURL", "MONGODBURI", "CONNECTIONSTRING", "MYSQLPWD",
    "SEEDPHRASE",
];
fn env_is_secret(name: &str) -> bool {
    let up = name.trim().to_ascii_uppercase();
    if up.is_empty() { return true; }
    let squashed: String = up.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    // Credential-file pointers (exact names; substring would catch
    // unrelated words).
    if matches!(squashed.as_str(), "KUBECONFIG" | "NETRC" | "PGPASSFILE") { return true; }
    if SECRET_ENV_COMPOUNDS.iter().any(|c| squashed.contains(c)) { return true; }
    // Prefixed forms with no separator: PGPASSWORD (libpq), DBPASSWD…
    if ["PASSWORD", "PASSWD", "PASSPHRASE"].iter().any(|c| squashed.contains(c)) {
        return true;
    }
    let segments: Vec<&str> = up.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty()).collect();
    if segments.iter().any(|s| SECRET_ENV_SEGMENTS.contains(s)) { return true; }
    // Connection-string variables: *_URL / *_URI naming a datastore.
    let datastore = ["DATABASE", "DB", "REDIS", "MONGO", "MONGODB", "POSTGRES",
                     "MYSQL", "AMQP", "SMTP", "LDAP"];
    segments.iter().any(|s| datastore.contains(s))
        && segments.iter().any(|s| matches!(*s, "URL" | "URI" | "DSN"))
}
/// Basename used for allow/deny comparison: path, surrounding space,
/// trailing dots (Windows) and executable extensions are stripped from
/// both the candidate and the policy entries, so `rm.bat`, `RM.EXE `,
/// `rm.` and a policy entry written as `/bin/rm` all compare as `rm`.
fn command_base(prog: &str) -> String {
    let base = prog.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
    let mut base = base.trim_end_matches(['.', ' ']).to_ascii_lowercase();
    // Strip repeatedly: "rm.exe.exe" must not dodge the deny list.
    loop {
        let mut stripped = false;
        for ext in [".exe", ".bat", ".cmd", ".com", ".ps1", ".msi"] {
            if let Some(s) = base.strip_suffix(ext) {
                base = s.trim_end_matches(['.', ' ']).to_string();
                stripped = true;
            }
        }
        if !stripped { return base; }
    }
}

pub fn check(policy: &Policy, action: &Action) -> Verdict {
    match action {
        Action::ReadFile { path } => {
            if under_roots(path, &policy.read_roots) || under_roots(path, &policy.write_roots) {
                v(Decision::Allow, "read inside allowed root")
            } else { v(Decision::Deny, "read outside allowed roots (deny-by-default)") }
        }
        Action::WriteFile { path } => {
            if !under_roots(path, &policy.write_roots) { v(Decision::Deny, "write outside write roots") }
            else if policy.ask_on_write { v(Decision::Ask, "write inside root requires approval") }
            else { v(Decision::Allow, "write inside root") }
        }
        Action::RunCommand { argv } => {
            let Some(prog) = argv.first() else { return v(Decision::Deny, "empty argv"); };
            let base = command_base(prog);
            if base.is_empty() { return v(Decision::Deny, "empty program name"); }
            if policy.denied_commands.iter().any(|d| command_base(d) == base) {
                return v(Decision::Deny, format!("command '{base}' is denied"));
            }
            // Shell metacharacters in args => ask (injection smell), never silent allow.
            if argv.iter().skip(1).any(|a| a.contains([';', '|', '&', '`', '>', '<', '\n', '\r'])
                || a.contains("$(") || a.contains("${")) {
                return v(Decision::Ask, "shell metacharacters in arguments");
            }
            if policy.allowed_commands.iter().any(|a| command_base(a) == base) {
                v(Decision::Allow, "command allowlisted")
            } else { v(Decision::Ask, "command not allowlisted") }
        }
        Action::Network { host, port } => {
            if *port == 0 { v(Decision::Deny, "port 0 is not a valid destination") }
            else if !host_allowed(host, &policy.allowed_hosts) { v(Decision::Deny, "host not allowlisted") }
            else if ![80, 443].contains(port) { v(Decision::Ask, "non-standard port") }
            else if policy.ask_on_network { v(Decision::Ask, "network requires approval") }
            else { v(Decision::Allow, "host allowlisted") }
        }
        Action::EnvRead { name } => {
            if env_is_secret(name) { v(Decision::Deny, "secret-like env var") }
            else { v(Decision::Allow, "non-secret env var") }
        }
    }
}

/// Rule-of-Two session check (concept from public agent-security writing):
/// a session must not combine untrusted input + sensitive-data access +
/// external side effects without a human grant.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionTraits { pub untrusted_input: bool, pub sensitive_access: bool, pub external_effects: bool, pub human_grant: bool }
pub fn rule_of_two(t: &SessionTraits) -> Verdict {
    let count = [t.untrusted_input, t.sensitive_access, t.external_effects].iter().filter(|&&x| x).count();
    if count == 3 && !t.human_grant { v(Decision::Deny, "rule-of-two: all three risk traits without human grant") }
    else if count == 3 { v(Decision::Ask, "rule-of-two: all three traits, human grant present") }
    else { v(Decision::Allow, "rule-of-two satisfied") }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pol() -> Policy { Policy { read_roots: vec!["/work".into()], write_roots: vec!["/work/out".into()],
        allowed_hosts: vec!["*.example.com".into(), "api.github.com".into()],
        allowed_commands: vec!["cargo".into(), "git".into()], ask_on_write: false, ask_on_network: false, ..Default::default() } }
    #[test] fn path_traversal_denied() {
        assert_eq!(check(&pol(), &Action::ReadFile { path: "/work/../etc/passwd".into() }).decision, Decision::Deny);
        assert_eq!(check(&pol(), &Action::ReadFile { path: "/work/src/main.rs".into() }).decision, Decision::Allow);
        assert_eq!(check(&pol(), &Action::WriteFile { path: "/work/src/x".into() }).decision, Decision::Deny);
        assert_eq!(check(&pol(), &Action::WriteFile { path: "/work/out/x".into() }).decision, Decision::Allow);
    }
    #[test] fn commands() {
        assert_eq!(check(&pol(), &Action::RunCommand { argv: vec!["cargo".into(), "test".into()] }).decision, Decision::Allow);
        assert_eq!(check(&pol(), &Action::RunCommand { argv: vec!["/bin/rm".into(), "-rf".into(), "/".into()] }).decision, Decision::Deny);
        assert_eq!(check(&pol(), &Action::RunCommand { argv: vec!["git".into(), "log; rm x".into()] }).decision, Decision::Ask);
        assert_eq!(check(&pol(), &Action::RunCommand { argv: vec![] }).decision, Decision::Deny);
    }
    #[test] fn network_and_env() {
        assert_eq!(check(&pol(), &Action::Network { host: "a.example.com".into(), port: 443 }).decision, Decision::Allow);
        assert_eq!(check(&pol(), &Action::Network { host: "example.com.evil.io".into(), port: 443 }).decision, Decision::Deny);
        assert_eq!(check(&pol(), &Action::EnvRead { name: "OPENAI_API_KEY".into() }).decision, Decision::Deny);
        assert_eq!(check(&pol(), &Action::EnvRead { name: "PATH".into() }).decision, Decision::Allow);
    }
    #[test] fn empty_and_relative_roots_do_not_widen() {
        // Regression: root "" / "." used to allow every absolute path,
        // and "../etc" normalised to "etc" inside a relative root.
        let p = Policy { read_roots: vec![".".into()], write_roots: vec!["out".into()],
            ..Default::default() };
        assert_eq!(check(&p, &Action::ReadFile { path: "src/main.rs".into() }).decision, Decision::Allow);
        assert_eq!(check(&p, &Action::ReadFile { path: "/etc/passwd".into() }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::ReadFile { path: "../etc/passwd".into() }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::ReadFile { path: "src/../../etc/passwd".into() }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::WriteFile { path: "out/../secret".into() }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::WriteFile { path: "out/x".into() }).decision,
            Decision::Ask); // ask_on_write defaults true
        // Filesystem root allows local paths but not UNC shares.
        let root = Policy { read_roots: vec!["/".into()], ..Default::default() };
        assert_eq!(check(&root, &Action::ReadFile { path: "/etc/hosts".into() }).decision, Decision::Allow);
        assert_eq!(check(&root, &Action::ReadFile { path: "\\\\srv\\share\\x".into() }).decision, Decision::Deny);
        let unc = Policy { read_roots: vec!["\\\\srv\\share".into()], ..Default::default() };
        // `..` cannot climb above the share root, and another share is out.
        assert_eq!(check(&unc, &Action::ReadFile { path: "\\\\srv\\other\\x".into() }).decision, Decision::Deny);
        assert_eq!(check(&unc, &Action::ReadFile { path: "\\\\srv\\share\\..\\x".into() }).decision, Decision::Allow);
        assert_eq!(check(&unc, &Action::ReadFile { path: "\\\\srv\\share\\docs\\x".into() }).decision, Decision::Allow);
        // Drive letter is an anchor: C:\work\..\.. cannot escape to D: or root-relative.
        let drive = Policy { read_roots: vec!["C:\\work".into()], ..Default::default() };
        assert_eq!(check(&drive, &Action::ReadFile { path: "C:\\work\\..\\secret".into() }).decision, Decision::Deny);
        assert_eq!(check(&drive, &Action::ReadFile { path: "C:\\work\\a.txt".into() }).decision, Decision::Allow);
    }
    #[test] fn wildcard_hosts_and_env_segments() {
        let mut p = pol();
        p.allowed_hosts = vec!["*".into(), "*example.com".into(), "*.example.com".into()];
        // Bare "*" and "*example.com" must not widen; "*.example.com" still works.
        assert_eq!(check(&p, &Action::Network { host: "evil.io".into(), port: 443 }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::Network { host: "evilexample.com".into(), port: 443 }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::Network { host: "example.com".into(), port: 443 }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::Network { host: "a.example.com.".into(), port: 443 }).decision, Decision::Allow);
        assert_eq!(check(&p, &Action::Network { host: "a.example.com@evil.io".into(), port: 443 }).decision, Decision::Deny);
        assert_eq!(check(&p, &Action::Network { host: "a.example.com".into(), port: 0 }).decision, Decision::Deny);
        for name in ["DATABASE_URL", "SESSION_ID", "MY_COOKIE", "SSH_AUTH_SOCK", "APIKEY", "",
                     // Standard secret vars previously allowed: libpq/MySQL
                     // passwords, GPG passphrase, personal access tokens.
                     "PGPASSWORD", "MYSQL_PWD", "GPG_PASSPHRASE", "GITHUB_PAT",
                     "WALLET_MNEMONIC", "SEED_PHRASE"] {
            assert_eq!(check(&p, &Action::EnvRead { name: name.into() }).decision, Decision::Deny, "{name}");
        }
        // PWD (cwd) and COMPAT (contains "PAT" only as a substring) stay allowed.
        for name in ["MONKEY", "PATH", "HOME", "LANG", "PWD", "COMPAT_MODE"] {
            assert_eq!(check(&p, &Action::EnvRead { name: name.into() }).decision, Decision::Allow, "{name}");
        }
    }
    #[test] fn denied_command_spellings() {
        for prog in ["rm.bat", "RM.EXE ", "rm.", "/bin/./rm", "C:\\Windows\\rm.cmd", " sudo.ps1"] {
            assert_eq!(check(&pol(), &Action::RunCommand { argv: vec![prog.into()] }).decision,
                Decision::Deny, "{prog}");
        }
        assert_eq!(check(&pol(), &Action::RunCommand { argv: vec!["  ".into()] }).decision, Decision::Deny);
        assert_eq!(check(&pol(), &Action::RunCommand { argv: vec!["git".into(), "log\nrm x".into()] }).decision, Decision::Ask);
    }
    #[test] fn rule_of_two_cases() {
        let all = SessionTraits { untrusted_input: true, sensitive_access: true, external_effects: true, human_grant: false };
        assert_eq!(rule_of_two(&all).decision, Decision::Deny);
        assert_eq!(rule_of_two(&SessionTraits { human_grant: true, ..all.clone() }).decision, Decision::Ask);
        assert_eq!(rule_of_two(&SessionTraits::default()).decision, Decision::Allow);
    }
}

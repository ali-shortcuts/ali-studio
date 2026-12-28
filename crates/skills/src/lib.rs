//! Native skill registry for Ali's unified Rust tool (wave 11).
//!
//! A *skill* is a composable capability with metadata: id, name,
//! category, description, typed input/output ports, tags, version,
//! and an honest execution label:
//!
//! - [`ExecutionKind::Native`] - implemented in this crate in Rust,
//!   runs with no external engine, no network, no ffmpeg binary.
//! - [`ExecutionKind::EngineDriven`] - a descriptor for a capability
//!   that lives in another section (Ali Studio media tools, gateway
//!   chat, news, scanner, Telegram, orchestration, website models).
//!   It becomes executable only when the coordinator binds an
//!   [`EngineAdapter`] that routes to the real section dispatch
//!   (e.g. `unified_media::dispatch_media_tool`). Until then it is
//!   descriptor-only and refuses clearly instead of pretending.
//!
//! Counts are measurable and honest: [`Registry::count_report`]
//! splits total / native / engine-driven / executable /
//! descriptor-only / tested. `tested` means this crate's test suite
//! executes the skill (every tested skill carries an
//! `example_input` and the suite runs it; templated variants are
//! additionally proven to produce distinct outputs). Engine-driven
//! seed skills are never counted as tested here: the adapter
//! mechanism is tested, the far side is the owning section's proof.
//!
//! Metadata shapes deliberately mirror what already exists in the
//! project: MCP tool definitions (`name` / `description` /
//! `inputSchema` / `outputSchema`, as in `crates/unified` MCP
//! hygiene and the media catalogue in `crates/media/src/catalog.rs`),
//! and monitor events use the bug-monitor vocabulary (section /
//! kind / outcome / cause) from `crates/core/src/bug_monitor.rs`.
//! Monitor events carry operation codes only, never input values.

pub mod behavior;
pub mod matrix_coverage;
pub mod depth;
pub mod depth13;
pub mod depth14;
pub mod depth15;
pub mod depth16;
pub mod depth17;
pub mod depth18;
pub mod native;
pub mod seed;
pub mod variants;
pub mod variants_depth;
pub mod variants13;
pub mod variants14;
pub mod variants15;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// User-visible version: always two numbers (project rule).
pub const SKILLS_VERSION: &str = "0.1";

/// Typed port kinds. Pipeline edges are validated against these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortType {
    Text,
    Number,
    Bool,
    Json,
    /// Array of `{start, end, text}` subtitle cues (seconds).
    Cues,
    /// Array of scene objects (narration, visual, duration_s, ...).
    Scenes,
    /// Script sections object/array from the script stage.
    Script,
    /// Asset manifest object from the asset-plan stage.
    AssetManifest,
    /// Caption track object (`{cues: [...]}` plus style hints).
    CaptionTrack,
    /// An ffmpeg filter graph / filter chain string.
    FilterGraph,
    /// A render plan object (argv, filter graph, outputs).
    RenderPlan,
    Svg,
    MediaPath,
    Any,
}

impl PortType {
    pub fn as_str(&self) -> &'static str {
        match self {
            PortType::Text => "text",
            PortType::Number => "number",
            PortType::Bool => "bool",
            PortType::Json => "json",
            PortType::Cues => "cues",
            PortType::Scenes => "scenes",
            PortType::Script => "script",
            PortType::AssetManifest => "asset_manifest",
            PortType::CaptionTrack => "caption_track",
            PortType::FilterGraph => "filter_graph",
            PortType::RenderPlan => "render_plan",
            PortType::Svg => "svg",
            PortType::MediaPath => "media_path",
            PortType::Any => "any",
        }
    }
    /// JSON-Schema-ish type name for the MCP-shaped schema export.
    fn json_schema_type(&self) -> &'static str {
        match self {
            PortType::Text
            | PortType::FilterGraph
            | PortType::Svg
            | PortType::MediaPath => "string",
            PortType::Number => "number",
            PortType::Bool => "boolean",
            PortType::Cues | PortType::Scenes => "array",
            _ => "object",
        }
    }
    /// Can a value produced by `self` feed a port expecting `other`?
    /// Exact match, `Any` on either side, or anything into `Json`.
    /// A plain `Json` never silently feeds a specific typed port.
    pub fn feeds(&self, other: PortType) -> bool {
        *self == other
            || *self == PortType::Any
            || other == PortType::Any
            || other == PortType::Json
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    pub ty: PortType,
    pub required: bool,
    pub description: String,
}

impl Port {
    pub fn req(name: &str, ty: PortType, description: &str) -> Self {
        Port { name: name.into(), ty, required: true, description: description.into() }
    }
    pub fn opt(name: &str, ty: PortType, description: &str) -> Self {
        Port { name: name.into(), ty, required: false, description: description.into() }
    }
}

/// Honest execution label. Native = coded in this crate, runs
/// standalone. Engine-driven = routed to another section through an
/// adapter the coordinator binds; descriptor-only until bound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExecutionKind {
    Native,
    EngineDriven { engine: String },
}

impl ExecutionKind {
    pub fn is_native(&self) -> bool {
        matches!(self, ExecutionKind::Native)
    }
    pub fn label(&self) -> String {
        match self {
            ExecutionKind::Native => "native".to_string(),
            ExecutionKind::EngineDriven { engine } => format!("engine-driven:{engine}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillDescriptor {
    /// Stable dotted id, e.g. `caption.style.arial-bottom-center-48-yellow`.
    pub id: String,
    pub name: String,
    /// Slash category, e.g. `media/speech-captions`, `pipeline/script`.
    pub category: String,
    pub description: String,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    pub tags: Vec<String>,
    /// Two-number user-visible version, e.g. "0.1".
    pub version: String,
    pub execution: ExecutionKind,
    /// True only when this crate's tests execute the skill.
    pub tested: bool,
    /// Templated-variant family name, when generated from a grid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_family: Option<String>,
    /// Canonical input the test suite runs for tested skills; also
    /// a worked example for the agent. Never set for engine seeds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example_input: Option<Value>,
}

impl SkillDescriptor {
    pub fn input_port(&self, name: &str) -> Option<&Port> {
        self.inputs.iter().find(|p| p.name == name)
    }
    pub fn output_port(&self, name: &str) -> Option<&Port> {
        self.outputs.iter().find(|p| p.name == name)
    }
    fn schema(ports: &[Port]) -> Value {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for p in ports {
            properties.insert(
                p.name.clone(),
                json!({
                    "type": p.ty.json_schema_type(),
                    "description": p.description,
                    "x-port-type": p.ty.as_str(),
                }),
            );
            if p.required {
                required.push(json!(p.name));
            }
        }
        json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": true,
        })
    }
    /// MCP `inputSchema` shape, matching the unified MCP registry.
    pub fn input_schema(&self) -> Value {
        Self::schema(&self.inputs)
    }
    pub fn output_schema(&self) -> Value {
        Self::schema(&self.outputs)
    }
    /// MCP tool definition shape (`name`/`description`/`inputSchema`/
    /// `outputSchema`) plus skill metadata under `x-skill`, so the
    /// coordinator can expose search/describe/call meta-tools
    /// without inventing a second metadata format.
    pub fn to_mcp_tool(&self) -> Value {
        json!({
            "name": self.id,
            "title": self.name,
            "description": self.description,
            "inputSchema": self.input_schema(),
            "outputSchema": self.output_schema(),
            "x-skill": {
                "category": self.category,
                "tags": self.tags,
                "version": self.version,
                "execution": self.execution.label(),
                "tested": self.tested,
                "variant_family": self.variant_family,
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkillError {
    /// Stable machine kind: `invalid_input`, `descriptor_only`,
    /// `engine_refused`, `contract`, `internal`.
    pub kind: String,
    pub message: String,
}

impl SkillError {
    pub fn new(kind: &str, message: impl Into<String>) -> Self {
        SkillError { kind: kind.into(), message: message.into() }
    }
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new("invalid_input", message)
    }
    pub fn descriptor_only(skill_id: &str, engine: &str) -> Self {
        Self::new(
            "descriptor_only",
            format!(
                "skill '{skill_id}' is descriptor-only: no adapter bound for engine \
                 '{engine}' yet, so it cannot run and will not pretend to"
            ),
        )
    }
}

impl std::fmt::Display for SkillError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.kind, self.message)
    }
}
impl std::error::Error for SkillError {}

/// One executable (or descriptor-only) skill. Input and output are
/// JSON objects keyed by port name.
pub trait Skill: Send + Sync {
    fn descriptor(&self) -> &SkillDescriptor;
    /// False for descriptor-only engine seeds with no adapter bound.
    fn executable(&self) -> bool {
        true
    }
    fn execute(&self, input: &Value) -> Result<Value, SkillError>;
}

/// A skill implemented by a closure - the workhorse for native
/// hand-written skills and for every templated variant.
pub struct ClosureSkill {
    descriptor: SkillDescriptor,
    f: Box<dyn Fn(&Value) -> Result<Value, SkillError> + Send + Sync>,
}

impl ClosureSkill {
    pub fn new(
        descriptor: SkillDescriptor,
        f: impl Fn(&Value) -> Result<Value, SkillError> + Send + Sync + 'static,
    ) -> Self {
        ClosureSkill { descriptor, f: Box::new(f) }
    }
}

impl Skill for ClosureSkill {
    fn descriptor(&self) -> &SkillDescriptor {
        &self.descriptor
    }
    fn execute(&self, input: &Value) -> Result<Value, SkillError> {
        (self.f)(input)
    }
}

/// Adapter to a real section dispatch, bound by the coordinator.
/// `tool` is the section's own tool name (e.g. `caption` for
/// `unified_media::dispatch_media_tool`, `gateway_chat` for the
/// gateway). Returning `Err(String)` is the section's structured
/// refusal, surfaced as `engine_refused`, never disguised.
pub trait EngineAdapter: Send + Sync {
    fn engine_name(&self) -> &str;
    fn dispatch(&self, tool: &str, args: &Value) -> Result<Value, String>;
}

pub struct ClosureAdapter {
    engine: String,
    f: Box<dyn Fn(&str, &Value) -> Result<Value, String> + Send + Sync>,
}

impl ClosureAdapter {
    pub fn new(
        engine: &str,
        f: impl Fn(&str, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> Self {
        ClosureAdapter { engine: engine.into(), f: Box::new(f) }
    }
}

impl EngineAdapter for ClosureAdapter {
    fn engine_name(&self) -> &str {
        &self.engine
    }
    fn dispatch(&self, tool: &str, args: &Value) -> Result<Value, String> {
        (self.f)(tool, args)
    }
}

/// An engine-driven skill: descriptor plus, once bound, an adapter.
pub struct EngineSkill {
    descriptor: SkillDescriptor,
    tool: String,
    adapter: Option<Arc<dyn EngineAdapter>>,
}

impl EngineSkill {
    pub fn new(
        descriptor: SkillDescriptor,
        tool: &str,
        adapter: Option<Arc<dyn EngineAdapter>>,
    ) -> Self {
        EngineSkill { descriptor, tool: tool.into(), adapter }
    }
    pub fn tool(&self) -> &str {
        &self.tool
    }
}

impl Skill for EngineSkill {
    fn descriptor(&self) -> &SkillDescriptor {
        &self.descriptor
    }
    fn executable(&self) -> bool {
        self.adapter.is_some()
    }
    fn execute(&self, input: &Value) -> Result<Value, SkillError> {
        let engine = match &self.descriptor.execution {
            ExecutionKind::EngineDriven { engine } => engine.clone(),
            ExecutionKind::Native => "native".to_string(),
        };
        let Some(adapter) = &self.adapter else {
            return Err(SkillError::descriptor_only(&self.descriptor.id, &engine));
        };
        // Engine tools take their own argument object: pass the
        // `args` port when present, else the whole input object.
        let args = input.get("args").cloned().unwrap_or_else(|| input.clone());
        adapter
            .dispatch(&self.tool, &args)
            .map(|result| json!({ "result": result }))
            .map_err(|e| SkillError::new("engine_refused", e))
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct SearchFilter {
    /// Category prefix match, e.g. `media` or `media/speech-captions`.
    pub category_prefix: Option<String>,
    pub tag: Option<String>,
    /// `Some(true)` native only, `Some(false)` engine-driven only.
    pub native_only: Option<bool>,
    pub tested_only: bool,
    pub executable_only: bool,
}

/// Curated search synonyms (wave 21): query word -> descriptor
/// words that mean the same thing to a user. Deliberately narrow:
/// `db` is not a target (it is decibels in audio ids), `sheet` is
/// not a target (storyboard sheets), and `data` is not a target
/// (710 substring hits would bury the table skills). Plural query
/// forms are singularized before lookup (`databases` -> database).
pub const SEARCH_SYNONYMS: &[(&str, &[&str])] = &[
    ("database", &["table", "csv", "records", "inventory", "spreadsheet", "excel", "sql", "sqlite"]),
    ("db", &["table", "csv", "records", "spreadsheet", "sql", "sqlite"]),
    ("sql", &["table", "csv", "records"]),
    ("spreadsheet", &["table", "csv", "excel", "records"]),
    ("excel", &["table", "csv", "spreadsheet", "records"]),
    ("movie", &["video", "clip"]),
    ("film", &["video", "clip"]),
    ("picture", &["image", "photo"]),
    ("photo", &["image", "picture"]),
    ("sound", &["audio"]),
    ("subtitle", &["caption", "srt", "vtt"]),
    ("captions", &["caption", "subtitle", "srt", "vtt"]),
    ("graph", &["chart", "plot"]),
    ("summarise", &["summarize", "summary"]),
    ("summarize", &["summary"]),
    ("translate", &["translation"]),
    ("email", &["mail"]),
    ("headlines", &["news"]),
    ("download", &["fetch"]),
    ("upload", &["publish"]),
    ("password", &["secret", "credential"]),
    ("scan", &["scanner"]),
    ("website", &["web", "site"]),
    ("chatbot", &["chat", "agent"]),
    ("invoice", &["billing", "receipt"]),
    ("salary", &["payroll", "wage"]),
    ("attendance", &["presence", "register"]),
];

/// Synonyms for one query token (singularized, punctuation-trimmed).
pub fn search_synonyms(token: &str) -> &'static [&'static str] {
    // Case-insensitive like Registry::search itself: a direct
    // caller passing "Databases" must get the same expansion.
    let lowered = token.to_lowercase();
    let cleaned = lowered.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let singular = if let Some(stem) = cleaned.strip_suffix("ies") {
        format!("{stem}y")
    } else if cleaned.len() > 3 {
        // databases -> database, classes -> class: strip only the
        // final s (never "ses", which would yield "databa").
        cleaned.strip_suffix('s').unwrap_or(cleaned).to_string()
    } else {
        cleaned.to_string()
    };
    let es_stem = cleaned.strip_suffix("es").unwrap_or(cleaned);
    for key in [cleaned, singular.as_str(), es_stem] {
        if let Some((_, synonyms)) = SEARCH_SYNONYMS.iter().find(|(k, _)| *k == key) {
            return synonyms;
        }
    }
    &[]
}

/// True when `word` starts a word in `haystack` (words split on
/// non-alphanumerics), so `table` matches `data.table-join` and
/// `tables` but not `suitable`.
fn word_prefix_match(haystack: &str, word: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|w| w.starts_with(word))
}

/// Default / maximum page size for [`Registry::search_page`].
pub const SEARCH_PAGE_DEFAULT_LIMIT: usize = 100;
pub const SEARCH_PAGE_MAX_LIMIT: usize = 1000;

/// Registry-wide totals (wave 21), kept separate from any search
/// page so a UI never presents page-local counts as totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryTotals {
    pub total: usize,
    pub native: usize,
    pub engine_driven: usize,
    pub executable: usize,
    pub descriptor_only: usize,
    pub tested: usize,
    pub untested: usize,
}

/// One bounded search page with honest labelling numbers.
#[derive(Debug, Clone)]
pub struct SearchPage<'a> {
    pub query: String,
    pub offset: usize,
    /// Effective limit after clamping.
    pub limit: usize,
    pub limit_clamped: bool,
    /// All matches, before paging.
    pub total_matches: usize,
    /// Hits in this page (`hits.len()`).
    pub returned: usize,
    pub has_more: bool,
    pub registry_totals: RegistryTotals,
    pub hits: Vec<&'a SkillDescriptor>,
}

impl SearchPage<'_> {
    /// JSON shape for admin/UI callers: page numbers, registry
    /// totals and hits are separate fields, never conflated.
    pub fn to_json(&self) -> Value {
        json!({
            "query": self.query,
            "offset": self.offset,
            "limit": self.limit,
            "limit_clamped": self.limit_clamped,
            "total_matches": self.total_matches,
            "returned": self.returned,
            "has_more": self.has_more,
            "registry_totals": self.registry_totals,
            "hits": self.hits,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CountReport {
    pub total: usize,
    pub native: usize,
    pub engine_driven: usize,
    pub executable: usize,
    pub descriptor_only: usize,
    pub tested: usize,
    pub untested: usize,
    pub native_tested: usize,
    /// Native skills with no variant family: hand-written code
    /// (including converted seeds). Explicit so the honest split
    /// never has to be derived by subtraction in reports.
    #[serde(default)]
    pub handwritten_native: usize,
    /// Native templated-variant skills (sum of by_variant_family).
    #[serde(default)]
    pub variant_native: usize,
    /// Hand-written native skills converted from engine-driven
    /// seeds (tagged `converted-native`): a subset of
    /// `handwritten_native`, named so reports can separate
    /// originally-native code from converted pure-function cores.
    #[serde(default)]
    pub converted_native: usize,
    /// Ids of the descriptor-only skills (adapter not bound), in
    /// registration order. The count alone hid which skills refuse;
    /// traceability reports name them.
    #[serde(default)]
    pub descriptor_only_ids: Vec<String>,
    pub by_category: BTreeMap<String, usize>,
    pub by_variant_family: BTreeMap<String, usize>,
    pub by_engine: BTreeMap<String, usize>,
}

impl CountReport {
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("total skills: {}", self.total),
            format!("native (coded in this crate, runs standalone): {}", self.native),
            format!("engine-driven (routed to another section): {}", self.engine_driven),
            format!("executable now: {}", self.executable),
            format!("descriptor-only (adapter not bound): {}", self.descriptor_only),
            format!("hand-written native (incl. converted seeds): {}", self.handwritten_native),
            format!("converted-native (subset of hand-written): {}", self.converted_native),
            format!("templated-variant native: {}", self.variant_native),
            format!("tested by this crate's suite: {}", self.tested),
            format!("not tested here: {}", self.untested),
        ];
        for (family, n) in &self.by_variant_family {
            lines.push(format!("variant family {family}: {n}"));
        }
        for (engine, n) in &self.by_engine {
            lines.push(format!("engine {engine}: {n}"));
        }
        lines
    }
}

pub struct Registry {
    skills: Vec<Arc<dyn Skill>>,
    index: HashMap<String, usize>,
    /// Process-unique instance id (never reused, unlike a memory
    /// address), so derived-index caches can key on identity
    /// safely. Combined with `len` it also covers later
    /// registrations on the same instance.
    instance_id: u64,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    pub fn new() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);
        Registry {
            skills: Vec::new(),
            index: HashMap::new(),
            instance_id: NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// Cache identity for derived indexes: unique per instance and
    /// changed by every registration (via length).
    pub(crate) fn cache_key(&self) -> (u64, usize) {
        (self.instance_id, self.skills.len())
    }

    pub fn len(&self) -> usize {
        self.skills.len()
    }
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    /// Register one skill. Ids must be unique and well-formed;
    /// descriptors must carry name/category/description and unique
    /// port names. Registration order is preserved for search ties.
    pub fn register(&mut self, skill: Arc<dyn Skill>) -> Result<(), String> {
        let d = skill.descriptor();
        if d.id.is_empty()
            || !d.id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._/-".contains(c))
        {
            return Err(format!("invalid skill id '{}'", d.id));
        }
        if d.name.trim().is_empty() || d.category.trim().is_empty() || d.description.trim().is_empty() {
            return Err(format!("skill '{}' needs name, category and description", d.id));
        }
        // Honesty guards (wave 17 traceability): `tested` is a claim
        // this crate's suite executes the skill on its example
        // input, so it requires that example; engine-driven seeds
        // are proved by their owning section and must never claim
        // it here, or the tested count would lie.
        if d.tested && d.example_input.is_none() {
            return Err(format!(
                "skill '{}' claims tested but carries no example_input",
                d.id
            ));
        }
        if d.tested && !d.execution.is_native() {
            return Err(format!(
                "skill '{}' is engine-driven and cannot claim tested in this crate",
                d.id
            ));
        }
        if d.variant_family.is_some() && !d.execution.is_native() {
            return Err(format!(
                "skill '{}' is engine-driven but claims a variant family",
                d.id
            ));
        }
        for ports in [&d.inputs, &d.outputs] {
            let mut seen = HashSet::new();
            for p in ports {
                if !seen.insert(p.name.clone()) {
                    return Err(format!("skill '{}' has duplicate port '{}'", d.id, p.name));
                }
            }
        }
        if self.index.contains_key(&d.id) {
            return Err(format!("duplicate skill id '{}'", d.id));
        }
        self.index.insert(d.id.clone(), self.skills.len());
        self.skills.push(skill);
        Ok(())
    }

    pub fn register_all(
        &mut self,
        skills: impl IntoIterator<Item = Arc<dyn Skill>>,
    ) -> Result<(), String> {
        for s in skills {
            self.register(s)?;
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<dyn Skill>> {
        self.index.get(id).map(|&i| &self.skills[i])
    }

    pub fn descriptors(&self) -> impl Iterator<Item = &SkillDescriptor> {
        self.skills.iter().map(|s| s.descriptor())
    }

    pub fn skills(&self) -> &[Arc<dyn Skill>] {
        &self.skills
    }

    fn passes(&self, skill: &Arc<dyn Skill>, filter: &SearchFilter) -> bool {
        let d = skill.descriptor();
        if let Some(prefix) = &filter.category_prefix {
            if !(d.category == *prefix || d.category.starts_with(&format!("{prefix}/"))) {
                return false;
            }
        }
        if let Some(tag) = &filter.tag {
            if !d.tags.iter().any(|t| t == tag) {
                return false;
            }
        }
        if let Some(native) = filter.native_only {
            if d.execution.is_native() != native {
                return false;
            }
        }
        if filter.tested_only && !d.tested {
            return false;
        }
        if filter.executable_only && !skill.executable() {
            return false;
        }
        true
    }

    /// Keyword search with the same ranking discipline as the media
    /// catalogue search: every whitespace token must match (AND,
    /// case-insensitive substring over id/name/category/tags/
    /// description/ports); exact id/name first, then id prefix,
    /// then id substring, then the rest; registration order breaks
    /// ties. An empty query returns everything passing the filter.
    ///
    /// Wave 21: a token also matches through [`SEARCH_SYNONYMS`]
    /// (word-boundary/prefix match, so `database` finds the
    /// `data.table-*` / CSV / records skills even though no
    /// descriptor uses the word "database", and `movie` finds
    /// video skills). Synonym-only hits always rank below direct
    /// hits, so expansion never buries an exact match.
    pub fn search(&self, query: &str, filter: &SearchFilter) -> Vec<&SkillDescriptor> {
        let tokens: Vec<String> =
            query.split_whitespace().map(|t| t.to_lowercase()).collect();
        let mut hits: Vec<(u8, usize, &SkillDescriptor)> = Vec::new();
        for (idx, skill) in self.skills.iter().enumerate() {
            if !self.passes(skill, filter) {
                continue;
            }
            let d = skill.descriptor();
            if tokens.is_empty() {
                hits.push((3, idx, d));
                continue;
            }
            let id = d.id.to_lowercase();
            let name = d.name.to_lowercase();
            let haystack = format!(
                "{} {} {} {} {}",
                id,
                name,
                d.category.to_lowercase(),
                d.tags.join(" ").to_lowercase(),
                d.description.to_lowercase()
            );
            // Ports are only consulted when a token misses the main
            // haystack, so the common search path stays cheap over
            // a 12k registry.
            let mut ports_haystack: Option<String> = None;
            // Every token must match directly or via a synonym.
            let mut all_direct = true;
            let mut synonym_in_id = false;
            let mut matched = true;
            for token in &tokens {
                if haystack.contains(token.as_str()) {
                    continue;
                }
                let ports = ports_haystack.get_or_insert_with(|| {
                    d.inputs
                        .iter()
                        .chain(d.outputs.iter())
                        .map(|p| format!("{} {}", p.name, p.description))
                        .collect::<Vec<_>>()
                        .join(" ")
                        .to_lowercase()
                });
                if ports.contains(token.as_str()) {
                    continue;
                }
                all_direct = false;
                let synonyms = search_synonyms(token);
                if synonyms
                    .iter()
                    .any(|s| word_prefix_match(&haystack, s) || word_prefix_match(ports, s))
                {
                    if synonyms.iter().any(|s| word_prefix_match(&id, s)) {
                        synonym_in_id = true;
                    }
                } else {
                    matched = false;
                    break;
                }
            }
            if !matched {
                continue;
            }
            let rank = if !all_direct {
                // Synonym-only: below every direct hit; a synonym in
                // the id (data.table-*) beats one only in prose.
                if synonym_in_id { 4 } else { 5 }
            } else if tokens.iter().any(|t| *t == id || *t == name) {
                0
            } else if tokens.iter().any(|t| id.starts_with(t.as_str())) {
                1
            } else if tokens.iter().any(|t| id.contains(t.as_str())) {
                2
            } else {
                3
            };
            hits.push((rank, idx, d));
        }
        hits.sort_by_key(|(rank, idx, _)| (*rank, *idx));
        hits.into_iter().map(|(_, _, d)| d).collect()
    }

    /// Registry-wide totals, independent of any search page. Wave
    /// 21: UIs must label these as registry totals and never
    /// present page-local counts (over the loaded hits) as totals.
    pub fn totals(&self) -> RegistryTotals {
        let mut totals = RegistryTotals { total: self.skills.len(), ..Default::default() };
        for skill in &self.skills {
            let d = skill.descriptor();
            if d.execution.is_native() {
                totals.native += 1;
            } else {
                totals.engine_driven += 1;
            }
            if skill.executable() {
                totals.executable += 1;
            } else {
                totals.descriptor_only += 1;
            }
            if d.tested {
                totals.tested += 1;
            } else {
                totals.untested += 1;
            }
        }
        totals
    }

    /// One bounded page of search hits plus the numbers a caller
    /// needs to label it honestly: `total_matches` (all hits),
    /// `returned` (this page), and `registry_totals` (the whole
    /// registry, not the page). `limit` is clamped to
    /// [`SEARCH_PAGE_MAX_LIMIT`] and the clamp is reported, never
    /// silent; `limit == 0` means the default page size.
    pub fn search_page(
        &self,
        query: &str,
        filter: &SearchFilter,
        offset: usize,
        limit: usize,
    ) -> SearchPage<'_> {
        let requested = if limit == 0 { SEARCH_PAGE_DEFAULT_LIMIT } else { limit };
        let effective = requested.min(SEARCH_PAGE_MAX_LIMIT);
        let all = self.search(query, filter);
        let total_matches = all.len();
        let hits: Vec<&SkillDescriptor> =
            all.into_iter().skip(offset).take(effective).collect();
        SearchPage {
            query: query.to_string(),
            offset,
            limit: effective,
            limit_clamped: effective != requested,
            total_matches,
            returned: hits.len(),
            has_more: offset.saturating_add(hits.len()) < total_matches,
            registry_totals: self.totals(),
            hits,
        }
    }

    pub fn count_report(&self) -> CountReport {
        let mut report = CountReport {
            total: self.skills.len(),
            native: 0,
            engine_driven: 0,
            executable: 0,
            descriptor_only: 0,
            tested: 0,
            untested: 0,
            native_tested: 0,
            handwritten_native: 0,
            variant_native: 0,
            converted_native: 0,
            descriptor_only_ids: Vec::new(),
            by_category: BTreeMap::new(),
            by_variant_family: BTreeMap::new(),
            by_engine: BTreeMap::new(),
        };
        for skill in &self.skills {
            let d = skill.descriptor();
            match &d.execution {
                ExecutionKind::Native => {
                    report.native += 1;
                    if d.variant_family.is_some() {
                        report.variant_native += 1;
                    } else {
                        report.handwritten_native += 1;
                    }
                    if d.tested {
                        report.native_tested += 1;
                    }
                    if d.tags.iter().any(|t| t == "converted-native") {
                        report.converted_native += 1;
                    }
                }
                ExecutionKind::EngineDriven { engine } => {
                    report.engine_driven += 1;
                    *report.by_engine.entry(engine.clone()).or_insert(0) += 1;
                }
            }
            if skill.executable() {
                report.executable += 1;
            } else {
                report.descriptor_only += 1;
                report.descriptor_only_ids.push(d.id.clone());
            }
            if d.tested {
                report.tested += 1;
            } else {
                report.untested += 1;
            }
            *report.by_category.entry(d.category.clone()).or_insert(0) += 1;
            if let Some(family) = &d.variant_family {
                *report.by_variant_family.entry(family.clone()).or_insert(0) += 1;
            }
        }
        report
    }

    /// Execute one skill by id with input-contract checking:
    /// required input ports must be present.
    pub fn call(&self, id: &str, input: &Value) -> Result<Value, SkillError> {
        let skill = self
            .get(id)
            .ok_or_else(|| SkillError::new("unknown_skill", format!("no skill '{id}'")))?;
        check_required_inputs(skill.descriptor(), input)?;
        skill.execute(input)
    }
}

fn check_required_inputs(d: &SkillDescriptor, input: &Value) -> Result<(), SkillError> {
    for p in &d.inputs {
        if p.required && input.get(&p.name).is_none() {
            return Err(SkillError::invalid_input(format!(
                "skill '{}' missing required input '{}'",
                d.id, p.name
            )));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Pipeline composition: typed DAG, validation, dry-run plan, runner
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineNode {
    pub id: String,
    pub skill_id: String,
    /// Static input values keyed by port name; runtime input and
    /// edge values override/extend these.
    #[serde(default)]
    pub static_input: Value,
}

impl PipelineNode {
    pub fn new(id: &str, skill_id: &str) -> Self {
        PipelineNode { id: id.into(), skill_id: skill_id.into(), static_input: json!({}) }
    }
    pub fn with_static(mut self, static_input: Value) -> Self {
        self.static_input = static_input;
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineEdge {
    pub from_node: String,
    pub from_port: String,
    pub to_node: String,
    pub to_port: String,
}

impl PipelineEdge {
    pub fn new(from_node: &str, from_port: &str, to_node: &str, to_port: &str) -> Self {
        PipelineEdge {
            from_node: from_node.into(),
            from_port: from_port.into(),
            to_node: to_node.into(),
            to_port: to_port.into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Pipeline {
    pub name: String,
    pub nodes: Vec<PipelineNode>,
    pub edges: Vec<PipelineEdge>,
}

impl Pipeline {
    pub fn new(name: &str) -> Self {
        Pipeline { name: name.into(), nodes: Vec::new(), edges: Vec::new() }
    }
    pub fn node(mut self, node: PipelineNode) -> Self {
        self.nodes.push(node);
        self
    }
    pub fn edge(mut self, edge: PipelineEdge) -> Self {
        self.edges.push(edge);
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanStep {
    pub node: String,
    pub skill_id: String,
    pub category: String,
    pub execution: String,
    pub executable: bool,
    pub tested: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    pub pipeline: String,
    /// Topological execution order of node ids.
    pub order: Vec<String>,
    pub steps: Vec<PlanStep>,
    pub native_steps: usize,
    pub engine_driven_steps: usize,
    pub descriptor_only_steps: usize,
}

/// Monitor event in bug-monitor vocabulary. Operation codes only:
/// skill ids and node ids, never input/output values.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorEvent {
    pub seq: u64,
    /// Coordinator maps this to `Section::Custom("skills")`.
    pub section: String,
    /// Bug-monitor `EventKind` name: `tool` or `orchestration`.
    pub kind: String,
    /// Bug-monitor `Outcome` name: `ok`, `failed`, `observed`.
    pub outcome: String,
    pub operation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// Bug-monitor cause category name when failed, e.g. `tool`,
    /// `config`, `parse`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    pub detail: String,
}

pub trait MonitorSink {
    fn record(&mut self, event: MonitorEvent);
}

/// Sink that collects events in memory (tests, dry inspection, and
/// the coordinator bridge that forwards into the real bug monitor).
#[derive(Debug, Default)]
pub struct VecSink {
    pub events: Vec<MonitorEvent>,
}

impl MonitorSink for VecSink {
    fn record(&mut self, event: MonitorEvent) {
        self.events.push(event);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunReport {
    pub pipeline: String,
    pub order: Vec<String>,
    /// Node id -> output object keyed by port name.
    pub outputs: BTreeMap<String, Value>,
    pub events: Vec<MonitorEvent>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunFailure {
    pub pipeline: String,
    pub failed_node: String,
    pub error: SkillError,
    /// Nodes completed before the failure (each exactly once).
    pub completed: Vec<String>,
    pub outputs: BTreeMap<String, Value>,
    pub events: Vec<MonitorEvent>,
}

/// Validate a pipeline against the registry and produce a dry-run
/// plan. Collects *all* problems instead of stopping at the first:
/// duplicate nodes, unknown skills/ports, typed-port mismatches,
/// two edges into one input port, cycles, and required inputs not
/// satisfied by an edge, static input, or `runtime` (an object
/// keyed by node id, each value an object keyed by port name).
/// Nothing is executed.
pub fn validate_pipeline(
    registry: &Registry,
    pipeline: &Pipeline,
    runtime: &Value,
) -> Result<Plan, Vec<String>> {
    let mut errors: Vec<String> = Vec::new();
    let mut nodes: HashMap<&str, &PipelineNode> = HashMap::new();
    for node in &pipeline.nodes {
        if nodes.insert(node.id.as_str(), node).is_some() {
            errors.push(format!("duplicate node id '{}'", node.id));
        }
        if registry.get(&node.skill_id).is_none() {
            errors.push(format!("node '{}' uses unknown skill '{}'", node.id, node.skill_id));
        }
    }
    if pipeline.nodes.is_empty() {
        errors.push("pipeline has no nodes".to_string());
    }

    let mut fed_inputs: HashSet<(String, String)> = HashSet::new();
    let mut deps: HashMap<String, HashSet<String>> =
        pipeline.nodes.iter().map(|n| (n.id.clone(), HashSet::new())).collect();
    for edge in &pipeline.edges {
        let (Some(from), Some(to)) =
            (nodes.get(edge.from_node.as_str()), nodes.get(edge.to_node.as_str()))
        else {
            errors.push(format!(
                "edge {}:{} -> {}:{} names an unknown node",
                edge.from_node, edge.from_port, edge.to_node, edge.to_port
            ));
            continue;
        };
        if !fed_inputs.insert((edge.to_node.clone(), edge.to_port.clone())) {
            errors.push(format!(
                "input port '{}' of node '{}' is fed by more than one edge",
                edge.to_port, edge.to_node
            ));
        }
        deps.entry(edge.to_node.clone()).or_default().insert(edge.from_node.clone());
        let from_desc = registry.get(&from.skill_id).map(|s| s.descriptor());
        let to_desc = registry.get(&to.skill_id).map(|s| s.descriptor());
        if let (Some(fd), Some(td)) = (from_desc, to_desc) {
            match (fd.output_port(&edge.from_port), td.input_port(&edge.to_port)) {
                (None, _) => errors.push(format!(
                    "skill '{}' has no output port '{}'",
                    fd.id, edge.from_port
                )),
                (_, None) => errors.push(format!(
                    "skill '{}' has no input port '{}'",
                    td.id, edge.to_port
                )),
                (Some(out), Some(inp)) if !out.ty.feeds(inp.ty) => errors.push(format!(
                    "type mismatch: {}.{} is {} but {}.{} expects {}",
                    edge.from_node,
                    edge.from_port,
                    out.ty.as_str(),
                    edge.to_node,
                    edge.to_port,
                    inp.ty.as_str()
                )),
                _ => {}
            }
        }
    }

    for node in &pipeline.nodes {
        let Some(skill) = registry.get(&node.skill_id) else { continue };
        for port in &skill.descriptor().inputs {
            if !port.required {
                continue;
            }
            let fed = fed_inputs.contains(&(node.id.clone(), port.name.clone()))
                || node.static_input.get(&port.name).is_some()
                || runtime
                    .get(&node.id)
                    .and_then(|v| v.get(&port.name))
                    .is_some();
            if !fed {
                errors.push(format!(
                    "node '{}' required input '{}' is not fed by an edge, static input, or runtime input",
                    node.id, port.name
                ));
            }
        }
    }

    // Kahn topological sort; registration order breaks ties so the
    // plan is deterministic. Leftover nodes mean a cycle.
    let mut order: Vec<String> = Vec::new();
    let mut remaining: Vec<&PipelineNode> = pipeline.nodes.iter().collect();
    let mut done: HashSet<String> = HashSet::new();
    while !remaining.is_empty() {
        let ready: Vec<String> = remaining
            .iter()
            .filter(|n| {
                deps.get(&n.id)
                    .map(|d| d.iter().all(|dep| done.contains(dep)))
                    .unwrap_or(true)
            })
            .map(|n| n.id.clone())
            .collect();
        if ready.is_empty() {
            errors.push(format!(
                "pipeline has a cycle involving nodes: {}",
                remaining.iter().map(|n| n.id.as_str()).collect::<Vec<_>>().join(", ")
            ));
            break;
        }
        for id in &ready {
            done.insert(id.clone());
            order.push(id.clone());
        }
        remaining.retain(|n| !done.contains(&n.id));
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let mut steps = Vec::new();
    let (mut native_steps, mut engine_steps, mut descriptor_only_steps) = (0, 0, 0);
    for id in &order {
        let node = nodes[id.as_str()];
        let skill = registry.get(&node.skill_id).expect("validated");
        let d = skill.descriptor();
        if d.execution.is_native() {
            native_steps += 1;
        } else {
            engine_steps += 1;
        }
        if !skill.executable() {
            descriptor_only_steps += 1;
        }
        steps.push(PlanStep {
            node: id.clone(),
            skill_id: d.id.clone(),
            category: d.category.clone(),
            execution: d.execution.label(),
            executable: skill.executable(),
            tested: d.tested,
        });
    }
    Ok(Plan {
        pipeline: pipeline.name.clone(),
        order,
        steps,
        native_steps,
        engine_driven_steps: engine_steps,
        descriptor_only_steps,
    })
}

/// Dry-run: validate and return the plan. Executes nothing.
pub fn dry_run(registry: &Registry, pipeline: &Pipeline) -> Result<Plan, Vec<String>> {
    validate_pipeline(registry, pipeline, &json!({}))
}

fn cause_for(kind: &str) -> &'static str {
    match kind {
        "invalid_input" | "contract" => "parse",
        "descriptor_only" | "unknown_skill" => "config",
        "engine_refused" => "tool",
        _ => "internal",
    }
}

/// Execute a pipeline in topological order. Each node is dispatched
/// exactly once (diamond dependencies share the single upstream
/// output), a failure stops the run with downstream nodes never
/// dispatched, and every step emits monitor events to `sink` (also
/// collected into the report). Output objects must carry every
/// declared output port, or the step fails as a contract error.
pub fn run_pipeline(
    registry: &Registry,
    pipeline: &Pipeline,
    runtime: &Value,
    sink: &mut dyn MonitorSink,
) -> Result<RunReport, RunFailure> {
    let mut events: Vec<MonitorEvent> = Vec::new();
    let mut seq = 0u64;
    let mut emit = |events: &mut Vec<MonitorEvent>,
                    sink: &mut dyn MonitorSink,
                    kind: &str,
                    outcome: &str,
                    operation: &str,
                    node: Option<&str>,
                    cause: Option<&str>,
                    detail: String| {
        seq += 1;
        let event = MonitorEvent {
            seq,
            section: "skills".to_string(),
            kind: kind.to_string(),
            outcome: outcome.to_string(),
            operation: operation.to_string(),
            node: node.map(|s| s.to_string()),
            cause: cause.map(|s| s.to_string()),
            detail,
        };
        sink.record(event.clone());
        events.push(event);
    };

    let plan = match validate_pipeline(registry, pipeline, runtime) {
        Ok(plan) => plan,
        Err(errors) => {
            let error = SkillError::invalid_input(errors.join("; "));
            emit(
                &mut events, sink, "orchestration", "failed", "pipeline.validate", None,
                Some("parse"), format!("pipeline '{}' failed validation", pipeline.name),
            );
            return Err(RunFailure {
                pipeline: pipeline.name.clone(),
                failed_node: String::new(),
                error,
                completed: Vec::new(),
                outputs: BTreeMap::new(),
                events,
            });
        }
    };

    emit(
        &mut events, sink, "orchestration", "observed", "pipeline.start", None, None,
        format!("pipeline '{}' started with {} step(s)", pipeline.name, plan.order.len()),
    );

    let nodes: HashMap<&str, &PipelineNode> =
        pipeline.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut outputs: BTreeMap<String, Value> = BTreeMap::new();
    let mut completed: Vec<String> = Vec::new();

    for node_id in &plan.order {
        let node = nodes[node_id.as_str()];
        let skill = registry.get(&node.skill_id).expect("validated");
        let descriptor = skill.descriptor();

        // Assemble input: static, then runtime, then edge values.
        let mut input = Map::new();
        if let Some(obj) = node.static_input.as_object() {
            for (k, v) in obj {
                input.insert(k.clone(), v.clone());
            }
        }
        if let Some(obj) = runtime.get(node_id).and_then(Value::as_object) {
            for (k, v) in obj {
                input.insert(k.clone(), v.clone());
            }
        }
        for edge in pipeline.edges.iter().filter(|e| &e.to_node == node_id) {
            if let Some(value) =
                outputs.get(&edge.from_node).and_then(|o| o.get(&edge.from_port))
            {
                input.insert(edge.to_port.clone(), value.clone());
            }
        }
        let input = Value::Object(input);

        emit(
            &mut events, sink, "tool", "observed", &descriptor.id, Some(node_id), None,
            format!("step '{}' started", node_id),
        );
        let result = check_required_inputs(descriptor, &input)
            .and_then(|_| skill.execute(&input))
            .and_then(|output| {
                for port in &descriptor.outputs {
                    if output.get(&port.name).is_none() {
                        return Err(SkillError::new(
                            "contract",
                            format!(
                                "skill '{}' did not produce declared output '{}'",
                                descriptor.id, port.name
                            ),
                        ));
                    }
                }
                Ok(output)
            });

        match result {
            Ok(output) => {
                outputs.insert(node_id.clone(), output);
                completed.push(node_id.clone());
                emit(
                    &mut events, sink, "tool", "ok", &descriptor.id, Some(node_id), None,
                    format!("step '{}' finished", node_id),
                );
            }
            Err(error) => {
                emit(
                    &mut events, sink, "tool", "failed", &descriptor.id, Some(node_id),
                    Some(cause_for(&error.kind)),
                    format!("step '{}' failed: {}", node_id, error.kind),
                );
                emit(
                    &mut events, sink, "orchestration", "failed", "pipeline.finish", None,
                    Some(cause_for(&error.kind)),
                    format!(
                        "pipeline '{}' stopped at step '{}' after {} completed step(s)",
                        pipeline.name,
                        node_id,
                        completed.len()
                    ),
                );
                return Err(RunFailure {
                    pipeline: pipeline.name.clone(),
                    failed_node: node_id.clone(),
                    error,
                    completed,
                    outputs,
                    events,
                });
            }
        }
    }

    emit(
        &mut events, sink, "orchestration", "ok", "pipeline.finish", None, None,
        format!("pipeline '{}' finished all {} step(s)", pipeline.name, completed.len()),
    );
    Ok(RunReport { pipeline: pipeline.name.clone(), order: plan.order, outputs, events })
}

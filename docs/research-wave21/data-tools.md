# Wave 21 — DATA-DOCS: document/data agent tools research

Lane: `DATA-DOCS`. Deliverable: new native-Rust crate
`crates/agent-ext-data/` (added to workspace members). Research date:
2026-12-25. Method: upstream GitHub READMEs/licence statements via web
search; **patterns only — no upstream code, models, prompts or text
copied into this repo** (clean-room reimplementation in Rust).

## Upstream survey (licence-aware)

| Project | Repo | Licence (upstream) | What it does | Pattern taken | Pattern deliberately NOT taken |
|---|---|---|---|---|---|
| Docling | `docling-project/docling` | MIT (codebase; bundled/downloaded model weights carry their own licences, e.g. Apache-2.0) | Parses PDF/DOCX/PPTX/XLSX/HTML/EPUB/images/audio/… into one unified `DoclingDocument`; layout, reading order, table-structure recognition (TableFormer), OCR; exports Markdown/HTML/lossless JSON | One unified intermediate model every extractor produces and every consumer reads (`Table`/`Extracted`); table structure preserved (caption, header, span expansion) instead of flat text; Markdown + lossless JSON export from the same model | PDF layout/OCR/VLM models (weights, Python stack) — out of scope for a pure-Rust offline crate; no model is vendored or downloaded |
| MarkItDown | `microsoft/markitdown` | MIT | Lightweight Python converter to Markdown for LLM pipelines: PDF/Office/HTML, text formats CSV/JSON/XML, ZIP, EPUB; optional extras/plugins; warns it does I/O with the caller's privileges | Markdown-first output for LLM context (headings, pipe tables, escaping); CSV→Markdown table preserving all columns, BOM stripping, empty-row skipping, pipe/newline escaping; narrow, explicit entry points per format instead of one permissive `convert()` that fetches URLs/files | URL fetching / process-privilege I/O, Azure/LLM-vision cloud converters, plugin loading — this crate does no I/O at all; the caller owns files/URLs and their privileges |
| Unstructured | `Unstructured-IO/unstructured` | Apache-2.0 (open-source library; hosted platform/Transform API is commercial) | `partition()` detects type and routes to a format partitioner, returning typed elements (`Title`, `NarrativeText`, `Table`, …) with metadata (filename, parent heading, page, coordinates); chunking by title | Type detection + routing (`detect_format`/`extract_auto`); typed results with provenance and metadata instead of a bare string (`Extracted { source_name, format, tables, warnings }`); a table is its own element, kept intact | Layout/OCR inference models, telemetry, hosted API. Note for future adoption: upstream defaults/telemetry have changed between releases — pin versions if ever depended on (we do not depend on it) |
| DuckDB | `duckdb/duckdb` | MIT | Embedded in-process OLAP SQL engine; queries CSV/JSON/Parquet files directly (`read_csv`, `read_json_auto`), delimiter/header/type inference, `DESCRIBE`/`SUMMARIZE`, group-by aggregation, Markdown/CSV/JSON output modes | Schema inference + summarise (`Table::schema`/`profile`: type, nulls, distinct, min/max, examples); filter/project/sort/limit/distinct, group-by metrics, inner join; deterministic sorted aggregate output; CSV/JSON/Markdown renderers | A SQL parser/engine and the C++ dependency. Queries here are typed structs (`Query`/`Filter`/`Metric`), so there is no query-string injection surface and no FFI. Parquet/Arrow are future work, not claimed |

Licence conclusion: all four are permissive (MIT / Apache-2.0), so
even reuse would be lawful with notices — but this lane reimplemented
from behaviour/patterns in original Rust, so no third-party notice is
required for the new crate beyond the workspace's own
`MIT OR Apache-2.0`. The only dependencies are the workspace's existing
`serde`/`serde_json` (the latter with `preserve_order`, so JSON key
order = column order; that pulls in `indexmap`, already in the
workspace lockfile — MIT OR Apache-2.0). If a future wave vendors Docling/Unstructured
models or DuckDB itself, their licences/notices (and model-weight
licences) must be added then — that decision is explicitly deferred.

## What was built (`crates/agent-ext-data`)

Pure Rust, synchronous, offline, no subprocess/network/filesystem.

- **Extract** (`src/extract.rs`)
  - CSV/TSV: delimiter sniffing (`,` `;` tab `|`), RFC-4180 quoting
    (`""`, embedded delimiters/newlines), CRLF, UTF-8 BOM, optional
    header, blank-line skipping, ragged-row padding + warning,
    duplicate-header renaming (`a`, `a_2`) + warning.
  - JSON/NDJSON: array of objects (union of keys, nested objects
    flattened to dotted keys, arrays kept as compact-JSON text),
    array of arrays (text first row = header), object of record
    arrays → one table per array (+ scalar root table), NDJSON
    fallback. Native JSON types preserved — a JSON string `"42"`
    stays text.
  - XML: hand-written parser (attributes as `@attr`, CDATA, comments,
    processing instructions, entity decoding, repeated children joined
    or indexed); the best repeated-element group becomes the records.
    `<!ENTITY …>`/DOCTYPE internal subsets are **refused**
    (`DataError::ForbiddenEntity`) — no XXE/entity expansion, ever.
  - HTML: every `<table>` (nested included), `<caption>` as table
    name, `<th>` header detection, `colspan`/`rowspan` grid
    expansion, tag stripping, entity decoding; `<script>`/`<style>`
    content never reaches a cell.
  - `extract_auto`: extension first, then content sniffing.
  - Scalar typing for text formats is conservative: leading-zero IDs
    (`007`) and date-like strings stay text; `NaN`/`inf` never become
    numbers.
- **Schema / profile** (`src/lib.rs`): per-column inferred type
  (`null/bool/int/float/date/text/mixed`; int+float widens to float,
  anything else is honestly `mixed`), nullability/null count, distinct
  count (capped at 10 000, cap flagged), numeric min/max, max text
  length, examples; table profile with duplicate-row and null-cell
  counts.
- **Query** (`src/query.rs`): ANDed filters
  (`Eq Ne Gt Ge Lt Le Contains StartsWith IsNull NotNull In`, SQL-like
  null semantics), select, multi-key sort, distinct, offset/limit;
  group-by aggregation (`Count CountDistinct Sum Avg Min Max`, nulls
  ignored, no-numeric-input → `Null` not fake 0, deterministic key
  order); inner join (null keys never match, name collisions suffixed
  `_r`).
- **Report** (`src/report.rs`): `markdown_report` (shape, profile,
  inferred-schema table, preview with explicit truncation note),
  `extracted_to_markdown` (warnings first, then per-table reports),
  `table_to_markdown` (pipe/backslash/newline escaping),
  `table_to_csv`, `table_to_json` (types preserved; both round-trip
  through the extractors — tested).
- **Safety**: `Limits` (input bytes, rows, columns, cell chars, table
  count) fails closed with `DataError::TooLarge` instead of silently
  truncating; XML nesting capped; no I/O, no URL fetching.

## Honest scope / not claimed

- No PDF/DOCX/XLSX/EPUB/image/audio extraction, no OCR, no layout or
  table-structure ML — that is Docling/Unstructured territory and
  needs models this crate does not ship. HTML support is tables only
  (readability/full-page Markdown belongs to the web lane).
- No SQL, no Parquet/Arrow, no streaming: whole input is in memory,
  bounded by `Limits`. Suitable for agent-sized documents/tables, not
  a DuckDB replacement for gigabyte analytics.
- XML/HTML parsers are purpose-built subsets (well-formed XML;
  real-world table HTML), not full spec parsers — malformed XML is a
  parse error, not a repair attempt.

## Tests

`crates/agent-ext-data/tests/data_tools.rs` — 15 integration tests:
CSV typing/schema/profile, quoting/delimiter-sniff/BOM/ragged/duplicate
headers, no-header TSV + leading-zero IDs, JSON flatten/union keys,
object-of-arrays + NDJSON + array-of-arrays, XML records/attrs/
entities, XXE refusal, HTML caption/colspan/rowspan/script exclusion,
query filter/sort/select/limit/distinct/null semantics, group-by
metrics, join null-key semantics, Markdown escaping/truncation,
CSV+JSON round-trips, auto-detect + limits fail-closed, mixed-type
honesty.

Run: `cargo test -p agent-ext-data`

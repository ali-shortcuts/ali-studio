# Rust migration plan: maxrouter (TypeScript/JavaScript)

1 package, 79 source files (38321 lines), 152 test files, 0 UI files, grouped into 10 units.

| Ready | Caution | Blocked | Keep in source language |
| ---: | ---: | ---: | ---: |
| 5 | 4 | 1 | 0 |

## Start here

Check runtime dependencies and side effects before porting. Priority combines readiness, loops, tests and size. Test counts show direct runtime imports.

| # | Unit | Status | Next step | Lines | Priority | Readiness | Tests | Bridge | Main risks |
| ---: | --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| 1 | `src/core/` | ready | review | 37 | 61 | 84 | 1 | napi-rs | String offsets and slicing (2); Regex features the `regex` crate lacks (2); State outside the arguments (globals, environment) (3) |

### `src/core/`

37 lines in 1 file, full import wave 0, priority 61, readiness 84, bridge **napi-rs**.

- Leaf: imports no other unit.
- 1 test file imports it directly.
- String offsets and slicing x2: `src/core/version.mjs:37`, `src/core/version.mjs:56`
- Regex features the `regex` crate lacks x2: `src/core/version.mjs:37`, `src/core/version.mjs:56`
- State outside the arguments (globals, environment) x3: `src/core/version.mjs:73`, `src/core/version.mjs:74`, `src/core/version.mjs:76`
- URL and encoding APIs x2: `src/core/version.mjs:50`, `src/core/version.mjs:55`
- Exceptions x2: `src/core/version.mjs:49`, `src/core/version.mjs:54`
- JSON round-trips x1: `src/core/version.mjs:50`

## Why these picks, and what is left to decide

- `src/core/`: Pick 1 of 1: priority 61, readiness 84, 37 lines, status ready. Runtime wave 0. Review the flagged boundaries before recording.
  - Check for shared state on this path. Compare repeated calls and a fresh run.
  - 1 of 3 exports cannot cross the bridge as declared: `bridge` keeps it in the original and says why.
  - Look at `src/core/version.mjs:73`, `src/core/version.mjs:37`, `src/core/version.mjs:56`.
- `bin/`: Defer this unit until the checks below are resolved. Runtime wave 2. Check `src/browser/` first.
  - Runtime dependency `src/browser/`. `sanitizedBugRecord` is defined twice. Rename one export. If they are in separate files, you can bridge a file alone.
  - Runtime dependency `src/browser/`. Trace one entry through the cycle and test that boundary before splitting it.
  - Check for shared state on this path. Compare repeated calls and a fresh run.
  - Check for time or randomness on this path. Pin those inputs before recording.
  - Runtime dependency `src/browser/`. Compare arguments after each call as well as the return value.
  - No Rust crate is known for `@modelcontextprotocol/sdk`: find one, or port it first.
  - 3 of 21 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `src/browser/bug-monitor.mjs:1288`, `src/browser/diagnostics.mjs:116`, `bin/inspect-arena-menus.mjs:2133`, `bin/inspect-arena-menus.mjs:1711`, `src/browser/conversations.mjs:20`.
- `index.mjs`: Defer this unit until the checks below are resolved. Runtime wave 2. Check `src/browser/`, `src/core/` first.
  - Runtime dependency `src/browser/`. `sanitizedBugRecord` is defined twice. Rename one export. If they are in separate files, you can bridge a file alone.
  - Runtime dependency `src/browser/`. Verify the external package boundary before choosing a Rust replacement.
  - Runtime dependency `src/browser/`. Trace one entry through the cycle and test that boundary before splitting it.
  - Runtime dependency `src/browser/`. Check for shared state on this path. Compare repeated calls and a fresh run.
  - Check for time or randomness on this path. Pin those inputs before recording.
  - Runtime dependency `src/browser/`. Compare arguments after each call as well as the return value.
  - 1 of 3 exports cannot cross the bridge as declared: `bridge` keeps it in the original and says why.
  - Look at `src/browser/bug-monitor.mjs:1288`, `src/browser/diagnostics.mjs:116`, `src/browser/accounts.mjs:572`, `index.mjs:94`, `src/browser/conversations.mjs:20`.
- `integrations/deepseek-harness/`: Defer this unit until the checks below are resolved. Runtime wave 2. Check `src/browser/` first.
  - Runtime dependency `src/browser/`. `sanitizedBugRecord` is defined twice. Rename one export. If they are in separate files, you can bridge a file alone.
  - Runtime dependency `src/browser/`. Trace one entry through the cycle and test that boundary before splitting it.
  - Runtime dependency `src/browser/`. Check for shared state on this path. Compare repeated calls and a fresh run.
  - Check for time or randomness on this path. Pin those inputs before recording.
  - Runtime dependency `src/browser/`. Compare arguments after each call as well as the return value.
  - No Rust crate is known for `@deepseek-ai/dsh-llm`, `@deepseek-ai/schemastery`: find one, or port them first.
  - 14 of 23 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `src/browser/bug-monitor.mjs:1288`, `src/browser/diagnostics.mjs:116`, `src/browser/accounts.mjs:572`, `integrations/deepseek-harness/bridge.ts:666`, `src/browser/conversations.mjs:20`.
- `opencode2.mjs`: Defer this unit until the checks below are resolved. Runtime wave 3. Check `index.mjs`, `src/browser/` first.
  - Runtime dependency `src/browser/`. `sanitizedBugRecord` is defined twice. Rename one export. If they are in separate files, you can bridge a file alone.
  - Runtime dependency `src/browser/`. Verify the external package boundary before choosing a Rust replacement.
  - Runtime dependency `src/browser/`. Trace one entry through the cycle and test that boundary before splitting it.
  - Check for shared state on this path. Compare repeated calls and a fresh run.
  - Check for time or randomness on this path. Pin those inputs before recording.
  - Runtime dependency `src/browser/`. Compare arguments after each call as well as the return value.
  - 2 of 6 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `src/browser/bug-monitor.mjs:1288`, `src/browser/diagnostics.mjs:116`, `opencode2.mjs:247`, `opencode2.mjs:129`, `src/browser/conversations.mjs:20`.
- `src/browser/`: Defer this unit until the checks below are resolved. Runtime wave 1. The import cycle includes `src/doctor.mjs`. Check `src/core/` first.
  - `sanitizedBugRecord` is defined twice. Rename one export. If they are in separate files, you can bridge a file alone.
  - Trace one entry through the cycle and test that boundary before splitting it.
  - Check for shared state on this path. Compare repeated calls and a fresh run.
  - Check for time or randomness on this path. Pin those inputs before recording.
  - Compare arguments after each call as well as the return value.
  - No Rust crate is known for `@modelcontextprotocol/sdk`: find one, or port it first.
  - 54 of 442 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `src/browser/bug-monitor.mjs:1288`, `src/browser/diagnostics.mjs:116`, `src/browser/accounts.mjs:572`, `src/browser/accounts.mjs:81`, `src/browser/conversations.mjs:20`.

## Order by package

The full import wave includes type-only dependencies. Use the runtime plan under Start here for port order.

### 1. maxrouter (`.`, node, 152 test files)

| Full import wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `src/core/` | ready | 37 | 84 | napi-rs | String offsets and slicing (2); Regex features the `regex` crate lacks (2) |
| 1 | `src/browser/` | caution | 31456 | 0 | napi-rs | Regex features the `regex` crate lacks (219); String offsets and slicing (204) |
| 2 | `src/config.ts` | ready | 45 | 97 | napi-rs | Callback-shaped APIs (6) |
| 2 | `index.mjs` | ready | 336 | 68 | napi-rs | String offsets and slicing (4); Regex features the `regex` crate lacks (1) |
| 2 | `integrations/deepseek-harness/` | caution | 1266 | 3 | napi-rs | String offsets and slicing (6); Regex features the `regex` crate lacks (6) |
| 2 | `bin/` | caution | 2130 | 0 | napi-rs | String offsets and slicing (28); Regex features the `regex` crate lacks (28) |
| 2 | `scripts/` | blocked | 2476 | 0 | napi-rs | String offsets and slicing (80); Regex features the `regex` crate lacks (52) |
| 3 | `opencode.mjs` | ready | 20 | 100 | napi-rs | - |
| 3 | `opencode2.mjs` | caution | 545 | 50 | napi-rs | String offsets and slicing (7); Async and promises (66) |
| 4 | `src/plugin.ts` | ready | 10 | 100 | napi-rs | Callback-shaped APIs (1) |

## npm dependencies

| Package | Units | Rust | Fit | Note |
| --- | ---: | --- | --- | --- |
| `@modelcontextprotocol/sdk` | 2 | ? | unknown |  |
| `@deepseek-ai/dsh-llm` | 1 | ? | unknown |  |
| `@deepseek-ai/schemastery` | 1 | ? | unknown |  |
| `playwright-core` | 2 | chromiumoxide | partial | drives Chrome over CDP; the page API differs |

## Blocked

- `scripts/`: Uses dynamic code (eval, code built at runtime or computed imports).

## Risk guide

- **String offsets and slicing** (High): Rust slices strings at UTF-8 byte offsets that fall on character boundaries. Convert offsets from the source's indexing units as needed and test with non-ASCII text.
- **Regex features the `regex` crate lacks** (High): Lookaround, backreferences and the `y` flag are not in the `regex` crate. Use `fancy-regex` for those patterns, or rewrite them, and test them on non-ASCII text: `\w`, `\b` and case-insensitive matching differ between engines even where a pattern compiles. JS `/i` without `u` never matches a non-ASCII letter to an ASCII one, Rust `(?i)` does (`ſ` matches `s`, the Kelvin sign `K` matches `k`): write `(?i-u)` or compare with `eq_ignore_ascii_case`.
- **Regexes built at runtime** (High): Patterns come from data or config, in the original language's regex syntax. Rust regex syntax differs, so user-visible behavior can change. Pin it with tests on real patterns.
- **Dynamic code (eval, code built at runtime, computed import)** (High): eval, code built and run at runtime, and computed imports have no Rust equivalent. Keep this part in the original language or replace it with an explicit registry.
- **Dynamic typing** (Medium): Values whose shape is checked at runtime need an explicit Rust enum or `serde_json::Value`.
- **Insertion-ordered maps and object keys** (Medium): JS Map, Set and object keys keep insertion order. `HashMap` does not: use `indexmap` wherever order reaches output. With serde_json's `preserve_order`, `Map::remove` swaps the last key into the hole: use `shift_remove` for JS `delete`. Sort with `js::sort` when a comparator can return NaN: the order then depends on V8's algorithm.
- **Exceptions** (Low): Represent source exceptions with `Result`. Preserve the original exception type and message when errors cross the bridge.
- **Async and promises** (Medium): Promises become futures. Bridge with napi-rs `async fn` or `wasm-bindgen-futures`, or keep the async shell in JS and port the sync core.
- **Generators** (Medium): Lazy generators become iterators, or return a collected Vec across the bridge.
- **Class inheritance** (Medium): Class hierarchies become traits plus composition; `instanceof` checks become enums.
- **Reflection and prototypes** (Medium): Proxy, Reflect, Symbol and prototype tricks need a redesign, not a translation.
- **Callback-shaped APIs** (Medium): Function-typed parameters and methods cross the bridge on every call. Keep boundaries coarse: pass data in, get data out.
- **Number semantics** (Low): JS numbers are f64; bitwise ops truncate to i32; parseInt is lenient. Pick Rust integer types deliberately. Printing differs: `${n}` gives `1e+21`, `1e-7` and `0` for -0 where Rust's `{}` does not, so use `js::number_to_string`. `Math.round` rounds halves up (-2.5 gives -2), Rust's `round` away from zero: use `js::math_round`. `toFixed` rounds exact halves up ((2.5).toFixed(0) is "3"), Rust's `{:.0}` to even.
- **JSON round-trips** (Low): JSON.stringify key order and number formatting must match `serde_json` output if the result is user-visible.
- **Clock and random numbers** (Low): Results that depend on the time or on random numbers differ on every run, so a plain recording cannot pin them down. Record with `record --pin-clock` (TS/JS with the napi bridge, Python): `Date.now()`, `new Date()` and `Math.random` (`time.time`, `datetime.now` and `random`) then return fixed values during record, diff and gate, and the port reads the same ones from `src/port/pinned.rs` (`now_ms()`, `random()`, a documented mulberry32). Or pass the time and the seed in as parameters.
- **Intl and locale-aware strings** (High): `Intl.Segmenter`, `Intl.Collator`, `normalize` and the `toLocale*` methods run on the engine's ICU data. ICU4X (`icu_segmenter`, `icu_collator`, `icu_normalizer`) covers them, but engines still differ at the edges: V8 splits a katakana compound such as "ドラゴンクエスト" with its CJK dictionary where ICU4X keeps it whole. Record CJK, Thai and accented inputs, and list a difference you accept in `known-diffs.jsonl`.
- **Date parsing** (High): `Date.parse` and `new Date(string)` accept implementation-defined formats: V8 takes `Wed, 25 Nov 2026 10:00:00 GMT`, `May 1, 21` and `Wed Sep 1 2021 08:43:51 (Coordinated Universal Time)`, rolls `2026-02-30` over to 2 March, and reads a date-time without a zone in local time. No crate parses the same set. Port the formats the data really holds, and test them with a generator of date strings, not only the recorded cases: dates inside other encodings rarely come out of `record` or `fuzz`.
- **URL and encoding APIs** (Medium): `new URL` and `URLSearchParams` follow the WHATWG URL standard: the `url` crate does too (`host` with a default port dropped, IDNA to Punycode, `query_pairs` for `searchParams`). `atob` validates its input before decoding, `TextDecoder` replaces bad UTF-8 and drops a leading BOM, `btoa` takes Latin-1: port each exactly, and record malformed inputs.
- **State outside the arguments (globals, environment)** (Medium): A function that reads or changes a module, package or global variable, or reads the environment, does not depend on its arguments alone: a port owns a second copy of the variable (other code of the source module no longer sees its changes) and a recording holds this machine's value. `bridge` keeps such an export in the source language; port it together with the state, or pass the state in as a parameter.

## Whole app

Shape: **server**.

| Entry point | Kind | Found from |
| --- | --- | --- |
| `maxrouter`: `bin/maxrouter.mjs` | cli | package.json `bin` |
| `maxrouter-doctor`: `bin/maxrouter.mjs` | cli | package.json `bin` |
| `maxrouter-mcp`: `bin/maxrouter-mcp.mjs` | cli | package.json `bin` |
| `opencode-multiverse-auth`: `bin/opencode-multiverse-auth.mjs` | cli | package.json `bin` |
| `opencode-multiverse-auth-doctor`: `bin/opencode-multiverse-auth.mjs` | cli | package.json `bin` |
| `opencode-multiverse-mcp`: `bin/multiverse-mcp.mjs` | cli | package.json `bin` |
| `bin/inspect-arena-menus.mjs` | cli | `#!/usr/bin/env node` at bin/inspect-arena-menus.mjs:1 |
| `bin/inspect-controls.mjs` | cli | `#!/usr/bin/env node` at bin/inspect-controls.mjs:1 |
| `scripts/acceptance-matrix-report.mjs` | cli | `#!/usr/bin/env node` at scripts/acceptance-matrix-report.mjs:1 |
| `scripts/dsh-acceptance.mjs` | cli | `#!/usr/bin/env node` at scripts/dsh-acceptance.mjs:1 |
| `scripts/simulator-report.mjs` | cli | `#!/usr/bin/env node` at scripts/simulator-report.mjs:1 |
| `src/browser/confirmation.mjs` | server | `createServer(` at src/browser/confirmation.mjs:43 |

### Every dependency

| Dependency | Declared | Used by | Rust | Fit | Note |
| --- | --- | --- | --- | --- | --- |
| `@modelcontextprotocol/sdk` | yes | 2 | ? | unknown |  |
| `@deepseek-ai/dsh-llm` | no | 1 | ? | unknown |  |
| `@deepseek-ai/schemastery` | no | 1 | ? | unknown |  |
| `playwright-core` | yes | 2 | chromiumoxide | partial | drives Chrome over CDP; the page API differs |

### Pieces, in port order

- wave 0: `src/core/` (37 lines)
- wave 1: `src/browser/`, `src/doctor.mjs`, tangled: one piece (31456 lines)
- wave 2: `bin/` (2130 lines)
- wave 2: `index.mjs` (336 lines)
- wave 2: `integrations/deepseek-harness/` (1266 lines)
- wave 2: `scripts/` (2476 lines)
- wave 2: `src/config.ts` (45 lines)
- wave 3: `opencode.mjs` (20 lines)
- wave 3: `opencode2.mjs` (545 lines)
- wave 4: `src/plugin.ts` (10 lines)

### Decisions for the user

**D1** (shape): The app is a server, entered through maxrouter (bin/maxrouter.mjs), maxrouter-doctor (bin/maxrouter.mjs), maxrouter-mcp (bin/maxrouter-mcp.mjs), opencode-multiverse-auth (bin/opencode-multiverse-auth.mjs), opencode-multiverse-auth-doctor (bin/opencode-multiverse-auth.mjs), opencode-multiverse-mcp (bin/multiverse-mcp.mjs), bin/inspect-arena-menus.mjs, bin/inspect-controls.mjs, scripts/acceptance-matrix-report.mjs, scripts/dsh-acceptance.mjs, scripts/simulator-report.mjs, src/browser/confirmation.mjs. Port every entry point, in that shape?

> Yes: an axum front door (`app front-door`) takes the server over first

**D2** (error text): `app replay` compares the original's error messages (error bodies) byte for byte. Is their exact wording part of the contract (scripts or users match on it)?

> Keep it exact (the default) when anything reads the messages; otherwise record with `--error-bodies status-only`, so a case that fails with the original's exit code or status passes on other wording

**D3** (blocked scripts/): scripts/ is blocked: Uses dynamic code (eval, code built at runtime or computed imports). Rework that part in Rust, or keep the unit outside?

> Research the blocker first; then port it with the piece that uses it

**D4** (dependency @modelcontextprotocol/sdk): Which crate replaces @modelcontextprotocol/sdk (used by 2 units)?

> Research it against primary sources into rust/research/@modelcontextprotocol-sdk.md before porting what uses it

**D5** (dependency @deepseek-ai/dsh-llm): Which crate replaces @deepseek-ai/dsh-llm (used by 1 unit)?

> Research it against primary sources into rust/research/@deepseek-ai-dsh-llm.md before porting what uses it

**D6** (dependency @deepseek-ai/schemastery): Which crate replaces @deepseek-ai/schemastery (used by 1 unit)?

> Research it against primary sources into rust/research/@deepseek-ai-schemastery.md before porting what uses it

**D7** (dependency playwright-core): playwright-core maps to chromiumoxide only in part (used by 2 units; drives Chrome over CDP; the page API differs). Use it?

> Use chromiumoxide, and record cases for the behavior it does not cover

**D8** (tangled units): src/browser/, src/doctor.mjs import each other (31456 lines). Port them as one piece?

> Yes: one piece in wave 1, no glue between its parts


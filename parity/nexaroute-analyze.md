# Rust migration plan: nexaroute (Go)

1 package, 299 source files (83628 lines), 913 test files, 0 UI files, grouped into 62 units.

| Ready | Caution | Blocked | Keep in source language |
| ---: | ---: | ---: | ---: |
| 5 | 57 | 0 | 0 |

## Start here

Check runtime dependencies and side effects before porting. Priority combines readiness, loops, tests and size. Test counts show direct runtime imports.

| # | Unit | Status | Next step | Lines | Priority | Readiness | Tests | Bridge | Main risks |
| ---: | --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- |
| 1 | `internal/authz/` | ready | record | 80 | 90 | 100 | 30 | cgo | - |
| 2 | `internal/guardrail/` | ready | record | 92 | 75 | 81 | 0 | cgo | Regex features the `regex` crate lacks (1); Pointers and manual memory (1); Callback-shaped APIs (2) |
| 3 | `internal/retrysafety/` | ready | record | 142 | 62 | 89 | 0 | cgo | Pointers and manual memory (3); Null references (1) |
| 4 | `internal/feature/` | caution | review | 757 | 47 | 35 | 14 | cgo | Pointers and manual memory (14); String offsets and slicing (4); Hash iteration order (1) |
| 5 | `internal/taskprofile/` | ready | review | 708 | 56 | 70 | 17 | cgo | Pointers and manual memory (3); Hash iteration order (1); Callback-shaped APIs (1) |
| 6 | `internal/taskintel/` | ready | review | 136 | 77 | 99 | 3 | cgo | String offsets and slicing (1); Null references (1) |

### `internal/authz/`

80 lines in 1 file, full import wave 0, priority 90, readiness 100, bridge **cgo**.

- Leaf: imports no other unit.
- 30 test files import it directly.

### `internal/guardrail/`

92 lines in 1 file, full import wave 0, priority 75, readiness 81, bridge **cgo**.

- Leaf: imports no other unit.
- Regex features the `regex` crate lacks x1: `internal/guardrail/scan.go:4`
- Pointers and manual memory x1: `internal/guardrail/scan.go:20`
- Callback-shaped APIs x2: `internal/guardrail/scan.go:21`, `internal/guardrail/scan.go:68`
- Integer width and overflow x2: `internal/guardrail/scan.go:48`, `internal/guardrail/scan.go:74`
- Division and modulo x1: `internal/guardrail/scan.go:58`
- Null references x1: `internal/guardrail/scan.go:90`

### `internal/retrysafety/`

142 lines in 1 file, full import wave 0, priority 62, readiness 89, bridge **cgo**.

- Leaf: imports no other unit.
- Pointers and manual memory x3: `internal/retrysafety/retrysafety.go:148`, `internal/retrysafety/retrysafety.go:149`, `internal/retrysafety/retrysafety.go:164`
- Null references x1: `internal/retrysafety/retrysafety.go:145`

### `internal/feature/`

757 lines in 3 files, full import wave 0, priority 47, readiness 35, bridge **cgo**.

- Leaf: imports no other unit.
- 14 test files import it directly.
- Status caution: read its risks before you pick it.
- Pointers and manual memory x14: `internal/feature/extractor.go:22`, `internal/feature/extractor.go:23`, `internal/feature/extractor.go:28`
- String offsets and slicing x4: `internal/feature/extractor.go:143`, `internal/feature/extractor.go:342`, `internal/feature/extractor.go:366`
- Hash iteration order x1: `internal/feature/extractor.go:58`
- Dynamic typing x47: `internal/feature/extractor.go:78`, `internal/feature/extractor.go:149`, `internal/feature/extractor.go:156`
- Null references x7: `internal/feature/extractor.go:48`, `internal/feature/extractor.go:91`, `internal/feature/extractor.go:101`
- Division and modulo x2: `internal/feature/extractor.go:211`, `internal/feature/extractor.go:641`
- JSON round-trips x1: `internal/feature/extractor.go:4`

### `internal/taskprofile/`

708 lines in 4 files, full import wave 1, priority 56, readiness 70, bridge **cgo**.

- 17 test files import it directly.
- Imports `internal/feature/`: port it first, or port them together.
- Pointers and manual memory x3: `internal/taskprofile/analyzer.go:13`, `internal/taskprofile/analyzer.go:18`
- Hash iteration order x1: `internal/taskprofile/analyzer.go:449`
- Callback-shaped APIs x1: `internal/taskprofile/analyzer.go:452`
- Integer width and overflow x1: `internal/taskprofile/analyzer.go:407`

## Why these picks, and what is left to decide

- `internal/authz/`: Pick 1 of 6: priority 90, readiness 100, 80 lines, status ready. Runtime wave 0. Record representative inputs and expected outputs before porting.
- `internal/guardrail/`: Pick 2 of 6: priority 75, readiness 81, 92 lines, status ready. Runtime wave 0. Record representative inputs and expected outputs before porting.
  - Look at `internal/guardrail/scan.go:4`, `internal/guardrail/scan.go:20`.
- `internal/retrysafety/`: Pick 3 of 6: priority 62, readiness 89, 142 lines, status ready. Runtime wave 0. Record representative inputs and expected outputs before porting.
  - 7 of 12 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `internal/retrysafety/retrysafety.go:148`, `internal/retrysafety/retrysafety.go:149`, `internal/retrysafety/retrysafety.go:164`.
- `internal/feature/`: Pick 4 of 6: priority 47, readiness 35, 757 lines, status caution. Runtime wave 0. Review the flagged boundaries before recording.
  - Status caution: read its risks before you pick it.
  - 1 of 2 exports cannot cross the bridge as declared: `bridge` keeps it in the original and says why.
  - Look at `internal/feature/extractor.go:22`, `internal/feature/extractor.go:23`, `internal/feature/extractor.go:28`, `internal/feature/extractor.go:143`, `internal/feature/extractor.go:342`.
- `internal/taskprofile/`: Pick 5 of 6: priority 56, readiness 70, 708 lines, status ready. Runtime wave 1. Check `internal/feature/` first. Review the flagged boundaries before recording.
  - Runtime dependency `internal/feature/`. Review this dependency's risks before relying on it.
  - 2 of 4 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `internal/taskprofile/analyzer.go:13`, `internal/taskprofile/analyzer.go:18`, `internal/taskprofile/analyzer.go:449`.
- `internal/taskintel/`: Pick 6 of 6: priority 77, readiness 99, 136 lines, status ready. Runtime wave 2. Check `internal/taskprofile/` first. Review the flagged boundaries before recording.
  - Runtime dependency `internal/feature/`. Review this dependency's risks before relying on it.
  - 2 of 3 exports cannot cross the bridge as declared: `bridge` keeps them in the original and says why.
  - Look at `internal/taskintel/taskintel.go:211`.

## Order by package

The full import wave includes type-only dependencies. Use the runtime plan under Start here for port order.

### 1. github.com/ali-shortcuts/nexaroute (`.`, portable, 913 test files)

| Full import wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `internal/authz/` | ready | 80 | 100 | cgo | - |
| 0 | `internal/retrysafety/` | ready | 142 | 89 | cgo | Pointers and manual memory (3); Null references (1) |
| 0 | `internal/guardrail/` | ready | 92 | 81 | cgo | Regex features the `regex` crate lacks (1); Pointers and manual memory (1) |
| 0 | `internal/core/` | caution | 183 | 75 | cgo | Pointers and manual memory (18); Null references (9) |
| 0 | `internal/desktop/` | caution | 109 | 72 | cgo | Pointers and manual memory (5); Null references (25) |
| 0 | `internal/decision/providerstate/` | caution | 181 | 68 | cgo | Pointers and manual memory (16); String offsets and slicing (1) |
| 0 | `internal/budget/` | caution | 150 | 62 | cgo | Pointers and manual memory (7); Hash iteration order (1) |
| 0 | `internal/video/audio/` | caution | 187 | 60 | cgo | String offsets and slicing (4); Pointers and manual memory (3) |
| 0 | `internal/egress/` | caution | 269 | 53 | cgo | Pointers and manual memory (12); Null references (41) |
| 0 | `internal/video/composer/` | caution | 381 | 52 | cgo | Pointers and manual memory (8); Null references (44) |
| 0 | `internal/logging/` | caution | 278 | 47 | cgo | Pointers and manual memory (17); String offsets and slicing (1) |
| 0 | `internal/telemetry/` | caution | 256 | 46 | cgo | Pointers and manual memory (20); String offsets and slicing (2) |
| 0 | `internal/cache/` | caution | 397 | 42 | cgo | Pointers and manual memory (52); Null references (22) |
| 0 | `internal/usage/` | caution | 457 | 36 | cgo | Pointers and manual memory (38); Hash iteration order (7) |
| 0 | `internal/feature/` | caution | 757 | 35 | cgo | Pointers and manual memory (14); String offsets and slicing (4) |
| 0 | `internal/video/tts/` | caution | 301 | 32 | cgo | String offsets and slicing (9); Pointers and manual memory (6) |
| 0 | `internal/autopilot/` | caution | 725 | 25 | cgo | Pointers and manual memory (41); String offsets and slicing (3) |
| 0 | `internal/video/` | caution | 1071 | 25 | cgo | Pointers and manual memory (21); Regex features the `regex` crate lacks (1) |
| 0 | `internal/events/` | caution | 719 | 18 | cgo | Pointers and manual memory (26); String offsets and slicing (5) |
| 0 | `internal/health/` | caution | 863 | 17 | cgo | Pointers and manual memory (54); Hash iteration order (9) |
| 0 | `internal/scorecards/` | caution | 934 | 10 | cgo | Pointers and manual memory (29); Hash iteration order (9) |
| 0 | `internal/controlplane/` | caution | 1089 | 5 | cgo | Pointers and manual memory (56); Null references (145) |
| 0 | `internal/compat/` | caution | 2814 | 0 | cgo | Pointers and manual memory (45); String offsets and slicing (3) |
| 0 | `internal/secrets/` | caution | 2000 | 0 | cgo | Pointers and manual memory (50); String offsets and slicing (8) |
| 0 | `internal/securitystore/` | caution | 1903 | 0 | cgo | Pointers and manual memory (112); String offsets and slicing (8) |
| 1 | `internal/taskprofile/` | ready | 708 | 70 | cgo | Pointers and manual memory (3); Hash iteration order (1) |
| 1 | `internal/video/agent/` | caution | 278 | 55 | cgo | Pointers and manual memory (11); String offsets and slicing (4) |
| 1 | `internal/decision/remote/` | caution | 447 | 53 | cgo | Pointers and manual memory (42); String offsets and slicing (1) |
| 1 | `internal/sharedstate/` | caution | 397 | 48 | cgo | Pointers and manual memory (11); Hash iteration order (5) |
| 1 | `internal/video/render/` | caution | 385 | 47 | cgo | Pointers and manual memory (10); Null references (32) |
| 1 | `internal/video/cost/` | caution | 528 | 43 | cgo | Pointers and manual memory (56); Null references (53) |
| 1 | `internal/video/storage/` | caution | 290 | 43 | cgo | Pointers and manual memory (8); String offsets and slicing (2) |
| 1 | `cmd/videogen/` | caution | 492 | 36 | cgo | Pointers and manual memory (28); String offsets and slicing (2) |
| 1 | `internal/translate/` | caution | 973 | 20 | cgo | Pointers and manual memory (40); String offsets and slicing (3) |
| 1 | `internal/video/queue/` | caution | 795 | 6 | cgo | Pointers and manual memory (72); Hash iteration order (3) |
| 1 | `internal/eval/` | caution | 1672 | 0 | cgo | Pointers and manual memory (70); Hash iteration order (6) |
| 1 | `internal/protocol/canonical/` | caution | 4546 | 0 | cgo | Pointers and manual memory (298); String offsets and slicing (7) |
| 2 | `internal/taskintel/` | ready | 136 | 99 | cgo | String offsets and slicing (1); Null references (1) |
| 2 | `internal/breakersync/` | caution | 144 | 70 | cgo | Pointers and manual memory (6); Hash iteration order (1) |
| 2 | `internal/qualitygate/` | caution | 585 | 45 | cgo | Pointers and manual memory (14); Hash iteration order (2) |
| 2 | `internal/config/` | caution | 3724 | 0 | cgo | Pointers and manual memory (31); Hash iteration order (19) |
| 2 | `internal/nexaflow/` | caution | 7978 | 0 | cgo | Pointers and manual memory (504); Hash iteration order (44) |
| 2 | `internal/video/orchestrator/` | caution | 2232 | 0 | cgo | Pointers and manual memory (73); String offsets and slicing (5) |
| 2 | `internal/video/providers/` | caution | 1693 | 0 | cgo | Pointers and manual memory (104); String offsets and slicing (5) |
| 3 | `internal/virtualkeys/` | caution | 41 | 81 | cgo | Pointers and manual memory (7); Callback-shaped APIs (3) |
| 3 | `internal/transport/` | caution | 65 | 78 | cgo | Pointers and manual memory (6); Null references (13) |
| 3 | `internal/pricing/` | caution | 150 | 70 | cgo | Pointers and manual memory (6); Hash iteration order (1) |
| 3 | `internal/video/api/` | caution | 435 | 51 | cgo | Pointers and manual memory (33); Null references (29) |
| 3 | `internal/decision/` | caution | 1991 | 0 | cgo | Pointers and manual memory (54); String offsets and slicing (6) |
| 3 | `internal/providers/` | caution | 3401 | 0 | cgo | Pointers and manual memory (137); String offsets and slicing (36) |
| 4 | `internal/evallive/` | caution | 196 | 54 | cgo | Pointers and manual memory (13); Hash iteration order (2) |
| 4 | `internal/video/runtime/` | caution | 372 | 45 | cgo | Pointers and manual memory (17); Null references (63) |
| 4 | `internal/decision/jev/` | caution | 672 | 25 | cgo | Pointers and manual memory (42); String offsets and slicing (1) |
| 4 | `internal/decision/policy/` | caution | 1008 | 9 | cgo | Pointers and manual memory (16); String offsets and slicing (9) |
| 4 | `internal/providers/livecanary/` | caution | 1477 | 0 | cgo | Pointers and manual memory (69); String offsets and slicing (2) |
| 4 | `internal/router/` | caution | 992 | 0 | cgo | Pointers and manual memory (27); String offsets and slicing (10) |
| 5 | `internal/policysim/` | caution | 159 | 85 | cgo | Pointers and manual memory (2); String offsets and slicing (1) |
| 5 | `internal/route/` | caution | 313 | 56 | cgo | Pointers and manual memory (13); Hash iteration order (8) |
| 5 | `internal/probe/` | caution | 801 | 32 | cgo | Pointers and manual memory (43); Hash iteration order (1) |
| 6 | `internal/privacyaudit/` | caution | 331 | 67 | cgo | Pointers and manual memory (19); Null references (9) |
| 6 | `internal/httpapi/` | caution | 18173 | 0 | cgo | Pointers and manual memory (997); String offsets and slicing (59) |
| 7 | `cmd/gateway/` | caution | 8710 | 0 | cgo | Pointers and manual memory (263); String offsets and slicing (39) |

## Go modules dependencies

| Package | Units | Rust | Fit | Note |
| --- | ---: | --- | --- | --- |
| `github.com/coreos/go-oidc/v3/oidc` | 2 | ? | unknown |  |
| `go.etcd.io/bbolt` | 1 | ? | unknown |  |
| `go.etcd.io/bbolt/errors` | 1 | ? | unknown |  |
| `golang.org/x/oauth2` | 1 | ? | unknown |  |
| `github.com/jackc/pgx/v5/stdlib` | 5 | sqlx, tokio-postgres | good |  |
| `github.com/jackc/pgx/v5/pgconn` | 2 | sqlx, tokio-postgres | good |  |
| `github.com/redis/go-redis/v9` | 2 | redis | good |  |

## Risk guide

- **String offsets and slicing** (High): Rust slices strings at UTF-8 byte offsets that fall on character boundaries. Convert offsets from the source's indexing units as needed and test with non-ASCII text.
- **Regex features the `regex` crate lacks** (High): Lookaround, backreferences and the `y` flag are not in the `regex` crate. Use `fancy-regex` for those patterns, or rewrite them, and test them on non-ASCII text: `\w`, `\b` and case-insensitive matching differ between engines even where a pattern compiles. JS `/i` without `u` never matches a non-ASCII letter to an ASCII one, Rust `(?i)` does (`ſ` matches `s`, the Kelvin sign `K` matches `k`): write `(?i-u)` or compare with `eq_ignore_ascii_case`.
- **Dynamic typing** (Medium): Values whose shape is checked at runtime need an explicit Rust enum or `serde_json::Value`.
- **Exceptions** (Low): Represent source exceptions with `Result`. Preserve the original exception type and message when errors cross the bridge.
- **Reflection and prototypes** (Medium): Proxy, Reflect, Symbol and prototype tricks need a redesign, not a translation.
- **Callback-shaped APIs** (Medium): Function-typed parameters and methods cross the bridge on every call. Keep boundaries coarse: pass data in, get data out.
- **JSON round-trips** (Low): JSON.stringify key order and number formatting must match `serde_json` output if the result is user-visible.
- **Integer width and overflow** (Medium): Python ints never overflow; C, Go and Java ints wrap or are undefined on overflow. Pick i64, i128 or a bignum crate deliberately, and use wrapping_* where the source wraps.
- **Division and modulo** (Medium): Go integer `/` and `%` truncate toward zero and the remainder takes the sign of the dividend, like Rust: do not add a floor correction or switch to `div_euclid`, each changes some results when an operand is negative. An integer zero divisor panics in Go: return `Err`, since `wrapping_div` panics on it too. The most negative value divided by -1 wraps to itself and its remainder is 0, where Rust panics: use `wrapping_div` and `wrapping_rem` at the source's width (`i8` for `int8`, `i32` for `int32`, and `i64` for `int`, or `i32` on a 32-bit target). Float division by zero gives an infinity or NaN, as in Rust.
- **Hash iteration order** (High): Set and map iteration order comes from the source language's hash function. A port cannot reproduce it: sort before output, or make the order part of the contract.
- **Pointers and manual memory** (High): Pointer arithmetic and manual memory become slices, indices and owned types. Code that exposes pointers across the boundary needs `unsafe`, isolated and explained.
- **Concurrency** (Medium): Threads, goroutines and locks need a design in Rust (channels, Send/Sync), not a line-by-line translation; keep concurrency in the caller where possible.
- **Null references** (Medium): Any reference may be null in the source: decide per parameter whether it is `Option` and what null means, instead of mapping every value to `Option`.
- **Clock and random numbers** (Low): Results that depend on the time or on random numbers differ on every run, so a recording cannot pin them down, and `record` cannot fix the clock or the seed of a Go original. `bridge` keeps a function that takes nothing and reads the clock or randomness in Go, since its one recorded case is one moment. For the others, pass the time and the seed in as parameters, so the same arguments give the same result in the original and in the port.
- **State outside the arguments (globals, environment)** (Medium): A function that reads or changes a module, package or global variable, or reads the environment, does not depend on its arguments alone: a port owns a second copy of the variable (other code of the source module no longer sees its changes) and a recording holds this machine's value. `bridge` keeps such an export in the source language; port it together with the state, or pass the state in as a parameter.

# Rust migration plan: mr-scanner (Kotlin)

3 packages, 46 source files (5809 lines), 11 test files, 0 UI files, grouped into 18 units.

| Ready | Caution | Blocked | Keep in source language |
| ---: | ---: | ---: | ---: |
| 11 | 5 | 2 | 0 |

> 3 files had parse errors: units that hold one have partial results, and are marked caution unless they were already blocked or kept.

## Start here

No unit is a safe first port yet. See the blocked units and dependencies below.

## Order by package

The full import wave includes type-only dependencies. Use the runtime plan under Start here for port order.

### 1. app (`app`, portable, 0 test files)

| Full import wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 2 | `app/src/main/java/com/mrscanner/omega/network/` | blocked | 134 | 23 | JNI | String offsets and slicing (3); Null references (8) |
| 8 | `app/src/main/java/com/mrscanner/omega/` | blocked | 879 | 0 | JNI | String offsets and slicing (4); Integer width and overflow (15) |

### 2. cli (`cli`, portable, 0 test files)

| Full import wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 8 | `cli/src/main/kotlin/com/mrscanner/omega/cli/` | caution | 46 | 94 | JNI | Concurrency (1); State outside the arguments (globals, environment) (1) |

### 3. core (`core`, portable, 11 test files)

| Full import wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `core/src/main/kotlin/com/mrscanner/omega/core/metrics/` | ready | 23 | 82 | JNI | String offsets and slicing (2); Integer width and overflow (5) |
| 0 | `core/src/main/kotlin/com/mrscanner/omega/core/settings/` | ready | 77 | 79 | JNI | Integer width and overflow (6); Null references (3) |
| 0 | `core/src/main/kotlin/com/mrscanner/omega/core/fingerprint/` | ready | 389 | 55 | JNI | String offsets and slicing (3); Integer width and overflow (19) |
| 0 | `core/src/main/kotlin/com/mrscanner/omega/core/apkanalyzer/` | caution | 486 | 39 | JNI | String offsets and slicing (7); Null references (25) |
| 1 | `core/src/main/kotlin/com/mrscanner/omega/core/network/` | caution | 2352 | 0 | JNI | String offsets and slicing (1); Integer width and overflow (98) |
| 2 | `core/src/main/kotlin/com/mrscanner/omega/core/model/` | ready | 38 | 91 | JNI | Null references (4); Clock and random numbers (2) |
| 2 | `core/src/main/kotlin/com/mrscanner/omega/core/update/` | ready | 32 | 86 | JNI | Null references (3); Concurrency (2) |
| 2 | `core/src/main/kotlin/com/mrscanner/omega/core/intelligence/` | ready | 53 | 84 | JNI | String offsets and slicing (2); Callback-shaped APIs (8) |
| 2 | `core/src/main/kotlin/com/mrscanner/omega/core/eventbus/` | ready | 23 | 83 | JNI | Class inheritance (9); Concurrency (2) |
| 3 | `core/src/main/kotlin/com/mrscanner/omega/core/security/` | ready | 26 | 98 | JNI | Callback-shaped APIs (1); Global and app state (1) |
| 3 | `core/src/main/kotlin/com/mrscanner/omega/core/db/` | ready | 372 | 56 | JNI | Callback-shaped APIs (14); Null references (13) |
| 4 | `core/src/main/kotlin/com/mrscanner/omega/core/export/` | ready | 47 | 100 | JNI | - |
| 5 | `core/src/main/kotlin/com/mrscanner/omega/core/scheduler/` | caution | 404 | 32 | JNI | String offsets and slicing (13); Integer width and overflow (29) |
| 6 | `core/src/main/kotlin/com/mrscanner/omega/core/cli/` | ready | 76 | 82 | JNI | String offsets and slicing (2); Callback-shaped APIs (2) |
| 7 | `core/src/main/kotlin/com/mrscanner/omega/core/cli/commands/` | caution | 352 | 35 | JNI | String offsets and slicing (11); Class inheritance (20) |

## Maven dependencies

| Package | Units | Rust | Fit | Note |
| --- | ---: | --- | --- | --- |
| `android.content` | 2 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.net` | 2 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.os` | 2 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.app` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.graphics` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.provider` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.telephony` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.util` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.view` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `android.widget` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `androidx.appcompat` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `androidx.core` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `androidx.work` | 1 | - | none | The Android framework is the platform the port runs under, not a library it replaces. |
| `okhttp3.Request` | 2 | ? | unknown |  |
| `okhttp3.ConnectionPool` | 1 | ? | unknown |  |
| `okhttp3.MediaType` | 1 | ? | unknown |  |
| `okhttp3.OkHttpClient` | 1 | ? | unknown |  |
| `okhttp3.RequestBody` | 1 | ? | unknown |  |
| `kotlinx.coroutines` | 8 | tokio, rayon | partial | suspend functions stay in Kotlin in phase 1 |
| `kotlinx.serialization` | 3 | serde, serde_json | good | Kotlinx serialization maps to serde |

## Blocked

- `app/src/main/java/com/mrscanner/omega/`: `android.app` has no Rust equivalent.
- `app/src/main/java/com/mrscanner/omega/network/`: `android.content` has no Rust equivalent.

## Risk guide

- **String offsets and slicing** (High): Rust slices strings at UTF-8 byte offsets that fall on character boundaries. Convert offsets from the source's indexing units as needed and test with non-ASCII text.
- **Dynamic typing** (Medium): Values whose shape is checked at runtime need an explicit Rust enum or `serde_json::Value`.
- **Exceptions** (Low): Represent source exceptions with `Result`. Preserve the original exception type and message when errors cross the bridge.
- **Class inheritance** (Medium): Class hierarchies become traits plus composition; `instanceof` checks become enums.
- **Reflection and prototypes** (Medium): Proxy, Reflect, Symbol and prototype tricks need a redesign, not a translation.
- **Callback-shaped APIs** (Medium): Function-typed parameters and methods cross the bridge on every call. Keep boundaries coarse: pass data in, get data out.
- **Integer width and overflow** (Medium): Python ints never overflow; C, Go and Java ints wrap or are undefined on overflow. Pick i64, i128 or a bignum crate deliberately, and use wrapping_* where the source wraps.
- **Division and modulo** (Medium): Kotlin integer `/` and `%` truncate toward zero and the remainder takes the sign of the dividend, like Rust: do not add a floor correction or switch to `div_euclid`, each changes some results when an operand is negative. An integer zero divisor throws ArithmeticException: return `Err`, since `wrapping_div` panics on it too. `MIN_VALUE / -1` wraps to `MIN_VALUE` and `MIN_VALUE % -1` is 0, where Rust panics: use `wrapping_div` and `wrapping_rem` at the source's width (`i32` for an int, short or byte, since Java and Kotlin divide those as int, and `i64` for a long). Float division by zero gives an infinity or NaN, as in Rust.
- **Concurrency** (Medium): Threads, goroutines and locks need a design in Rust (channels, Send/Sync), not a line-by-line translation; keep concurrency in the caller where possible.
- **Null references** (Medium): Any reference may be null in the source: decide per parameter whether it is `Option` and what null means, instead of mapping every value to `Option`.
- **Clock and random numbers** (Low): Results that depend on the time or on random numbers differ on every run, so a recording cannot pin them down, and `record` cannot fix the clock or the seed of a Kotlin original. `bridge` keeps a function that takes nothing and reads the clock or randomness in Kotlin, since its one recorded case is one moment. For the others, pass the time and the seed in as parameters, so the same arguments give the same result in the original and in the port.
- **State outside the arguments (globals, environment)** (Medium): A function that reads or changes a module, package or global variable, or reads the environment, does not depend on its arguments alone: a port owns a second copy of the variable (other code of the source module no longer sees its changes) and a recording holds this machine's value. `bridge` keeps such an export in the source language; port it together with the state, or pass the state in as a parameter.
- **Global and app state** (Medium): The result depends on state the running app owns: a singleton reached through a static accessor (`LocaleManager.instance()`, `getInstance()`) or a static field that changes. A port has no such state to read, so `bridge` keeps a function that reads it, directly or through the unit's other functions, in the original. Port the pure part with that state as parameters (the locale, the visitor id) and leave the read in the caller.

# Ali Studio scripting (sandboxed Rhai)

Automation scripts for batch rename, timeline operations and
batch-queue jobs. Engine: **Rhai 1.27** — pure Rust
(MIT OR Apache-2.0). Lua via mlua was tested and also builds,
but vendored Lua is C code; Ali Studio stays all-Rust, so Rhai
is the engine. Rhai syntax is Rust/JS-like; the full language
reference is at <https://rhai.rs/book/>.

## Safety model

- **Sandboxed:** the script can only call the host API below.
  There is no file, process, network or environment access —
  functions like `open_file` simply do not exist.
- **Transactional:** the script runs on a clone of the project
  (and batch queue). Any error discards the clone; nothing is
  half-applied.
- **Dry-run by default** on CLI and MCP: you get the op list
  and log, nothing is written. Applying writes only to a
  caller-named output project that must differ from the input
  (the input file is never overwritten). In the GUI, Apply
  pushes an undo snapshot first.
- **Limits:** source ≤ 256 KiB, operation cap (default
  2,000,000), wall-clock cap (default 5 s, max 30 s),
  string/array/map/call-depth caps, log ≤ 1,000 lines,
  host mutations ≤ 10,000, return value ≤ 64 KiB.
- **Deterministic:** no clock or random access.

## Run it

```sh
# Dry-run (default): prints JSON {log, ops, return_value, ...}
ali-studio script rename.rhai --project in.aliproject

# Apply to a NEW project file
ali-studio script rename.rhai --project in.aliproject \
    --out-project out.aliproject --apply

# With a batch queue (enables batch_add)
ali-studio script jobs.rhai --project in.aliproject \
    --out-project out.aliproject --queue queue.json --apply
```

MCP tool: `script` with `{source | script_file, project_path,
out_project_path, queue_path, dry_run}`.
GUI: **Script** tab — editor, examples, Dry-run, Apply.

## Host API

Indices are `(track, item)` as shown by `clips()`.
Move/delete/split shift later item indices: collect first or
iterate in reverse.

| Function | Returns | Notes |
|---|---|---|
| `log(msg)` / `warn(msg)` | — | captured log, shown in result |
| `project_info()` | `#{name, fps, tracks, clips, duration_frames}` | |
| `clips()` | array of `#{track, item, kind, name, source, start_frame, duration_frames, speed, enabled}` | snapshot |
| `media()` | array of `#{index, path, kind, duration_ms}` | `duration_ms` −1 = unknown |
| `rename_clip(track, item, name)` | — | 1–200 chars |
| `trim_clip(track, item, head, tail)` | — | frames; core bounds apply |
| `move_clip(from, item, to, frame)` | — | insert mode |
| `split_clip(track, item, offset_frames)` | new item index | |
| `delete_clip(track, item)` | — | ripple delete |
| `set_clip_enabled(track, item, bool)` | — | |
| `set_clip_speed(track, item, x)` | — | 0.1–10 |
| `add_marker(frame, comment)` | — | |
| `set_media_path(index, path)` | — | relabel/relink only; never touches files on disk |
| `batch_add(id, kind, spec)` | — | kind `pipeline\|shape\|decorate\|project`; needs `--queue` |
| `frames(seconds)` / `seconds(frames)` | number | project fps |
| `pad(n, width)` | string | zero-pad, e.g. `pad(3, 2)` → `"03"` |

Locked tracks refuse clip mutations. Host refusals raise a
script error naming the op; the transaction still only commits
on overall success. The script's final expression is returned
as `return_value`.

## Examples

Batch rename (the headline case):

```rhai
let all = clips();
let n = 0;
for i in 0..all.len {
    let c = all[i];
    if c.kind == "video" {
        n += 1;
        rename_clip(c.track, c.item, "scene_" + pad(n, 2) + "_" + c.name);
    }
}
log("renamed " + n + " clip(s)");
n
```

Markers at every clip start:

```rhai
let all = clips();
for i in 0..all.len {
    add_marker(all[i].start_frame, all[i].name);
}
project_info()
```

Queue a batch job per clip:

```rhai
let all = clips();
for i in 0..all.len {
    batch_add("job-" + i, "shape", #{ shape: "shorts" });
}
```

## Not available (by design)

File read/write, renaming files on disk, process execution,
network, environment variables, rendering/export triggers
(queue a batch job instead — the batch runner owns progress,
cancel and resume), and shape execution.

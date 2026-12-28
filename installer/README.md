# Installing unified — v0.1

One native Rust binary with seven native sections: gateway,
orchestration, website models, media, news, scanner, and Telegram —
plus skills, agent brain, and a shared bug monitor. The shipped
product is **English only**. Final v0.1 published 2026-12-28.

> `unified` is a working name. OMNIX is a separate tool and is not
> part of this project. Linux asset: 24,568,831 B. Windows setup:
> 19,831,937 B, unsigned, not yet proven on real Windows.

## Linux

```sh
tar -xzf unified-v0.1-linux-x86_64.tar.gz
cd unified-v0.1-linux-x86_64
./install.sh            # per-user install, default prefix ~/.local, no root
```

The installer creates only these paths under the prefix and records every
one of them in `share/unified/manifest.txt`:

| Path | What it is |
|---|---|
| `bin/unified` | The binary |
| `share/unified/README.md` | This guide |
| `share/unified/uninstall.sh` | Complete uninstaller |
| `share/unified/config/unified.json` | Default config (built-in echo provider, port 8787) |
| `share/unified/data/` | Runtime home: logs, memory, TLS, bug monitor, browser profile |
| `share/unified/manifest.txt` | Exact list of everything the install created |

On upgrade, a previous install in the same prefix is removed first so no
stale file survives, but your `config/` and `data/` (settings, admin
token, memory, logs, browser profile) are preserved and restored into
the new install. The old wipe-everything-on-upgrade behaviour was
dropped by design: it destroyed user state on every reinstall. Complete
removal is the uninstaller's job (below), and it still removes
everything. A `bin/unified` that this installer did not create is never
overwritten.

## Windows

Run `unified-v0.1-windows-x86_64-setup.exe`. It installs per-user to
`%LOCALAPPDATA%\unified` (no admin rights needed), in English, with
Start-menu shortcuts and an entry in Settings → Apps:

| Path | What it is |
|---|---|
| `unified.exe` | The binary |
| `README.md` | This guide |
| `config\unified.json` | Default config (kept, not overwritten, on reinstall) |
| `data\` | Runtime home: logs, memory, TLS, bug monitor, browser profile |
| `uninstall.exe` | Complete uninstaller |

The setup is unsigned, so Windows SmartScreen may warn on first run;
only run it if its SHA256 matches `SHA256SUMS.txt`.

## First run

```sh
unified doctor     # health checks for all six sections (--json for JSON)
unified chat hello # gateway chat via the built-in echo provider (echo-1)
unified serve      # gateway on http://127.0.0.1:8787
unified mcp        # MCP server on stdio
unified sites      # website-model sites and their honest state
unified            # help: every command
```

On Linux, keep the data home inside the install tree so uninstall
removes it too:

```sh
export UNIFIED_HOME="$HOME/.local/share/unified/data"
export PATH="$HOME/.local/bin:$PATH"
```

On Windows the binary finds `config\unified.json` and `data\` beside
itself, so no environment variable or PATH change is needed.

Website models use **one browser, one tab per site**, with a persistent
profile. If a site asks for sign-in or verification, complete it yourself
in that same tab; the tool never bypasses verification or signs in for
you. Unmapped sites fail closed.

## Uninstall — removes everything

Linux:

```sh
"$HOME/.local/share/unified/uninstall.sh" --yes
```

Windows: uninstall from Settings → Apps, or run `uninstall.exe` in the
install folder.

Uninstall removes everything the tool created in its install tree:
binary, config, data/logs/memory, certificates, bug monitor, browser
profile, shortcuts, and its own registry entries (Windows). Nothing of
unified is left behind. Do not store personal files in the install
folder; it is removed as a whole. Files you deliberately pointed
elsewhere (a custom `UNIFIED_HOME` or profile directory) are not
touched.

If the whole Linux prefix was moved after install, the uninstaller
detects that the manifest records the old location, rebases the owned
paths onto the new location, and still removes everything (a recorded
binary hash must match, so a foreign or replaced `bin/unified` is
never deleted). If the original install still exists — a copy or a
partial move — or an owned path cannot be removed, uninstall refuses
or fails with an explicit error naming what remains; it never claims
complete removal while `bin/unified` or the tree is still there.

## Honest state

Version is exactly **v0.1**. The Linux install/uninstall flow is proven;
the Windows setup is built but its install/run/complete-uninstall proof
on real Windows is still pending. Full details: `README.md` and
`docs/USER-GUIDE-EN.md` in the source tree.

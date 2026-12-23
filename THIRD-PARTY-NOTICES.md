# Third-Party Notices

This project is licensed under MIT OR Apache-2.0; see `LICENSE-MIT`
and `LICENSE-APACHE` in the repository root.

## Bundled asset

| Asset | Licence | Notice |
| --- | --- | --- |
| Liberation Sans (`crates/ali-studio/assets/LiberationSans-Regular.ttf`) | SIL Open Font License 1.1 (OFL-1.1) | Copyright (c) 2012 Red Hat, Inc. with Reserved Font Name Liberation. Digitized data copyright (c) 2010 Google Corporation with Reserved Font Arimo, Tinos and Cousine. Full text: `crates/ali-studio/assets/OFL.txt`. Any copy or bundle that includes the font must also include that copyright notice and licence text. |

No other vendored third-party source code or binary asset was found in
the audited source tree. External engines such as FFmpeg and Blender
are detected on the user's machine and driven as subprocesses; they
are not bundled or redistributed by this project, and their own
licences apply to the user's installation. If an external engine or
model is ever bundled, its licence and notices must be added here
and shipped in the package before release.

## Rust dependencies

The table below lists every registry package pinned in `Cargo.lock`
(110 packages; the workspace's own crates are not listed). It
includes transitive, build-time and platform-specific packages, so
not every entry is present in every shipped binary. Licence
expressions are taken from each package's published Cargo metadata.
Regenerate this table whenever `Cargo.lock` changes, and ship it
together with `LICENSE-MIT`, `LICENSE-APACHE` and the font licence
in every binary package (Linux tarball and Windows installer).

Licence-expression summary:

- `MIT OR Apache-2.0`: 69
- `MIT`: 14
- `Apache-2.0 OR MIT`: 7
- `Apache-2.0`: 3
- `BSD-2-Clause OR Apache-2.0 OR MIT`: 2
- `CDLA-Permissive-2.0`: 2
- `ISC`: 2
- `(MIT OR Apache-2.0) AND Unicode-3.0`: 1
- `Apache-2.0 / MIT`: 1
- `Apache-2.0 AND ISC`: 1
- `Apache-2.0 OR ISC OR MIT`: 1
- `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT`: 1
- `BSD-3-Clause`: 1
- `CC0-1.0`: 1
- `MIT OR Apache-2.0 OR LGPL-2.1-or-later`: 1
- `MIT/Apache-2.0`: 1
- `MPL-2.0+`: 1
- `Unlicense OR MIT`: 1

| Package | Version | Licence |
| --- | --- | --- |
| ab_glyph | 0.2.33 | Apache-2.0 |
| ab_glyph_rasterizer | 0.1.10 | Apache-2.0 |
| ahash | 0.8.17 | MIT OR Apache-2.0 |
| atomic-waker | 1.1.2 | Apache-2.0 OR MIT |
| autocfg | 1.5.2 | Apache-2.0 OR MIT |
| base64 | 0.22.1 | MIT OR Apache-2.0 |
| bitflags | 2.13.2 | MIT OR Apache-2.0 |
| bumpalo | 3.20.4 | MIT OR Apache-2.0 |
| bytes | 1.12.2 | MIT |
| castaway | 0.2.4 | MIT |
| cc | 1.15.0 | MIT OR Apache-2.0 |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 |
| compact_str | 0.10.0 | MIT |
| const-random | 0.1.20 | MIT OR Apache-2.0 |
| const-random-macro | 0.1.18 | MIT OR Apache-2.0 |
| crunchy | 0.2.4 | MIT |
| deranged | 0.5.9 | MIT OR Apache-2.0 |
| equivalent | 1.0.3 | Apache-2.0 OR MIT |
| find-msvc-tools | 0.1.18 | MIT OR Apache-2.0 |
| fnv | 1.0.7 | Apache-2.0 / MIT |
| futures-core | 0.3.34 | MIT OR Apache-2.0 |
| futures-sink | 0.3.34 | MIT OR Apache-2.0 |
| futures-task | 0.3.34 | MIT OR Apache-2.0 |
| futures-util | 0.3.34 | MIT OR Apache-2.0 |
| getrandom | 0.2.17 | MIT OR Apache-2.0 |
| getrandom | 0.4.4 | MIT OR Apache-2.0 |
| h2 | 0.4.21 | MIT |
| hashbrown | 0.17.2 | MIT OR Apache-2.0 |
| http | 1.6.0 | MIT OR Apache-2.0 |
| indexmap | 2.15.0 | Apache-2.0 OR MIT |
| itoa | 1.0.19 | MIT OR Apache-2.0 |
| js-sys | 0.3.107 | MIT OR Apache-2.0 |
| libc | 0.2.192 | MIT OR Apache-2.0 |
| memchr | 2.8.4 | Unlicense OR MIT |
| mio | 1.2.6 | MIT |
| num-conv | 0.2.2 | MIT OR Apache-2.0 |
| num-traits | 0.2.19 | MIT OR Apache-2.0 |
| once_cell | 1.21.4 | MIT OR Apache-2.0 |
| owned_ttf_parser | 0.25.3 | Apache-2.0 |
| pem | 3.0.6 | MIT |
| pin-project-lite | 0.2.19 | Apache-2.0 OR MIT |
| portable-atomic | 1.15.0 | Apache-2.0 OR MIT |
| powerfmt | 0.2.1 | MIT OR Apache-2.0 |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 |
| quote | 1.0.47 | MIT OR Apache-2.0 |
| r-efi | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later |
| rcgen | 0.13.2 | MIT OR Apache-2.0 |
| rhai | 1.27.0 | MIT OR Apache-2.0 |
| rhai_codegen | 3.3.0 | MIT OR Apache-2.0 |
| ring | 0.17.14 | Apache-2.0 AND ISC |
| rustls | 0.23.49 | Apache-2.0 OR ISC OR MIT |
| rustls-pki-types | 1.16.0 | MIT OR Apache-2.0 |
| rustls-webpki | 0.103.17 | ISC |
| rustversion | 1.0.23 | MIT OR Apache-2.0 |
| serde | 1.0.230 | MIT OR Apache-2.0 |
| serde_core | 1.0.230 | MIT OR Apache-2.0 |
| serde_derive | 1.0.230 | MIT OR Apache-2.0 |
| serde_json | 1.0.157 | MIT OR Apache-2.0 |
| shlex | 2.0.1 | MIT OR Apache-2.0 |
| slab | 0.4.12 | MIT |
| smallvec | 1.16.7 | MIT OR Apache-2.0 |
| smartstring | 1.0.1 | MPL-2.0+ |
| socket2 | 0.6.7 | MIT OR Apache-2.0 |
| static_assertions | 1.1.0 | MIT OR Apache-2.0 |
| subtle | 2.6.1 | BSD-3-Clause |
| syn | 2.0.119 | MIT OR Apache-2.0 |
| syn | 3.0.10 | MIT OR Apache-2.0 |
| thin-vec | 0.2.21 | MIT OR Apache-2.0 |
| thiserror | 2.0.21 | MIT OR Apache-2.0 |
| thiserror-impl | 2.0.21 | MIT OR Apache-2.0 |
| time | 0.3.55 | MIT OR Apache-2.0 |
| time-core | 0.1.9 | MIT OR Apache-2.0 |
| tiny-keccak | 2.0.2 | CC0-1.0 |
| tokio | 1.55.0 | MIT |
| tokio-macros | 2.7.2 | MIT |
| tokio-rustls | 0.26.6 | MIT OR Apache-2.0 |
| tokio-util | 0.7.20 | MIT |
| tracing | 0.1.45 | MIT |
| tracing-core | 0.1.37 | MIT |
| ttf-parser | 0.25.1 | MIT OR Apache-2.0 |
| unicode-bidi | 0.3.18 | MIT OR Apache-2.0 |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 |
| untrusted | 0.9.0 | ISC |
| version_check | 0.9.5 | MIT/Apache-2.0 |
| wasi | 0.11.1+wasi-snapshot-preview1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT |
| wasm-bindgen | 0.2.130 | MIT OR Apache-2.0 |
| wasm-bindgen-macro | 0.2.130 | MIT OR Apache-2.0 |
| wasm-bindgen-macro-support | 0.2.130 | MIT OR Apache-2.0 |
| wasm-bindgen-shared | 0.2.130 | MIT OR Apache-2.0 |
| web-time | 1.1.0 | MIT OR Apache-2.0 |
| webpki-roots | 0.26.11 | CDLA-Permissive-2.0 |
| webpki-roots | 1.0.12 | CDLA-Permissive-2.0 |
| windows-link | 0.101.0 | MIT OR Apache-2.0 |
| windows-link | 0.2.1 | MIT OR Apache-2.0 |
| windows-sys | 0.52.0 | MIT OR Apache-2.0 |
| windows-sys | 0.61.2 | MIT OR Apache-2.0 |
| windows-targets | 0.52.6 | MIT OR Apache-2.0 |
| windows_aarch64_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| windows_aarch64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| windows_i686_gnu | 0.52.6 | MIT OR Apache-2.0 |
| windows_i686_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| windows_i686_msvc | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_gnu | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_gnullvm | 0.52.6 | MIT OR Apache-2.0 |
| windows_x86_64_msvc | 0.52.6 | MIT OR Apache-2.0 |
| yasna | 0.5.2 | MIT OR Apache-2.0 |
| zerocopy | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT |
| zerocopy-derive | 0.8.66 | BSD-2-Clause OR Apache-2.0 OR MIT |
| zeroize | 1.9.2 | Apache-2.0 OR MIT |
| zmij | 1.0.23 | MIT |

Notable non-MIT/Apache terms to keep visible: `smartstring`
(MPL-2.0+), `webpki-roots` (CDLA-Permissive-2.0, Mozilla root
certificate data), `ring` (Apache-2.0 AND ISC), `rustls-webpki` and
`untrusted` (ISC), `subtle` (BSD-3-Clause), `zerocopy` /
`zerocopy-derive` (BSD-2-Clause OR Apache-2.0 OR MIT),
`unicode-ident` ((MIT OR Apache-2.0) AND Unicode-3.0),
`tiny-keccak` (CC0-1.0) and `memchr` (Unlicense OR MIT). No GPL,
AGPL or LGPL-only dependency is pinned in `Cargo.lock`;
`r-efi` offers MIT OR Apache-2.0 OR LGPL-2.1-or-later and is used
under its permissive options.

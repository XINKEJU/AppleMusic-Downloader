# Third-party license notices (Rust workspace)

This workspace ports logic from [gamdl](https://github.com/glomatico/gamdl)
(MIT License, © glomatico) — in particular the Apple Music API client, stream
selection, HLS download flow and the `amdl-mux` media engine (from gamdl's
`ammuxer`). The MIT license permits this reuse provided the copyright and
permission notice are retained; keep this file with the source distribution.

## Copyleft dependency (action required before binary releases)

| Crate | Version | License | Used by |
|---|---|---|---|
| `widevine` | 0.2.0 | GPL-3.0 | `amdl-core/src/widevine_cdm.rs` (Widevine device parsing, license challenge, license parsing) |
| `widevine-proto` | transitive | GPL-3.0 | via `widevine` |

`amdl-core` currently links `widevine` unconditionally. A binary that links a
GPL-3.0 crate must be distributed under GPL-3.0-compatible terms. The
repository currently carries three statements that cannot all hold for a
distributed binary:

- `LICENSE` — Unlicense (public domain dedication)
- `rust/Cargo.toml` → `workspace.package.license` — `MIT`
- `widevine` dependency — GPL-3.0

(The Python release has the same practical constraint: it depends on
`pywidevine`, which is also GPL-3.0.)

Before publishing v3.0 binaries, pick one of these options:

1. **Relicense the project under GPL-3.0** — update `LICENSE`,
   `rust/Cargo.toml` (`license = "GPL-3.0-only"`) and README badges. This is
   the simplest option and matches the effective terms of the Python release.
2. **Make Widevine optional** — gate `widevine` behind a non-default Cargo
   feature (e.g. `widevine`) and ship official binaries built without it
   (FairPlay/Wrapper or DRM-free streams only). The dependency is isolated in
   `crates/amdl-core/src/widevine_cdm.rs` behind the `WidevineCdm` /
   `WidevineSession` traits, so only that module and `Cargo.toml` change.
3. **Source-only distribution** — document that users build locally and thereby
   accept the GPL-3.0 dependency themselves.

This file is a technical notice, not legal advice; confirm the choice with the
project owner before the v3.0 release.

## Bundled Widevine test device

`crates/amdl-core/src/default.wvd` is the Android Studio Virtual Device dump
distributed by `gamdl 3.9.1` (`gamdl/interface/wvd.py`, `WVD` constant). It is
used when `wvd_path` is not configured, matching the Python release's
out-of-the-box behaviour. It is a public test L3 device credential rather than
a user-specific key; its redistribution follows gamdl's upstream terms.

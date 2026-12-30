# GPUI pin and licence record

- Crate: `gpui` 0.3.0 (registry, checksum in `pist/gpui/Cargo.lock`), plus `gpui_platform` 0.3.0.
  Licence of gpui: Apache-2.0 (see `LICENSE-APACHE` in the crate). Repository: zed-industries/gpui.
- Note: the prototype examples came from a Zed commit (`dae5f999`); the shipped build uses the
  registry release above. The API differs in places (clipboard, `on_window_closed`), and code follows 0.3.0.
- Toolchain: `pist/gpui/rust-toolchain.toml` pins Rust 1.100.0; edition 2024. The Tauri package
  keeps its own toolchain.
- Lockfile: `pist/gpui/Cargo.lock` is committed and CI builds with `--locked`.
- Dependency licences (409 crates on x86_64-pc-windows-msvc, from `cargo metadata`): MIT/Apache-2.0
  dual (about 280), MIT (63), Apache-2.0 (17), Unicode-3.0 (22), BSD-2/3-Clause (11), Unlicense OR MIT (10),
  Zlib variants and a few others. No GPL, MPL or CDDL entries; the only crates without a licence
  field are pist and pist-gpui themselves. Re-check with `cargo metadata` after any lock change.
- `text_input.rs` is adapted from the GPUI `input` example (Apache-2.0); the licence notice is kept
  in the file header.
- `embed-resource` 3.0.12 (build-dependency of `pist-gpui`, embeds `pist/icons/icon.ico` into the exe):
  MIT. It runs only at build time and is not linked into `pist.exe`. Its own Windows build tree
  (cc, cfg-if, find-msvc-tools, foldhash (Zlib), getrandom, hashbrown, indexmap, jobserver, libc,
  memchr, rand_core, rustc_version, semver, serde_core, serde_spanned, shlex, toml*, vswhom,
  vswhom-sys, windows-link, windows-sys, winnow, winreg) is all MIT, Apache-2.0, Zlib or Unlicense OR MIT.

# Patched crates

`i-slint-renderer-software` is Slint 1.19.1's software renderer (license: see
its LICENSES folder; this app uses the royalty-free one) with three changes, all
marked "Wuxiaworld Check In" in the code:

- `draw_functions.rs`, `copy_rgb`: copies an opaque picture four times as fast.
- `draw_functions.rs`, in `draw_texture_line`: a short way for letters and
  pictures drawn at their own size.
- `lib.rs`, `WINDOWS_ARE_COVERED`: doesn't clear a window before drawing it.
  The app's windows draw a picture over all of themselves (`native/src/backdrop.rs`).

`softbuffer` is version 0.4.8 (MIT or Apache-2.0) with one change, in
`src/backends/cg.rs`, marked the same way: on a Mac it keeps the last picture, so
Slint draws only what changed, and reuses its memory. The original starts every
frame from an empty picture, and drawing a whole Retina window takes too long to
scroll smoothly. Nothing changes on Windows.

They keep scrolling smooth on fast monitors. `[patch.crates-io]` in
`src-tauri/Cargo.toml` puts them in place. When updating Slint, copy the new
version here and make the changes again, or remove the patch: everything
still works without it, only slower.

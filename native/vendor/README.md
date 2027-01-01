# Patched crates

`i-slint-renderer-software` is Slint 1.19.1's software renderer (license: see
its LICENSES folder; this app uses the royalty-free one) with four changes, all
marked "Wuxiaworld Check In" in the code:

- `draw_functions.rs`, `copy_rgb`: copies an opaque picture four times as fast, on
  Intel and on Apple's chips.
- `draw_functions.rs`, `blend_argb`: lays a see-through color over many pixels
  at once. A test compares every alpha and channel value with the original.
- `draw_functions.rs`, in `draw_texture_line`: a short way for letters and
  pictures drawn at their own size.
- `lib.rs`, `WINDOWS_ARE_COVERED`: doesn't clear a window before drawing it.
  The app's windows draw a picture over all of themselves (`native/src/backdrop.rs`).

`i-slint-backend-winit` is Slint 1.19.1's window backend (same license) with
three changes, marked the same way. All are for the Mac only:

- `event_loop.rs`, `new_events`: while a window is being animated, the screen's
  own clock moves things on, once per picture. The original also does it each
  time the program wakes up.
- `accesskit.rs`, `when_still`: other programs (window managers, launchers) hear
  what changed in the window once it holds still, or after 3 seconds. The
  original tells them for every picture.
- `renderer/sw.rs`, `unshown`, with `can_be_seen` in `macos.rs`: what's drawn
  while the window is hidden or covered is shown once it can be seen. Metal has
  no picture to draw in before that, and would hold everything up for a second.

`softbuffer` is version 0.4.8 (MIT or Apache-2.0) with one change, in
`src/backends/cg.rs`, marked the same way: on a Mac it shows the window through
Metal. It's drawn into memory the graphics chip reads too, and the chip copies it
to the screen's next picture. A third picture is kept only while the window scrolls.
The original copies the whole window twice for
every picture, too slow for a Retina window at 120 pictures a second. Without
Metal it does as the original. Use only what Apple documents there (the user's
rule). `FRAMES` is for `native/examples/scroll.rs`. Nothing changes on Windows.

They keep scrolling smooth on fast monitors. `[patch.crates-io]` in
`src-tauri/Cargo.toml` puts them in place. When updating Slint, copy the new
version here and make the changes again, or remove the patch: everything
still works without it, only slower.

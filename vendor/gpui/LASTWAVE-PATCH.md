This is GPUI 0.2.2 from crates.io, licensed under Apache-2.0.

Local change in `src/window.rs`: stop scheduling full-surface presentations
for one second after the most recent input. GPUI redraws after invalidation,
explicit animation callbacks, and frame requests that require presentation;
re-presenting unchanged content on every vblank kept integrated GPUs busy
while the pointer moved over ordinary surfaces.

The workspace patches crates.io `gpui` to this copy so the upstream behavior
remains isolated and reviewable.

Local change in `src/text_system/line_layout.rs`: retain up to 1,024 recently
shaped lines across frames, bounded additionally by 128K glyphs and 1 MiB of
text. Upstream keeps only the current and preceding frame, which repeatedly
reshapes titles when virtualized shelves leave and reenter the viewport.
The separate cache preserves the frame indices used for view reuse and
layout rollback. Keys include text, font size, font runs, and forced width;
wrapping is computed for the current width.

Local change in `src/elements/div.rs`: retain the painted scroll surface's
line height on its `ScrollHandle` and expose `scroll_line_height()`. LastWave's
kinetic scrolling uses this to undo GPUI's immediate native wheel delta with
the same metrics. During event dispatch, `Window::line_height()` lacks the
surface's inherited text style and can otherwise leave a residual offset
that cancels wheel animations; pixel-based touchpad deltas were unaffected.

Local change in `src/platform/blade/shaders.wgsl`: clamp polychrome sprite
sampling to the first/last texel centers of its atlas tile. Tiles have no
padding, so linear filtering previously sampled adjacent artwork at texture
edges, producing thin lines around enlarged transparent effects such as the
Home spotlight glow. Clamping in the fragment shader preserves the image's
interior sampling and prevents neighboring tiles from bleeding into it.

Local change in `src/window.rs`: round image origins to the nearest physical
pixel in `Window::paint_image`. Flooring them could place the first row or
column of pixel centers outside the fractional clip during scrolling. Image
size, ancestor clips and scroll offsets are unchanged. Test support exposes
the last frame's sprite and clip bounds and a display scale override for the
LastWave artwork scrolling regression test.

Local change in `src/platform/blade/shaders.wgsl`: classify borderless,
square-cornered solid fills in the vertex shader so fragments can use the
prepared color after clipping. For polychrome sprites, compute the atlas
sampling limits per vertex and pass them, bounds, corner radii, opacity and
the grayscale flag as flat values. This avoids reading the sprite buffer for
every pixel of the backdrop and artwork. Keep the half-texel clamp, fractional
clip and rounded-corner coverage in the fragment shader.

Local change in `src/platform/blade/blade_renderer.rs`: allocate the full-window
path texture and optional multisample target on the first nonempty path batch.
Reuse them across frames and release them after waiting for the GPU on resize,
transparency changes and shutdown. Windows drawing only quads and sprites avoid
these allocations. This reduces memory pressure and first-scroll artwork atlas
allocation stalls on the tested Linux Vulkan backend. The first path draw now
pays the setup cost.

Text and scale changes:
- src/elements/text.rs: a truncated label is measured again when its width
  changes, from its original runs, so it no longer sticks at "…" or gets
  clipped without one. `line_clamp` counts lines for known widths too.
- src/text_system/line_wrapper.rs: `clamped_width` accounts for word wrap, so
  clamped text ends with its ellipsis instead of being cut mid-word.
- src/platform.rs, src/platform/windows/{display,events,window}.rs:
  `set_ui_zoom` multiplies the display scale factor (Windows only) for the
  app's interface scale setting.

Crash fix:
- src/window.rs: `drop_image` waits until no frame draws the image; freeing it
  at once made the renderer look up a texture that was gone.
- src/platform/windows/directx_atlas.rs: a missing texture draws nothing
  instead of panicking.

This is gpui-component 0.3.1 from crates.io, under LICENSE-APACHE.

Local change in src/window_border.rs:
- Use viewport_size (logical drawable coordinates) with mouse_position instead
  of window_bounds (outer/restored bounds).
- Suppress custom resize cursor and drag handlers while maximized/fullscreen.
- Exclude tiled edges and positions outside the drawable area from resizing.
- Preserve the existing Linux shadow margin and native resizing on other platforms.

The Cargo.toml crates.io patch ensures Root uses this corrected border handler.

Local change in src/styled.rs:
- Medium inputs are 36px high instead of h_8 (26px at our 13px root), matching
  the app's buttons.

This is GPUI 0.2.2 from crates.io, licensed under Apache-2.0.

Local change in `src/window.rs`: stop scheduling full-surface presentations
for one second after the most recent input. GPUI redraws after invalidation,
explicit animation callbacks, and frame requests that require presentation;
re-presenting unchanged content on every vblank kept integrated GPUs busy
while the pointer moved over ordinary surfaces.

The workspace patches crates.io `gpui` to this copy so the upstream behavior
remains isolated and reviewable.

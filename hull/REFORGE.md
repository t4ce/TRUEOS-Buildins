# Hull render reforge: from immediate passes to a retained O1UI5 backend

This document records the exact seams found in the current Hull buildin and the
staged plan for turning the O1UI5 shingle floor into a first-class backend
instead of a debug-quad hack.

## Current seams (facts)

- `src/main.rs` `RedrawRequested` is the single render loop. It runs, in order:
  1. background quads (`actual_bg_quad` or `render::Quads` debug pink),
  2. border pass (`render::BorderPass`),
  3. page images (`images::draw` sprites),
  4. text (`target.draw_hull_text_runs`),
  5. chrome quads (`render::Quads` colored rectangles),
  6. favicon sprite.
- `src/layout.rs` `Export` is flat, not a DOM paint tree: `background_quads`,
  `border_quads`, `text_runs`, `image_boxes`, `link_boxes`, `button_boxes`.
  Background, border, and text vectors do not currently carry their DOM node
  id or parent id.
- The old `xxx/` debug renderer has been rehoused into `src/render/` and now
  exposes a backend-agnostic `PaintBackend` contract in `src/render/backend.rs`.
- Text is currently native `HullTextRun` line drawing, not atlas text. Borders
  are native line loops, not shingles. Images are sprites, not atlas pages.

## Target model (facts)

- One retained `SlabRing` for geometry (DOM hierarchy of visible/transparent
  shingles), one `PageAtlas` for pixels (images, glyph sheets, pre-rasterized
  strings).
- One Render0 draw via `submit_ui4_shingle_floor_v2`, with
  `KIND_ATLAS_OPAQUE_*` and `KIND_ATLAS_PREMUL` covering solid panels, opaque
  images, transparent icons, and tinted white-alpha glyphs in the same draw.
- No line rendering: borders and text become atlas-backed shingles or solid
  shingles.
- Static pages should not redraw unless layout, scroll, resize, or JavaScript
  mutation changes the scene; OSM already demonstrates that pattern.

## Staged plan

1. **Done** — rehouse `xxx` as `src/render/` and add the `PaintBackend`
   contract.
2. Wrap the existing `SceneTarget` pass sequence behind a
   `SceneTargetBackend` implementing `PaintBackend`. No behavior change.
3. Extend `layout::Export` to carry a paint tree: every background, border,
   text, image, and link node gets a stable node id and parent id, plus a
   `paint_order` index. This is the 80% of the work.
4. Add an `O1Ui5Backend` implementing `PaintBackend`:
   - allocate `SlabRing` and `PageAtlas`,
   - DOM element -> `Shingle::group`/`Shingle::rect`/`Shingle::textured`,
   - image -> `PageAtlas` page/subrect,
   - text -> glyph sheet `PageShelf` cells or pre-rasterized string strips,
   - emit one `ShingleFloorSubmitV2`.
5. Route `main.rs` through `PaintBackend`, selected by a build/runtime flag;
   keep `SceneTargetBackend` as the default until the O1UI5 backend passes the
   same pages and layout tests.
6. Add softcap budget and heartbeat instrumentation (shingle count, atlas page
   count, dirty redraw count) before the Monaco stress test.

## Explicit non-goals for the O1UI5 backend

- No HTTP, PNG decoding, font parsing, or widget-layout ownership inside
  `o1ui5`. Those stay in Hull or helper crates.
- No second GPU pipeline for text or images; everything uses the existing V2
  shingle draw.
- No arbitrary-website fidelity promise in the first cut; JavaScript is
  admitted, but rendering is softcapped and layout stays tight.

# Scroll local patches

This directory vendors `gpui-kit-markdown-editor 0.3.1` (Apache-2.0) so Scroll
can keep its editor on the same `gpui-kit 0.10` release while adding small
application seams.

- Pass Scroll's `MarkdownExtensions` into the editor so inline/block math and
  Mermaid render and round-trip.
- Resolve document-relative image URLs with the owning tab's directory.
- Add a scroll-only top-level reveal path that top-aligns a block without
  changing the selection, focus, caret, or undo history.
- Probe local raster image dimensions in the background, reserve their layout
  before decode, and use a bounded, downsampled texture cache for jumps through
  image-heavy documents.
- Expose `AtomRef`/`AtomKind`, `atom_at_selection`, `replace_atom`,
  `remove_atom`, and `EditAtomRequested`.
- Open the atom editor by double-clicking an inline atom or clicking the
  pencil affordance on a custom block.
- Keep the culling code compatible with the workspace Rust toolchain by using
  `i & i.wrapping_neg()` instead of the unstable `isolate_lowest_one`.
- Emit `ChangeSummary` / `SelectionSummary` payloads in editor events and
  remove the unused `BlockKind::Image` variant.
- Report full-document text ranges to the platform input handler while keeping
  IME composition scoped to caret leaves, and cache the plain-text projection
  per revision.

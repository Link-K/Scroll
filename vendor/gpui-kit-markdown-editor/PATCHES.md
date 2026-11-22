# Scroll local patches

This directory vendors `gpui-kit-markdown-editor 0.3.1` (Apache-2.0) so Scroll
can keep its editor on the same `gpui-kit 0.10` release while adding small
application seams.

- Pass Scroll's `MarkdownExtensions` into the editor so inline/block math and
  Mermaid render and round-trip.
- Resolve document-relative image URLs with the owning tab's directory.
- Expose `AtomRef`/`AtomKind`, `atom_at_selection`, `replace_atom`,
  `remove_atom`, and `EditAtomRequested`.
- Open the atom editor by double-clicking an inline atom or clicking the
  pencil affordance on a custom block.
- Keep the culling code compatible with the workspace Rust toolchain by using
  `i & i.wrapping_neg()` instead of the unstable `isolate_lowest_one`.

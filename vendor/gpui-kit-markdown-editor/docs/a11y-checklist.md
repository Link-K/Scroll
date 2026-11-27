# Accessibility manual checklist

Status: pending a real Windows desktop run. The automated tests cover the
text/position mapping, but screen-reader presentation still needs a manual
pass.

## Environment

- Windows 11 x64
- `cargo run --example story`
- Narrator (built in) and NVDA

## Cases

1. Focus the editor and read the whole document; confirm headings, paragraphs,
   list text and code text are announced in order.
2. Move the caret with arrow keys across block boundaries; confirm the caret
   position is announced and does not jump to the document start.
3. Select across two paragraphs with Shift+Arrow; confirm the selection is
   reported and typing replaces it.
4. Double-click a word, then read the selection; confirm word selection works.
5. Enter a table and move between cells with Tab/Shift+Tab; record what the
   screen reader announces (cells currently have no per-cell role).
6. Turn IME composition on, type Chinese text across two paragraphs, and
   confirm composition, commit and undo still behave as before.
7. Switch between WYSIWYG and source mode; confirm focus and reading order are
   restored.

## Record

- Date:
- Screen reader and version:
- Passed:
- Failed / notes:

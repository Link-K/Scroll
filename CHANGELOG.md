# Changelog

All notable changes to Scroll are documented here. The project follows
[Semantic Versioning](https://semver.org/).

## 0.6.1 - 2026-12-21

### Fixed

- PDF export now waits for the browser process to finish writing the output
  file, fixing exports and the PDF integration test on Chromium builds that
  hand rendering to a child process, such as current Edge on Windows.
- CI and release workflows no longer upload build artifacts, which previously
  failed and blocked releases whenever the account's artifact storage quota
  was exhausted. Release builds still attach the portable ZIP and installer to
  the GitHub Release.

## 0.6.0 - 2026-12-20

### Changed

- Redesigned the desktop shell around a studio layout: a dark icon rail, a
  workspace library sidebar, a document top bar for mode, search, and export
  actions, pill-style tabs, a 256px inspector with outline, reading progress,
  and document info, and a compact status bar with save state, counts, format,
  language, and file-watcher status.
- The empty editor now offers open-folder and new-note actions, and source
  mode renders in a bordered code panel.
- Image files use a gallery icon across the tree, tabs, and quick open.

### Fixed

- Icons that were not part of the bundled asset set no longer render blank; a
  UI test now covers the asset icons used by the shell.

## 0.5.0 - 2026-12-05

### Added

- The workspace tree now lists common image formats alongside Markdown files
  and opens them in read-only tabs with viewport-aware scaling.
- Quick open includes images, while full-text search continues to scan only
  Markdown files.

### Changed

- Opening a workspace now starts with all folders collapsed instead of expanding
  the entire tree.

### Fixed

- Image tabs reload automatically when their files change on disk and never
  pass through Markdown save, export, or source-mode paths.

## 0.4.2 - 2026-12-04

### Changed

- Pasting an image now saves it to an `assets` folder beside the current note
  instead of the workspace root, and inserts a matching relative reference.

## 0.4.1 - 2026-12-02

### Fixed

- HTML and PDF exports now embed local images relative to the document
  directory, so exported pages no longer lose images when notes reference
  `assets`, sibling folders, or nested relative paths.

## 0.4.0 - 2026-11-27

### Added

- Editor change and selection events now carry `ChangeSummary` and
  `SelectionSummary` payloads for host integrations.
- Accessibility and IME text ranges now cover the full document and map back
  to block positions.

### Removed

- Removed the unused `BlockKind::Image` variant from the vendored editor.

## 0.3.1 - 2026-11-26

### Fixed

- The Windows executable now exposes its file and product version in Explorer
  and shell properties.

## 0.3.0 - 2026-11-26

### Added

- Native Scroll app icon across the executable, taskbar, shortcuts, portable
  build, and Inno Setup installer.
- A consistent Lucide icon set for the sidebar, tabs, toolbars, palette, and
  dialogs.
- Restrained transitions for panel visibility, tabs, selections, folder
  indicators, and dialog entry/exit, with Windows reduced-motion support.

### Fixed

- Clicking a tab's close button no longer exits the app when the click bubbles
  to the tab row and selects the removed tab.
- Outline navigation in image-heavy documents now scrolls without moving the
  caret, reserves local image dimensions before decode, and uses a bounded,
  downsampled texture cache so long jumps do not repeatedly reflow the page.

## 0.2.0 - 2026-11-22

### Added

- Typora-style single-canvas WYSIWYG editing with cross-block selection,
  tables, task lists, images, math, Mermaid, and native IME/undo behavior.
- Source mode on `Ctrl+/`, plus formula, diagram, and link editing popups.
- Document-relative image resolution inside the live editor.
- Pasting an image saves it under the workspace `assets` folder and inserts a
  relative image reference at the caret.

### Changed

- The editor now keeps a per-tab live document and synchronizes canonical
  Markdown back to autosave, close confirmation, export, and conflict handling.
- Markdown files larger than 10 MiB are editable, with a performance warning
  instead of a read-only mode.

### Fixed

- Opening a large folder no longer blocks the window or exhausts memory: the
  workspace scan now runs off the UI thread, skips junctions and directory
  symlinks, and stops with a localized notice after a bounded number of entries.
- Folder and save dialogs now use the platform's asynchronous prompt API, and
  the initial workspace load starts after window creation, avoiding the
  re-entrant GPUI borrow panic seen during startup.

## 0.1.0 - 2026-11-20

### Added

- Windows x64 portable ZIP and per-user Inno Setup installer.
- Real PDF export through Edge, Chrome, Chromium, or Brave with A4 print styles,
  isolated browser profiles, timeout handling, and print-preview fallback.
- Workspace search that opens the matching file, scrolls to the containing block,
  and temporarily highlights it.
- Collapsible workspace folders with session-local state.
- Outline navigation that scrolls to headings without entering edit mode.
- File watching for open documents: clean tabs reload automatically and dirty
  tabs enter conflict resolution.
- Safe close confirmation with save all, discard, and cancel actions.
- Bilingual UI coverage for close, PDF fallback, reload, and search
  states.
- Windows CI and tag-driven GitHub Release workflows.

### Changed

- Settings can be loaded from and saved to an injected path for test isolation.
- External-change detection compares both modification time and file length.
- Workspace licensing metadata is now Apache-2.0.
- Release builds on Windows suppress the extra console window.
- README, AGENTS guidance, and packaging documentation now describe the actual
  three-crate layout and release process.

### Fixed

- Closing a dirty tab no longer silently saves and closes it.
- Clippy warnings for nested conditionals and manual `Default` implementations.
- Search skips files larger than 4 MiB to avoid blocking the UI.

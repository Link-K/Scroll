# Changelog

All notable changes to Scroll are documented here. The project follows
[Semantic Versioning](https://semver.org/).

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
- Bilingual UI coverage for close, read-only, PDF fallback, reload, and search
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

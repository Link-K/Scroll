# Scroll

Scroll is a local-first Markdown writing app for Windows built with Rust and
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui). It keeps
documents as plain `.md` files and edits them in a Typora-style live canvas,
with math, Mermaid, tables, and a source-mode escape hatch.

Version 0.6.1 targets Windows x64. The release is unsigned and does not include
automatic updates.

## Features

- Live WYSIWYG Markdown editing with headings, lists, quotes, code, tables,
  task lists, images, math, and Mermaid diagrams.
- Pasting an image saves it to an `assets` folder beside the current note and
  inserts a relative reference in the note.
- `Ctrl+/` source mode for exact Markdown editing and recovery.
- Formula and diagram source popups from the rendered document.
- Workspace tree with collapsible folders, quick open, image previews, and
  full-text search.
- Search results jump to the matching block and briefly highlight it.
- Outline navigation top-aligns headings without moving the selection or
  entering edit mode.
- External file changes reload clean documents and surface conflicts for dirty
  documents.
- Safe close handling: save all, discard, or cancel when tabs have unsaved work.
- Bilingual UI (Simplified Chinese and English).
- Native Windows app icon plus a consistent Lucide icon set across the shell.
- Reduced-motion-aware transitions for panels, tabs, selections, and dialogs.
- HTML export and real PDF export through Edge, Chrome, Chromium, or Brave.
- Large files open in the editor with a non-blocking performance warning.

PDF export runs the installed Chromium browser in headless mode with a private
temporary profile and a 30-second timeout. If no supported browser is found,
Scroll opens the system print preview and explains the fallback in the status
bar.

HTML and PDF exports embed local images as data URIs, so the exported files stay
self-contained and do not depend on the original workspace paths.

## Install

Download one of the `v0.6.1` assets:

- `Scroll-0.6.1-windows-x64-setup.exe` installs per user into
  `%LOCALAPPDATA%\Programs\Scroll`.
- `Scroll-0.6.1-windows-x64.zip` is a portable build.

The binaries are not code-signed. Windows SmartScreen may show an unrecognized
app warning; choose **More info** and verify the publisher/source before running
the app.

## Develop

Requirements:

- Windows 10 or Windows 11 x64
- Rust 1.96.0 with the MSVC toolchain
- Visual Studio Build Tools with the Windows SDK

```powershell
cargo run -p scroll-app
cargo run -p scroll-app -- "C:\path\to\notes"
```

The optional positional argument opens a Markdown file, an image file, or a
workspace folder.

## Verify

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo fmt --manifest-path vendor/gpui-kit-markdown-editor/Cargo.toml -- --check
cargo clippy --manifest-path vendor/gpui-kit-markdown-editor/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path vendor/gpui-kit-markdown-editor/Cargo.toml --locked
cargo build --release --locked
pwsh -File scripts/package.ps1 -Version 0.6.1
```

The vendored editor is excluded from the workspace, so run its checks
separately with the commands above.

The PDF integration test exports a temporary document when a supported browser
is available. In restricted CI or sandbox environments Chromium may be unable to
create its IPC pipes; run that test outside the sandbox.

## Package

`scripts/package.ps1` stages `scroll.exe`, `README.md`, `CHANGELOG.md`, and
`LICENSE`, then writes `dist/Scroll-0.6.1-windows-x64.zip`.

The Inno Setup source is `installer/Scroll.iss`. Build the per-user installer
after packaging:

```powershell
iscc /DMyVersion=0.6.1 `
  /DSourceDir="$PWD\dist\Scroll-0.6.1-windows-x64" `
  installer\Scroll.iss
```

The release workflow installs Inno Setup automatically and attaches both the
portable ZIP and the installer to the GitHub Release from a `v*` tag. Push CI
only runs formatting, Clippy, and tests; packaging happens once per release to
keep Windows runner usage low.

## Project Layout

- `crates/scroll-core`: Markdown parsing, workspace scanning, settings, i18n,
  and export.
- `crates/scroll-editor`: GPUI Markdown extensions for math and Mermaid.
- `crates/scroll-app`: the desktop application, file watcher, and UI tests.
- `assets/`: the Scroll SVG/ICO brand assets embedded in the app and installer.
- `vendor/gpui-kit-markdown-editor`: the pinned block-based WYSIWYG editor with
  Scroll's local extension, image-path, and atom-editing patches.
- `installer/`: Inno Setup installer source.
- `scripts/`: release packaging helpers.
- `.github/workflows/`: Windows CI and release automation.

## Data and Privacy

Scroll reads and writes Markdown directly in the selected workspace. Settings
are stored in the platform configuration directory under `Scroll/settings.json`.
The app does not upload document content. Remote images referenced by a document
are loaded by the renderer just like a local Markdown preview.

## License

Apache License 2.0. See [LICENSE](LICENSE).

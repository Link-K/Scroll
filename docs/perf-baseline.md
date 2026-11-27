# Performance baseline

Recorded on 2026-11-26 from `main` at `6e77604` before the 0.4.0 editor
work. These are debug-build numbers from the GPUI test platform, so compare
them with the same command, not with release timings on a desktop.

```powershell
cargo test --manifest-path vendor/gpui-kit-markdown-editor/Cargo.toml --locked -- --nocapture
```

| Fixture | Full frame | Keystroke + frame |
| --- | ---: | ---: |
| 1000-item top-level list | 66.1 ms | 214.3 ms |
| 1201 leaves (generated document) | 31.6 ms | 118.0 ms |

The suite also covers 2000 top-level paragraphs and 600 paragraphs for cull
unit caching and navigation, but those tests do not print timings.

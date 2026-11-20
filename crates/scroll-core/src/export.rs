use std::path::{Path, PathBuf};

use anyhow::Context as _;
use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};

const STYLE: &str = r#"
:root {
  color-scheme: light;
  --ink: #24211d;
  --muted: #756d63;
  --paper: #fffdf8;
  --line: #ded7cb;
  --accent: #b85c38;
  --code: #f2ece2;
}
* { box-sizing: border-box; }
html { background: #f4f1eb; }
body {
  margin: 0;
  color: var(--ink);
  background: var(--paper);
  font: 17px/1.8 "Segoe UI", "Microsoft YaHei", "Noto Sans SC", sans-serif;
}
main {
  max-width: 760px;
  margin: 0 auto;
  padding: 72px 40px 120px;
}
h1, h2, h3, h4, h5, h6 {
  line-height: 1.25;
  margin: 1.8em 0 .65em;
  letter-spacing: -0.015em;
}
h1 { font-size: 2.15em; margin-top: 0; }
h2 { font-size: 1.6em; }
h3 { font-size: 1.28em; }
p, ul, ol, blockquote, table, pre, .math-block, .mermaid { margin: 0 0 1.15em; }
a { color: var(--accent); }
blockquote {
  margin-left: 0;
  padding: .2em 1.2em;
  color: var(--muted);
  border-left: 3px solid var(--line);
}
code {
  padding: .12em .35em;
  border-radius: 5px;
  background: var(--code);
  font: .88em/1.6 "Cascadia Code", "JetBrains Mono", Consolas, monospace;
}
pre {
  overflow-x: auto;
  padding: 18px 20px;
  border: 1px solid var(--line);
  border-radius: 10px;
  background: var(--code);
}
pre code { padding: 0; background: none; }
table { width: 100%; border-collapse: collapse; }
th, td { padding: 8px 12px; border: 1px solid var(--line); text-align: left; }
th { background: var(--code); }
img { max-width: 100%; height: auto; border-radius: 6px; }
hr { border: 0; border-top: 1px solid var(--line); margin: 2.5em 0; }
.math-inline, .math-block { text-align: center; }
.math-inline svg, .math-block svg, .mermaid svg {
  max-width: 100%;
  height: auto;
}
.math-block, .mermaid {
  overflow-x: auto;
  padding: 18px;
  border: 1px solid var(--line);
  border-radius: 10px;
  background: #fff;
}
.export-error {
  white-space: pre-wrap;
  color: #9c2f20;
  border: 1px solid #e6b8ae;
  background: #fdf1ee;
  padding: 14px;
  border-radius: 8px;
}
@media print {
  html, body { background: #fff; }
  main { max-width: none; padding: 0; }
  pre, table, .math-block, .mermaid, img { break-inside: avoid; }
  h1, h2, h3 { break-after: avoid; }
}
"#;

pub fn markdown_options() -> Options {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_GFM);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_MATH);
    options
}

pub fn render_html(source: &str, title: &str) -> String {
    let mut transformed = Vec::new();
    let mut mermaid: Option<String> = None;

    for event in Parser::new_ext(source, markdown_options()) {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info)))
                if info.trim().eq_ignore_ascii_case("mermaid") =>
            {
                mermaid = Some(String::new());
            }
            Event::Text(text) if mermaid.is_some() => {
                if let Some(buffer) = mermaid.as_mut() {
                    buffer.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) if mermaid.is_some() => {
                let diagram = mermaid.take().unwrap_or_default();
                let html = match mermaid_rs_renderer::render(&diagram) {
                    Ok(svg) => format!("<div class=\"mermaid\">{svg}</div>"),
                    Err(error) => format!(
                        "<div class=\"export-error\">Mermaid: {}</div><pre><code>{}</code></pre>",
                        escape_html(&error.to_string()),
                        escape_html(&diagram)
                    ),
                };
                transformed.push(Event::Html(CowStr::Boxed(html.into_boxed_str())));
            }
            Event::InlineMath(latex) => {
                let html = formula_html(&latex, false);
                transformed.push(Event::Html(CowStr::Boxed(html.into_boxed_str())));
            }
            Event::DisplayMath(latex) => {
                let html = formula_html(&latex, true);
                transformed.push(Event::Html(CowStr::Boxed(html.into_boxed_str())));
            }
            event => {
                if mermaid.is_none() {
                    transformed.push(event);
                }
            }
        }
    }

    let mut body = String::new();
    html::push_html(&mut body, transformed.into_iter());

    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title><style>{STYLE}</style></head><body><main>{body}</main></body></html>",
        escape_html(title)
    )
}

pub fn export_html(
    destination: &Path,
    source: &str,
    title: &str,
    workspace_root: Option<&Path>,
) -> anyhow::Result<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(destination, render_html(source, title))?;

    if let Some(root) = workspace_root {
        let assets = root.join("assets");
        if assets.is_dir() {
            let destination_assets = destination
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join("assets");
            if assets != destination_assets {
                copy_dir(&assets, &destination_assets)?;
            }
        }
    }
    Ok(())
}

pub fn write_print_preview(source: &str, title: &str) -> anyhow::Result<PathBuf> {
    let directory = std::env::temp_dir().join("Scroll").join("preview");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("print.html");
    std::fs::write(&path, render_html(source, title))?;
    Ok(path)
}

pub fn default_export_path(document: &Path) -> PathBuf {
    let stem = document
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("document");
    document
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{stem}.html"))
}

fn formula_html(latex: &str, block: bool) -> String {
    match ratex_gpui::render::render_latex_to_svg(latex, if block { 22.0 } else { 18.0 }) {
        Some(svg) if block => format!("<div class=\"math-block\">{svg}</div>"),
        Some(svg) => format!("<span class=\"math-inline\">{svg}</span>"),
        None if block => format!(
            "<div class=\"export-error\">Formula: {}</div>",
            escape_html(latex)
        ),
        None => format!(
            "<code class=\"export-error\">{}</code>",
            escape_html(latex)
        ),
    }
}

fn copy_dir(source: &Path, destination: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target).with_context(|| {
                format!("failed to copy exported asset {}", entry.path().display())
            })?;
        }
    }
    Ok(())
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_gfm_tables_and_footnotes() {
        let html = render_html(
            "| A | B |\n|---|---|\n| 1 | 2 |\n\nText[^1].\n\n[^1]: Note\n",
            "Test",
        );
        assert!(html.contains("<table>"));
        assert!(html.contains("footnote"));
    }

    #[test]
    fn renders_formula_as_inline_svg() {
        let html = render_html("$x^2$", "Formula");
        assert!(html.contains("math-inline"));
        assert!(html.contains("<svg"));
    }

    #[test]
    fn exports_mermaid_as_svg() {
        let html = render_html("```mermaid\nflowchart LR\nA-->B\n```\n", "Diagram");
        assert!(html.contains("class=\"mermaid\""));
        assert!(html.contains("<svg"));
    }
}

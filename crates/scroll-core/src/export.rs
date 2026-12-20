use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use base64::Engine as _;
use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};
use url::Url;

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
  @page { size: A4; margin: 18mm 16mm; }
  html, body { background: #fff; }
  main { max-width: none; padding: 0; }
  pre, table, .math-block, .mermaid, img, blockquote { break-inside: avoid; }
  p, li { orphans: 3; widows: 3; }
  h1, h2, h3 { break-after: avoid; }
}
"#;

const PDF_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct PdfBrowser {
    pub program: PathBuf,
}

impl PdfBrowser {
    pub fn command(&self, html: &Path, pdf: &Path, profile: &Path) -> Command {
        let mut command = Command::new(&self.program);
        command
            .arg("--headless=new")
            .arg("--disable-gpu")
            .arg("--disable-extensions")
            .arg("--disable-crash-reporter")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg("--allow-file-access-from-files")
            .arg("--no-pdf-header-footer")
            .arg(format!("--user-data-dir={}", profile.display()))
            .arg(format!("--print-to-pdf={}", pdf.display()))
            .arg(file_url(html))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PdfExportError {
    #[error("no compatible Chromium browser was found")]
    BrowserNotFound,
    #[error("PDF browser exited with status {0}")]
    BrowserFailed(String),
    #[error("PDF export timed out after 30 seconds")]
    Timeout,
    #[error("browser output is not a PDF")]
    InvalidOutput,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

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
    render_html_with_base(source, title, None)
}

fn render_html_with_base(source: &str, title: &str, document_dir: Option<&Path>) -> String {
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
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let dest_url = document_dir
                    .and_then(|directory| embed_image(&dest_url, directory))
                    .map(|uri| CowStr::Boxed(uri.into_boxed_str()))
                    .unwrap_or(dest_url);
                transformed.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url,
                    title,
                    id,
                }));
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
    document_dir: Option<&Path>,
) -> anyhow::Result<()> {
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        destination,
        render_html_with_base(source, title, document_dir),
    )?;
    Ok(())
}

pub fn write_print_preview(
    source: &str,
    title: &str,
    document_dir: Option<&Path>,
) -> anyhow::Result<PathBuf> {
    let directory = std::env::temp_dir().join("Scroll").join("preview");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("print.html");
    std::fs::write(&path, render_html_with_base(source, title, document_dir))?;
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

pub fn default_pdf_path(document: &Path) -> PathBuf {
    let stem = document
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("document");
    document
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!("{stem}.pdf"))
}

pub fn find_pdf_browser() -> Option<PdfBrowser> {
    if let Some(program) = std::env::var_os("SCROLL_PDF_BROWSER") {
        let program = PathBuf::from(program);
        if program.is_file() {
            return Some(PdfBrowser { program });
        }
    }

    let mut candidates = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for variable in ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"] {
            let Some(base) = std::env::var_os(variable) else {
                continue;
            };
            let base = PathBuf::from(base);
            candidates.extend([
                base.join("Microsoft/Edge/Application/msedge.exe"),
                base.join("Google/Chrome/Application/chrome.exe"),
                base.join("Chromium/Application/chrome.exe"),
                base.join("BraveSoftware/Brave-Browser/Application/brave.exe"),
            ]);
        }
        if let Some(base) = std::env::var_os("PROGRAMFILES") {
            let base = PathBuf::from(base);
            candidates.push(base.join("BraveSoftware/Brave-Browser/Application/brave.exe"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.extend([
            PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
            PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        ]);
    }
    for command in [
        "msedge",
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "brave",
    ] {
        if let Some(program) = find_in_path(command) {
            candidates.push(program);
        }
    }
    find_browser_in(candidates)
}

pub fn find_browser_in(paths: impl IntoIterator<Item = PathBuf>) -> Option<PdfBrowser> {
    paths
        .into_iter()
        .find(|path| path.is_file())
        .map(|program| PdfBrowser { program })
}

pub fn export_pdf(
    destination: &Path,
    source: &str,
    title: &str,
    document_dir: Option<&Path>,
) -> Result<(), PdfExportError> {
    export_pdf_with_browser(find_pdf_browser(), destination, source, title, document_dir)
}

pub fn export_pdf_with_browser(
    browser: Option<PdfBrowser>,
    destination: &Path,
    source: &str,
    title: &str,
    document_dir: Option<&Path>,
) -> Result<(), PdfExportError> {
    let browser = browser.ok_or(PdfExportError::BrowserNotFound)?;
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let destination = std::path::absolute(destination)?;
    let temporary = tempfile::tempdir()?;
    let html = temporary.path().join("document.html");
    let profile = temporary.path().join("profile");
    std::fs::create_dir_all(&profile)?;
    export_html(&html, source, title, document_dir)
        .map_err(|error| PdfExportError::Other(error.to_string()))?;

    let mut child = browser.command(&html, &destination, &profile).spawn()?;
    let deadline = Instant::now() + PDF_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(PdfExportError::Timeout);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return Err(PdfExportError::BrowserFailed(status.to_string()));
    }

    // Some Chromium builds (notably Edge on Windows) launch a child process to
    // generate the PDF and exit before the output file is written, so keep
    // waiting until the destination appears or the deadline expires.
    loop {
        if let Ok(bytes) = std::fs::read(&destination)
            && bytes.starts_with(b"%PDF-")
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            let has_output = std::fs::metadata(&destination)
                .map(|metadata| metadata.len() > 0)
                .unwrap_or(false);
            return Err(if has_output {
                PdfExportError::InvalidOutput
            } else {
                PdfExportError::Timeout
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn file_url(path: &Path) -> String {
    Url::from_file_path(path)
        .map(|url| url.to_string())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

fn find_in_path(command: &str) -> Option<PathBuf> {
    let extensions: &[&str] = if cfg!(windows) {
        &["exe", "cmd", "bat"]
    } else {
        &[""]
    };
    for directory in std::env::split_paths(&std::env::var_os("PATH")?) {
        for extension in extensions {
            let candidate = if extension.is_empty() {
                directory.join(command)
            } else {
                directory.join(format!("{command}.{extension}"))
            };
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn formula_html(latex: &str, block: bool) -> String {
    match ratex_gpui::render::render_latex_to_svg(latex, if block { 22.0 } else { 18.0 }) {
        Some(svg) if block => format!("<div class=\"math-block\">{svg}</div>"),
        Some(svg) => format!("<span class=\"math-inline\">{svg}</span>"),
        None if block => format!(
            "<div class=\"export-error\">Formula: {}</div>",
            escape_html(latex)
        ),
        None => format!("<code class=\"export-error\">{}</code>", escape_html(latex)),
    }
}

fn embed_image(url: &str, document_dir: &Path) -> Option<String> {
    let path = local_image_path(url, document_dir)?;
    let bytes = std::fs::read(path).ok()?;
    let mime = image_mime(&bytes)?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{encoded}"))
}

fn local_image_path(url: &str, document_dir: &Path) -> Option<PathBuf> {
    let raw = url.trim();
    if raw.is_empty() || raw.starts_with("//") {
        return None;
    }
    let scheme = raw
        .split_once(':')
        .map(|(scheme, _)| scheme.to_ascii_lowercase());
    match scheme.as_deref() {
        Some("http" | "https" | "data" | "mailto" | "tel") => None,
        Some("file") => Url::parse(raw).ok()?.to_file_path().ok(),
        _ => {
            let path = Path::new(raw);
            Some(if path.is_absolute() {
                path.to_path_buf()
            } else {
                document_dir.join(path)
            })
        }
    }
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.starts_with(b"RIFF") && bytes_at(bytes, 8, b"WEBP") {
        return Some("image/webp");
    }
    if bytes.starts_with(b"BM") {
        return Some("image/bmp");
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some("image/x-icon");
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Some("image/tiff");
    }
    if bytes_at(bytes, 4, b"ftyp") {
        if bytes_at(bytes, 8, b"avif") || bytes_at(bytes, 8, b"avis") {
            return Some("image/avif");
        }
        if bytes_at(bytes, 8, b"heic")
            || bytes_at(bytes, 8, b"heix")
            || bytes_at(bytes, 8, b"heif")
            || bytes_at(bytes, 8, b"mif1")
        {
            return Some("image/heic");
        }
    }
    if is_svg(bytes) {
        return Some("image/svg+xml");
    }
    None
}

fn bytes_at(bytes: &[u8], offset: usize, needle: &[u8]) -> bool {
    bytes.get(offset..offset + needle.len()) == Some(needle)
}

fn is_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    let Ok(text) = std::str::from_utf8(head) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg"))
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

    #[test]
    fn renders_a4_print_rules() {
        let html = render_html("# Title", "Print");
        assert!(html.contains("@page { size: A4"));
        assert!(html.contains("break-inside: avoid"));
    }

    #[test]
    fn embeds_images_relative_to_the_document_directory() {
        let directory = tempfile::tempdir().unwrap();
        let notes = directory.path().join("notes");
        let assets = directory.path().join("assets");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(assets.join("pixel.png"), tiny_png()).unwrap();
        let destination = directory.path().join("export").join("note.html");

        export_html(
            &destination,
            "![pixel](../assets/pixel.png)",
            "Note",
            Some(&notes),
        )
        .unwrap();

        let html = std::fs::read_to_string(destination).unwrap();
        assert!(html.contains("src=\"data:image/png;base64,"));
        assert!(!html.contains("../assets/pixel.png"));
    }

    #[test]
    fn leaves_remote_and_missing_images_untouched() {
        let directory = tempfile::tempdir().unwrap();
        let html = render_html_with_base(
            "![remote](https://example.com/pixel.png)\n\n![missing](assets/missing.png)",
            "Images",
            Some(directory.path()),
        );

        assert!(html.contains("src=\"https://example.com/pixel.png\""));
        assert!(html.contains("src=\"assets/missing.png\""));
    }

    #[test]
    fn browser_command_contains_pdf_print_flags() {
        let browser = PdfBrowser {
            program: PathBuf::from("chrome.exe"),
        };
        let command = browser.command(
            Path::new("C:/tmp/document.html"),
            Path::new("C:/tmp/document.pdf"),
            Path::new("C:/tmp/profile"),
        );
        let args: Vec<_> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|arg| arg == "--headless=new"));
        assert!(args.iter().any(|arg| arg.starts_with("--print-to-pdf=")));
        assert!(args.iter().any(|arg| arg.starts_with("--user-data-dir=")));
        assert!(args.iter().any(|arg| arg.starts_with("file:///")));
    }

    #[test]
    fn missing_browser_reports_browser_not_found() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("document.pdf");
        let error =
            export_pdf_with_browser(None, &destination, "# Title", "Title", None).unwrap_err();
        assert!(matches!(error, PdfExportError::BrowserNotFound));
        assert!(!destination.exists());
    }

    #[test]
    fn exports_with_an_available_browser_or_reports_absence() {
        let directory = tempfile::tempdir().unwrap();
        let destination = directory.path().join("document.pdf");
        let browser = find_pdf_browser();
        let has_browser = browser.is_some();
        let result = export_pdf_with_browser(
            browser,
            &destination,
            "# PDF test\n\nHello from Scroll.\n",
            "PDF test",
            None,
        );
        if has_browser {
            result.unwrap();
            let bytes = std::fs::read(destination).unwrap();
            assert!(bytes.starts_with(b"%PDF-"));
        } else {
            assert!(matches!(result, Err(PdfExportError::BrowserNotFound)));
        }
    }

    fn tiny_png() -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.extend_from_slice(&[0; 16]);
        bytes
    }
}

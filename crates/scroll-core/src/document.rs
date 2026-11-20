use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use pulldown_cmark::{Event, Options, Parser, Tag};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Paragraph,
    Heading(u8),
    List,
    BlockQuote,
    CodeBlock,
    Table,
    Rule,
    Html,
    Footnote,
    Math,
    Mermaid,
}

#[derive(Debug, Clone)]
pub struct MarkdownBlock {
    pub id: usize,
    pub kind: BlockKind,
    pub range: Range<usize>,
    pub source: String,
    pub heading: Option<(u8, String)>,
}

#[derive(Debug, Clone)]
pub struct MarkdownDocument {
    pub path: PathBuf,
    pub source: String,
    pub saved_source: String,
    pub blocks: Vec<MarkdownBlock>,
    pub modified: Option<SystemTime>,
    pub file_len: u64,
    pub untitled: bool,
}

impl MarkdownDocument {
    pub fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let source = std::fs::read_to_string(&path)?;
        Ok(Self::from_source(path, source, false))
    }

    pub fn from_source(path: impl Into<PathBuf>, source: String, untitled: bool) -> Self {
        let path = path.into();
        let (modified, file_len) = disk_fingerprint(&path);
        let blocks = parse_blocks(&source);
        Self {
            path,
            saved_source: source.clone(),
            source,
            blocks,
            modified,
            file_len,
            untitled,
        }
    }

    pub fn dirty(&self) -> bool {
        self.source != self.saved_source
    }

    pub fn title(&self) -> String {
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Untitled.md")
            .to_string()
    }

    pub fn replace_block(&mut self, block_index: usize, replacement: &str) -> bool {
        let Some(block) = self.blocks.get(block_index) else {
            return false;
        };
        let range = block.range.clone();
        if range.end > self.source.len() {
            return false;
        }
        self.source.replace_range(range, replacement);
        self.blocks = parse_blocks(&self.source);
        true
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        atomic_write(&self.path, self.source.as_bytes())?;
        self.saved_source = self.source.clone();
        let (modified, file_len) = disk_fingerprint(&self.path);
        self.modified = modified;
        self.file_len = file_len;
        self.untitled = false;
        Ok(())
    }

    pub fn outline(&self) -> Vec<(u8, String, usize)> {
        self.blocks
            .iter()
            .enumerate()
            .filter_map(|(index, block)| {
                block
                    .heading
                    .as_ref()
                    .map(|(level, title)| (*level, title.clone(), index))
            })
            .collect()
    }

    pub fn word_count(&self) -> usize {
        count_words(&self.source)
    }

    pub fn character_count(&self) -> usize {
        self.source.chars().count()
    }

    pub fn reading_minutes(&self) -> usize {
        ((count_words(&self.source) as f32 + 220.0) / 240.0).ceil() as usize
    }

    /// Returns the top-level block containing a 1-based source line.
    pub fn block_index_for_line(&self, line: usize) -> Option<usize> {
        if line == 0 {
            return None;
        }
        let mut offset = 0usize;
        for _ in 1..line {
            let newline = self.source.get(offset..)?.find('\n')?;
            offset += newline + 1;
        }
        self.blocks
            .iter()
            .position(|block| block.range.contains(&offset))
    }

    pub fn has_external_change(&self) -> bool {
        if self.untitled {
            return false;
        }
        let Ok(metadata) = std::fs::metadata(&self.path) else {
            return true;
        };
        metadata.modified().ok() != self.modified || metadata.len() != self.file_len
    }
}

fn disk_fingerprint(path: &Path) -> (Option<SystemTime>, u64) {
    match std::fs::metadata(path) {
        Ok(metadata) => (metadata.modified().ok(), metadata.len()),
        Err(_) => (None, 0),
    }
}

pub fn parse_blocks(source: &str) -> Vec<MarkdownBlock> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_GFM);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_MATH);

    let parser = Parser::new_ext(source, options).into_offset_iter();
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut current: Option<(BlockKind, usize)> = None;

    for (event, range) in parser {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    current = block_kind(&tag).map(|kind| (kind, range.start));
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && let Some((kind, start)) = current.take()
                {
                    push_block(&mut blocks, source, kind, start..range.end);
                }
            }
            Event::Rule if depth == 0 => {
                push_block(&mut blocks, source, BlockKind::Rule, range);
            }
            Event::DisplayMath(_) if depth == 0 => {
                push_block(&mut blocks, source, BlockKind::Math, range);
            }
            Event::Html(_) if depth == 0 => {
                push_block(&mut blocks, source, BlockKind::Html, range);
            }
            _ => {}
        }
    }

    if blocks.is_empty() && !source.trim().is_empty() {
        push_block(&mut blocks, source, BlockKind::Paragraph, 0..source.len());
    }

    for (index, block) in blocks.iter_mut().enumerate() {
        block.id = index;
    }
    blocks
}

fn block_kind(tag: &Tag<'_>) -> Option<BlockKind> {
    Some(match tag {
        Tag::Paragraph => BlockKind::Paragraph,
        Tag::Heading { level, .. } => BlockKind::Heading(*level as u8),
        Tag::BlockQuote(_) => BlockKind::BlockQuote,
        Tag::CodeBlock(_) => BlockKind::CodeBlock,
        Tag::List(_) => BlockKind::List,
        Tag::Table(_) => BlockKind::Table,
        Tag::FootnoteDefinition(_) => BlockKind::Footnote,
        Tag::HtmlBlock => BlockKind::Html,
        _ => return None,
    })
}

fn push_block(
    blocks: &mut Vec<MarkdownBlock>,
    source: &str,
    mut kind: BlockKind,
    mut range: Range<usize>,
) {
    while range.end > range.start && source.as_bytes()[range.end - 1].is_ascii_whitespace() {
        range.end -= 1;
    }
    let Some(slice) = source.get(range.clone()) else {
        return;
    };
    let source_text = slice.to_string();
    if source_text.trim().is_empty() {
        return;
    }

    if let BlockKind::CodeBlock = kind {
        let info = source_text
            .lines()
            .next()
            .unwrap_or_default()
            .trim_start_matches('`')
            .trim_start_matches('~')
            .trim();
        if info.eq_ignore_ascii_case("mermaid") || info.starts_with("mermaid ") {
            kind = BlockKind::Mermaid;
        }
    }

    if matches!(kind, BlockKind::Paragraph | BlockKind::Html)
        && source_text.trim_start().starts_with("$$")
        && source_text.trim_end().ends_with("$$")
    {
        kind = BlockKind::Math;
    }

    let heading = match kind {
        BlockKind::Heading(level) => {
            let title = source_text
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches('#')
                .trim()
                .to_string();
            Some((level, title))
        }
        _ => None,
    };

    blocks.push(MarkdownBlock {
        id: blocks.len(),
        kind,
        range,
        source: source_text,
        heading,
    });
}

fn atomic_write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.flush()?;
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn count_words(source: &str) -> usize {
    let mut count = 0usize;
    let mut in_word = false;
    for ch in source.chars() {
        let cjk = ('\u{4e00}'..='\u{9fff}').contains(&ch);
        if cjk {
            count += 1;
            in_word = false;
        } else if ch.is_alphanumeric() {
            if !in_word {
                count += 1;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_top_level_blocks_with_ranges() {
        let source =
            "# Title\n\nParagraph **bold**.\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n";
        let blocks = parse_blocks(source);
        assert_eq!(blocks.len(), 4);
        assert_eq!(blocks[0].kind, BlockKind::Heading(1));
        assert_eq!(blocks[1].kind, BlockKind::Paragraph);
        assert_eq!(blocks[2].kind, BlockKind::List);
        assert_eq!(blocks[3].kind, BlockKind::CodeBlock);
        assert_eq!(&source[blocks[0].range.clone()], "# Title");
    }

    #[test]
    fn marks_mermaid_and_math_blocks() {
        let source = "$$\nx^2\n$$\n\n```mermaid\nflowchart LR\nA-->B\n```\n";
        let blocks = parse_blocks(source);
        assert!(blocks.iter().any(|block| block.kind == BlockKind::Math));
        assert!(blocks.iter().any(|block| block.kind == BlockKind::Mermaid));
    }

    #[test]
    fn replacing_a_block_preserves_other_source() {
        let source = "# A\n\nold\n\n# C\n";
        let mut document = MarkdownDocument::from_source("test.md", source.to_string(), true);
        let paragraph = document
            .blocks
            .iter()
            .position(|block| block.kind == BlockKind::Paragraph)
            .unwrap();
        assert!(document.replace_block(paragraph, "new **text**"));
        assert_eq!(document.source, "# A\n\nnew **text**\n\n# C\n");
        assert_eq!(document.blocks.len(), 3);
    }

    #[test]
    fn counts_chinese_and_latin_words() {
        assert_eq!(count_words("你好 world, hello"), 4);
    }

    #[test]
    fn maps_source_lines_to_top_level_blocks() {
        let source = "# Title\n\nFirst paragraph.\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n";
        let document = MarkdownDocument::from_source("test.md", source.to_string(), true);
        assert_eq!(document.block_index_for_line(1), Some(0));
        assert_eq!(document.block_index_for_line(3), Some(1));
        assert_eq!(document.block_index_for_line(5), Some(2));
        assert_eq!(document.block_index_for_line(9), Some(3));
        assert_eq!(document.block_index_for_line(0), None);
        assert_eq!(document.block_index_for_line(99), None);
    }

    #[test]
    fn saves_repeated_edits_and_updates_disk_fingerprint() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("note.md");
        std::fs::write(&path, "# Note\n").unwrap();
        let mut document = MarkdownDocument::open(&path).unwrap();

        document.source = "# Note\n\nFirst edit.\n".to_string();
        document.save().unwrap();
        assert!(!document.dirty());
        assert!(!document.has_external_change());

        document.source = "# Note\n\nSecond edit is longer.\n".to_string();
        document.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), document.source);
        assert!(!document.has_external_change());
    }

    #[test]
    fn detects_external_length_changes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("note.md");
        std::fs::write(&path, "# Note\n").unwrap();
        let document = MarkdownDocument::open(&path).unwrap();
        std::fs::write(&path, "# Note\n\nChanged externally.\n").unwrap();
        assert!(document.has_external_change());
    }
}

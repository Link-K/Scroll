use std::collections::HashSet;
use std::path::{Path, PathBuf};

const IGNORED: &[&str] = &[
    ".git",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    ".scroll",
];

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
    pub entries: Vec<FileEntry>,
}

impl Workspace {
    pub fn open(root: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let root = root.into();
        if !root.is_dir() {
            anyhow::bail!("workspace path is not a directory: {}", root.display());
        }
        let mut entries = Vec::new();
        scan_dir(&root, &root, 0, &mut entries)?;
        Ok(Self { root, entries })
    }

    pub fn refresh(&mut self) -> anyhow::Result<()> {
        self.entries.clear();
        scan_dir(&self.root, &self.root, 0, &mut self.entries)?;
        Ok(())
    }

    pub fn markdown_files(&self) -> impl Iterator<Item = &FileEntry> {
        self.entries.iter().filter(|entry| !entry.is_dir)
    }

    pub fn visible_entries<'a>(
        &'a self,
        collapsed: &'a HashSet<PathBuf>,
    ) -> impl Iterator<Item = &'a FileEntry> + 'a {
        let mut hidden_depth = None;
        self.entries.iter().filter(move |entry| {
            if let Some(depth) = hidden_depth {
                if entry.depth > depth {
                    return false;
                }
                hidden_depth = None;
            }
            if entry.is_dir && collapsed.contains(&entry.path) {
                hidden_depth = Some(entry.depth);
            }
            true
        })
    }

    pub fn create_note(&self) -> anyhow::Result<PathBuf> {
        for index in 1..10_000 {
            let name = if index == 1 {
                "Untitled.md".to_string()
            } else {
                format!("Untitled {index}.md")
            };
            let path = self.root.join(name);
            if !path.exists() {
                std::fs::write(&path, "# Untitled\n\n")?;
                return Ok(path);
            }
        }
        anyhow::bail!("could not allocate a new note name")
    }

    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

fn scan_dir(
    root: &Path,
    directory: &Path,
    depth: usize,
    entries: &mut Vec<FileEntry>,
) -> anyhow::Result<()> {
    if depth > 12 {
        return Ok(());
    }

    let mut children: Vec<_> = std::fs::read_dir(directory)?
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            !name.starts_with('.') && !IGNORED.contains(&name.as_ref())
        })
        .collect();

    children.sort_by(|left, right| {
        let left_dir = left.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        let right_dir = right.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
        right_dir
            .cmp(&left_dir)
            .then_with(|| left.file_name().cmp(&right.file_name()))
    });

    for child in children {
        let path = child.path();
        let file_type = child.file_type()?;
        let name = child.file_name().to_string_lossy().to_string();
        if file_type.is_dir() {
            entries.push(FileEntry {
                path: path.clone(),
                name,
                depth,
                is_dir: true,
            });
            scan_dir(root, &path, depth + 1, entries)?;
        } else if is_markdown(&path) {
            entries.push(FileEntry {
                path,
                name,
                depth,
                is_dir: false,
            });
        }
    }

    let _ = root;
    Ok(())
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_markdown_and_skips_ignored_directories() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b.md"), "# B").unwrap();
        std::fs::write(dir.path().join("ignore.txt"), "x").unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target").join("hidden.md"), "# H").unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();
        let files: Vec<_> = workspace
            .markdown_files()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(files, vec!["b.md"]);
    }

    #[test]
    fn hides_descendants_of_collapsed_directories() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("notes")).unwrap();
        std::fs::create_dir(dir.path().join("notes").join("deep")).unwrap();
        std::fs::write(dir.path().join("root.md"), "# Root").unwrap();
        std::fs::write(dir.path().join("notes").join("one.md"), "# One").unwrap();
        std::fs::write(
            dir.path().join("notes").join("deep").join("two.md"),
            "# Two",
        )
        .unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();

        let collapsed = HashSet::new();
        let visible: Vec<_> = workspace
            .visible_entries(&collapsed)
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            visible,
            vec!["notes", "deep", "two.md", "one.md", "root.md"]
        );

        let collapsed = HashSet::from([dir.path().join("notes")]);
        let visible: Vec<_> = workspace
            .visible_entries(&collapsed)
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(visible, vec!["notes", "root.md"]);
    }
}

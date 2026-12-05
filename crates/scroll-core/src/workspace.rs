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

const MAX_DEPTH: usize = 12;
const MAX_ENTRIES: usize = 20_000;

const IMAGE_EXTENSIONS: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "jfif", "gif", "webp", "svg", "bmp", "tif", "tiff", "ico", "pbm",
    "ppm", "pgm", "pnm",
];

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub is_image: bool,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
}

impl Workspace {
    pub fn open(root: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let root = root.into();
        if !root.is_dir() {
            anyhow::bail!("workspace path is not a directory: {}", root.display());
        }
        let (entries, truncated) = scan_entries(&root, MAX_ENTRIES);
        Ok(Self {
            root,
            entries,
            truncated,
        })
    }

    pub fn refresh(&mut self) -> anyhow::Result<()> {
        if !self.root.is_dir() {
            anyhow::bail!("workspace path is not a directory: {}", self.root.display());
        }
        let (entries, truncated) = scan_entries(&self.root, MAX_ENTRIES);
        self.entries = entries;
        self.truncated = truncated;
        Ok(())
    }

    pub fn markdown_files(&self) -> impl Iterator<Item = &FileEntry> {
        self.entries
            .iter()
            .filter(|entry| !entry.is_dir && is_markdown(&entry.path))
    }

    pub fn openable_files(&self) -> impl Iterator<Item = &FileEntry> {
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

fn scan_entries(root: &Path, limit: usize) -> (Vec<FileEntry>, bool) {
    let mut scan = Scan {
        entries: Vec::new(),
        limit,
        truncated: false,
    };
    scan.visit(root, 0);
    (scan.entries, scan.truncated)
}

struct Scan {
    entries: Vec<FileEntry>,
    limit: usize,
    truncated: bool,
}

impl Scan {
    fn visit(&mut self, directory: &Path, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if self.entries.len() >= self.limit {
            self.truncated = true;
            return;
        }

        let Ok(read_dir) = std::fs::read_dir(directory) else {
            return;
        };

        let mut children: Vec<_> = read_dir
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !name.starts_with('.') && !IGNORED.contains(&name.as_ref())
            })
            .filter_map(|entry| entry.file_type().ok().map(|kind| (entry, kind)))
            .collect();

        children.sort_by(|(left, left_type), (right, right_type)| {
            right_type
                .is_dir()
                .cmp(&left_type.is_dir())
                .then_with(|| left.file_name().cmp(&right.file_name()))
        });

        for (child, file_type) in children {
            if self.entries.len() >= self.limit {
                self.truncated = true;
                return;
            }

            // Junctions and directory symlinks can point back at an ancestor
            // (for example `%LOCALAPPDATA%\Application Data`), so never follow
            // them. Cloud placeholders (OneDrive) are not name surrogates and
            // still report a normal directory type here.
            if file_type.is_symlink() {
                continue;
            }

            let path = child.path();
            let name = child.file_name().to_string_lossy().to_string();
            if file_type.is_dir() {
                self.entries.push(FileEntry {
                    path: path.clone(),
                    name,
                    depth,
                    is_dir: true,
                    is_image: false,
                });
                self.visit(&path, depth + 1);
            } else if file_type.is_file() && (is_markdown(&path) || is_image(&path)) {
                self.entries.push(FileEntry {
                    is_image: is_image(&path),
                    path,
                    name,
                    depth,
                    is_dir: false,
                });
            }
        }
    }
}

pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("md") || extension.eq_ignore_ascii_case("markdown")
        })
}

pub fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_markdown_and_images_and_skips_ignored_directories() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b.md"), "# B").unwrap();
        std::fs::write(dir.path().join("photo.PNG"), b"not decoded by the scanner").unwrap();
        std::fs::write(dir.path().join("diagram.svg"), "<svg/>").unwrap();
        std::fs::write(dir.path().join("ignore.txt"), "x").unwrap();
        std::fs::create_dir(dir.path().join("target")).unwrap();
        std::fs::write(dir.path().join("target").join("hidden.md"), "# H").unwrap();
        let workspace = Workspace::open(dir.path()).unwrap();
        let files: Vec<_> = workspace
            .markdown_files()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(files, vec!["b.md"]);

        let openable: Vec<_> = workspace
            .openable_files()
            .map(|entry| (entry.name.as_str(), entry.is_image))
            .collect();
        assert_eq!(
            openable,
            vec![("b.md", false), ("diagram.svg", true), ("photo.PNG", true)]
        );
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

    #[test]
    fn caps_scanned_entries() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.md", "b.md", "c.md", "d.md", "e.md"] {
            std::fs::write(dir.path().join(name), "# Note").unwrap();
        }

        let (entries, truncated) = scan_entries(dir.path(), 3);
        assert_eq!(entries.len(), 3);
        assert!(truncated);

        let (entries, truncated) = scan_entries(dir.path(), MAX_ENTRIES);
        assert_eq!(entries.len(), 5);
        assert!(!truncated);
    }

    #[test]
    fn skips_directory_links() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("workspace");
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("notes").join("real.md"), "# Real").unwrap();

        let link = root.join("loop");
        assert!(
            create_directory_link(&link, &root),
            "could not create a directory link"
        );

        let (entries, _) = scan_entries(&root, MAX_ENTRIES);
        assert!(
            entries.iter().all(|entry| !entry.path.starts_with(&link)),
            "scanner followed a directory link: {entries:?}"
        );
        let files: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(files, vec!["real.md"]);
    }

    #[cfg(windows)]
    fn create_directory_link(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }

    #[cfg(unix)]
    fn create_directory_link(link: &Path, target: &Path) -> bool {
        std::os::unix::fs::symlink(target, link).is_ok()
    }

    #[cfg(not(any(windows, unix)))]
    fn create_directory_link(_link: &Path, _target: &Path) -> bool {
        false
    }
}

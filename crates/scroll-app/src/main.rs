#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use gpui_kit::assets::IconName as AssetIconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme, Icon, IconName, Sizable, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use markdown_editor::{
    AtomKind, AtomRef, BlockEditor as MarkdownEditor, BlockEditorEvent, BlockEditorModel,
    BlockEditorState, BlockEditorStyle, BlockPosition, BlockSelection, ClipboardPolicy,
    PasteRequest,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};
use scroll_core::document::{BlockKind, MarkdownDocument, parse_blocks};
use scroll_core::export;
use scroll_core::{FileEntry, Locale, Settings, ThemePreference, Workspace, is_image, tr};

mod ui_motion;

const MAX_SEARCH_FILE_BYTES: u64 = 4 * 1024 * 1024;
static BRAND_IMAGE: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../../assets/scroll-256.png").to_vec(),
    ))
});

fn brand_image(size: f32) -> impl IntoElement {
    img(ImageSource::Image(BRAND_IMAGE.clone()))
        .w(px(size))
        .h(px(size))
        .object_fit(ObjectFit::Contain)
}

actions!(
    scroll,
    [
        SaveDocument,
        NewNote,
        OpenFolder,
        ToggleSidebar,
        ToggleOutline,
        OpenSettings,
        QuickOpen,
        CommandPalette,
        ExportHtml,
        ExportPdf,
        CloseTab,
        Cancel,
        ToggleSourceMode,
    ]
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaletteKind {
    QuickOpen,
    Commands,
    Search,
}

#[derive(Clone, Copy)]
enum CommandId {
    NewNote,
    OpenFolder,
    Save,
    ExportHtml,
    ExportPdf,
    ToggleTheme,
    ToggleSidebar,
    ToggleOutline,
    Settings,
    ToggleSourceMode,
}

#[derive(Clone)]
enum PaletteItem {
    File(PathBuf),
    Command(CommandId),
    SearchHit {
        path: PathBuf,
        line: usize,
        preview: String,
    },
}

struct Palette {
    kind: PaletteKind,
    input: Entity<InputState>,
    selected: usize,
    closing: bool,
}

struct Tab {
    content: TabContent,
    view: TabView,
    editor: Option<Entity<BlockEditorState>>,
    source_editor: Option<Entity<TextareaState>>,
    scroll: ScrollHandle,
    subscriptions: Vec<Subscription>,
}

enum TabContent {
    Markdown(MarkdownDocument),
    Image(ImageDocument),
}

struct ImageDocument {
    path: PathBuf,
    image: Arc<Image>,
    dimensions: Option<(u32, u32)>,
    modified: Option<SystemTime>,
    file_len: u64,
}

impl Tab {
    fn path(&self) -> &Path {
        match &self.content {
            TabContent::Markdown(document) => &document.path,
            TabContent::Image(document) => &document.path,
        }
    }

    fn title(&self) -> String {
        match &self.content {
            TabContent::Markdown(document) => document.title(),
            TabContent::Image(document) => document.title(),
        }
    }

    fn dirty(&self) -> bool {
        match &self.content {
            TabContent::Markdown(document) => document.dirty(),
            TabContent::Image(_) => false,
        }
    }

    fn markdown(&self) -> Option<&MarkdownDocument> {
        match &self.content {
            TabContent::Markdown(document) => Some(document),
            TabContent::Image(_) => None,
        }
    }

    fn markdown_mut(&mut self) -> Option<&mut MarkdownDocument> {
        match &mut self.content {
            TabContent::Markdown(document) => Some(document),
            TabContent::Image(_) => None,
        }
    }

    fn image(&self) -> Option<&ImageDocument> {
        match &self.content {
            TabContent::Markdown(_) => None,
            TabContent::Image(document) => Some(document),
        }
    }

    fn is_markdown(&self) -> bool {
        matches!(&self.content, TabContent::Markdown(_))
    }
}

impl ImageDocument {
    fn open(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let format = image_format(&path).ok_or_else(|| anyhow::anyhow!("{}", path.display()))?;
        let bytes = std::fs::read(&path)?;
        let dimensions = image_dimensions(&path);
        let (modified, file_len) = file_fingerprint(&path);
        Ok(Self {
            path,
            image: Arc::new(Image::from_bytes(format, bytes)),
            dimensions,
            modified,
            file_len,
        })
    }

    fn title(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.to_string_lossy().into_owned())
    }

    fn has_external_change(&self) -> bool {
        let Ok(metadata) = std::fs::metadata(&self.path) else {
            return true;
        };
        metadata.modified().ok() != self.modified || metadata.len() != self.file_len
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabView {
    Wysiwyg,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingClose {
    Tab(usize),
    Quit,
}

enum ExportOutcome {
    Exported(PathBuf),
    PrintPreview,
    Failed(String),
}

struct AtomEditor {
    tab: usize,
    atom: AtomRef,
    input: Option<Entity<TextareaState>>,
    error: Option<String>,
    closing: bool,
}

struct LinkEditor {
    tab: usize,
    url: Option<SharedString>,
    input: Option<Entity<InputState>>,
    closing: bool,
}

struct FileWatcher {
    watcher: RecommendedWatcher,
    receiver: Receiver<notify::Result<notify::Event>>,
    watched: HashSet<PathBuf>,
}

struct Colors {
    /// Window shell behind the panels.
    app_bg: Hsla,
    /// Dark icon rail on the far left.
    rail: Hsla,
    rail_hover: Hsla,
    rail_active: Hsla,
    rail_text: Hsla,
    rail_text_active: Hsla,
    rail_separator: Hsla,
    /// Panels: file tree, tabs, inspector, status bar, controls.
    sidebar: Hsla,
    tab_bar: Hsla,
    control_bg: Hsla,
    row_hover: Hsla,
    /// Document paper surface.
    paper: Hsla,
    text: Hsla,
    text_secondary: Hsla,
    muted: Hsla,
    faint: Hsla,
    border: Hsla,
    border_strong: Hsla,
    accent: Hsla,
    accent_deep: Hsla,
    accent_soft: Hsla,
    good: Hsla,
}

impl Colors {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                app_bg: rgb(0x111318).into(),
                rail: rgb(0x0b0d11).into(),
                rail_hover: rgb(0x1b202a).into(),
                rail_active: rgb(0x1c2330).into(),
                rail_text: rgb(0x6f7a8c).into(),
                rail_text_active: rgb(0xf4f6fa).into(),
                rail_separator: rgb(0x1d222b).into(),
                sidebar: rgb(0x15171d).into(),
                tab_bar: rgb(0x171920).into(),
                control_bg: rgb(0x222630).into(),
                row_hover: rgb(0x20242d).into(),
                paper: rgb(0x1a1d24).into(),
                text: rgb(0xe7eaf1).into(),
                text_secondary: rgb(0xc3c9d6).into(),
                muted: rgb(0x8d97a8).into(),
                faint: rgb(0x616b7c).into(),
                border: rgb(0x272c36).into(),
                border_strong: rgb(0x333a47).into(),
                accent: rgb(0x6b8cff).into(),
                accent_deep: rgb(0x9db0ff).into(),
                accent_soft: rgba(0x6b8cff2e).into(),
                good: rgb(0x3fbf94).into(),
            }
        } else {
            Self {
                app_bg: rgb(0xf3f4f7).into(),
                rail: rgb(0x14161b).into(),
                rail_hover: rgb(0x2a2f38).into(),
                rail_active: rgb(0x232a36).into(),
                rail_text: rgb(0x7c8595).into(),
                rail_text_active: rgb(0xffffff).into(),
                rail_separator: rgb(0x262b34).into(),
                sidebar: rgb(0xf8f9fb).into(),
                tab_bar: rgb(0xf7f8fa).into(),
                control_bg: rgb(0xf1f3f7).into(),
                row_hover: rgb(0xeef1f6).into(),
                paper: rgb(0xffffff).into(),
                text: rgb(0x15171d).into(),
                text_secondary: rgb(0x333944).into(),
                muted: rgb(0x657080).into(),
                faint: rgb(0x98a1ae).into(),
                border: rgb(0xe4e7ed).into(),
                border_strong: rgb(0xd6dae2).into(),
                accent: rgb(0x2f5bea).into(),
                accent_deep: rgb(0x2148c9).into(),
                accent_soft: rgb(0xebf0ff).into(),
                good: rgb(0x12805c).into(),
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InspectorTab {
    Outline,
    Info,
}

struct ScrollApp {
    workspace: Option<Workspace>,
    tabs: Vec<Tab>,
    active_tab: Option<usize>,
    sidebar_visible: bool,
    outline_visible: bool,
    settings: Settings,
    locale: Locale,
    palette: Option<Palette>,
    settings_open: bool,
    settings_closing: bool,
    conflict_tab: Option<usize>,
    pending_close: Option<PendingClose>,
    collapsed_dirs: HashSet<PathBuf>,
    atom_editor: Option<AtomEditor>,
    link_editor: Option<LinkEditor>,
    pending_reveal: Option<(usize, usize, bool)>,
    pending_source_reload: Option<(usize, String)>,
    pending_source_toggle: bool,
    file_watcher: Option<FileWatcher>,
    ignored_file_events: HashSet<PathBuf>,
    settings_path: Option<PathBuf>,
    status: String,
    autosave_epoch: u64,
    workspace_epoch: u64,
    pending_launch: Option<PathBuf>,
    prompt_open: bool,
    markdown_extensions: gpui_kit::base::text::MarkdownExtensions,
    sidebar_motion: gpui_kit::base::motion::TransitionState<f32>,
    outline_motion: gpui_kit::base::motion::TransitionState<f32>,
    inspector_tab: InspectorTab,
    active_outline: Option<usize>,
}

impl ScrollApp {
    fn new(window: &mut Window, cx: &mut Context<Self>, launch: Option<PathBuf>) -> Self {
        Self::new_with_settings_path(window, cx, launch, Settings::default_path())
    }

    fn new_with_settings_path(
        window: &mut Window,
        cx: &mut Context<Self>,
        launch: Option<PathBuf>,
        settings_path: Option<PathBuf>,
    ) -> Self {
        let settings = settings_path
            .as_ref()
            .map(Settings::load_from)
            .unwrap_or_default();
        let locale = Locale::from_code(&settings.language);
        let markdown_extensions = scroll_editor::extensions();
        window.set_window_title("Scroll");
        apply_theme(&settings, window, cx);

        let mut app = Self {
            workspace: None,
            tabs: Vec::new(),
            active_tab: None,
            sidebar_visible: true,
            outline_visible: true,
            settings,
            locale,
            palette: None,
            settings_open: false,
            settings_closing: false,
            conflict_tab: None,
            pending_close: None,
            collapsed_dirs: HashSet::new(),
            atom_editor: None,
            link_editor: None,
            pending_reveal: None,
            pending_source_reload: None,
            pending_source_toggle: false,
            file_watcher: None,
            ignored_file_events: HashSet::new(),
            settings_path,
            status: String::new(),
            autosave_epoch: 0,
            workspace_epoch: 0,
            pending_launch: launch,
            prompt_open: false,
            markdown_extensions,
            sidebar_motion: Default::default(),
            outline_motion: Default::default(),
            inspector_tab: InspectorTab::Outline,
            active_outline: None,
        };

        app.start_file_watch_loop(cx);
        app
    }

    /// Loads the launch document or the last workspace. Call this once the
    /// window has finished being created; spawning from the entity constructor
    /// would schedule work while GPUI still holds its mutable app borrow.
    fn start_initial_load(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.pending_launch.take() {
            if path.is_file() {
                let root = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| path.clone());
                self.load_workspace_with_document(root, Some(path), cx);
            } else if path.is_dir() {
                self.load_workspace(path, cx);
            }
        } else if let Some(path) = self.settings.last_workspace.clone()
            && path.is_dir()
        {
            self.load_workspace(path, cx);
        }
    }

    fn t(&self, key: &'static str) -> String {
        tr(self.locale, key)
    }

    fn colors(&self, cx: &App) -> Colors {
        Colors::new(cx.theme().is_dark())
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.active_tab.and_then(|index| self.tabs.get(index))
    }

    fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into();
    }

    fn schedule_overlay_clear(cx: &mut Context<Self>, clear: impl FnOnce(&mut Self) + 'static) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(ui_motion::OVERLAY_EXIT)
                .await;
            this.update(cx, |state, cx| {
                clear(state);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn persist_settings(&mut self) {
        let result = if let Some(path) = self.settings_path.as_ref() {
            self.settings.save_to(path)
        } else {
            self.settings.save()
        };
        if let Err(error) = result {
            self.set_status(format!("{}: {error}", self.t("app.error")));
        }
    }

    fn load_workspace(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.load_workspace_with_document(path, None, cx);
    }

    fn load_workspace_with_document(
        &mut self,
        path: PathBuf,
        document: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.workspace_epoch = self.workspace_epoch.wrapping_add(1);
        let epoch = self.workspace_epoch;
        let opening = self.t("app.opening_workspace");
        self.set_status(opening);
        cx.notify();

        cx.spawn(async move |this, cx| {
            let scan_root = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { Workspace::open(&scan_root) })
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |state, cx| {
                if state.workspace_epoch != epoch {
                    return;
                }
                match result {
                    Ok(workspace) => {
                        let truncated = workspace.truncated;
                        let collapsed_dirs = workspace
                            .entries
                            .iter()
                            .filter(|entry| entry.is_dir)
                            .map(|entry| entry.path.clone())
                            .collect();
                        state.workspace = Some(workspace);
                        state.tabs.clear();
                        state.active_tab = None;
                        state.pending_close = None;
                        state.collapsed_dirs = collapsed_dirs;
                        state.atom_editor = None;
                        state.link_editor = None;
                        state.pending_reveal = None;
                        state.pending_source_reload = None;
                        state.pending_source_toggle = false;
                        state.settings.last_workspace = Some(path);
                        state.persist_settings();
                        state.sync_file_watcher();
                        state.set_workspace_status(truncated);
                        if let Some(document) = document {
                            state.open_file(document, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        state.set_status(format!("{}: {error}", state.t("app.error")));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn choose_workspace(&mut self, cx: &mut Context<Self>) {
        if self.prompt_open {
            return;
        }
        self.prompt_open = true;
        let prompt = self.t("app.open_folder");
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let response = receiver.await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |state, cx| match response {
                Ok(Ok(Some(paths))) => {
                    state.prompt_open = false;
                    if let Some(path) = paths.into_iter().next() {
                        state.load_workspace(path, cx);
                    }
                }
                Ok(Ok(None)) => {
                    state.prompt_open = false;
                }
                Ok(Err(error)) => {
                    state.prompt_open = false;
                    state.set_status(format!("{}: {error}", state.t("app.error")));
                    cx.notify();
                }
                Err(_) => {
                    state.prompt_open = false;
                }
            });
        })
        .detach();
    }

    fn export_html(&mut self, cx: &mut Context<Self>) {
        if self.prompt_open {
            return;
        }
        if let Some(index) = self.active_tab {
            self.sync_tab_source(index, cx);
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(document) = tab.markdown() else {
            return;
        };
        let suggested = export::default_export_path(&document.path);
        let directory = self.export_directory(&suggested);
        let file_name = suggested
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("document.html")
            .to_string();
        let source = document.source.clone();
        let title = document.title();
        let document_dir = document.path.parent().map(|parent| parent.to_path_buf());
        self.prompt_open = true;
        let receiver = cx.prompt_for_new_path(&directory, Some(&file_name));
        cx.spawn(async move |weak, cx| {
            let response = receiver.await;
            let Some(this) = weak.upgrade() else {
                return;
            };
            let destination = this.update(cx, |state, cx| {
                state.prompt_open = false;
                match response {
                    Ok(Ok(Some(destination))) => Some(destination),
                    Ok(Ok(None)) | Err(_) => None,
                    Ok(Err(error)) => {
                        state.set_status(format!("{}: {error}", state.t("app.error")));
                        cx.notify();
                        None
                    }
                }
            });
            let Some(destination) = destination else {
                return;
            };
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    match export::export_html(
                        &destination,
                        &source,
                        &title,
                        document_dir.as_deref(),
                    ) {
                        Ok(()) => ExportOutcome::Exported(destination.to_path_buf()),
                        Err(error) => ExportOutcome::Failed(error.to_string()),
                    }
                })
                .await;
            this.update(cx, |state, cx| {
                match outcome {
                    ExportOutcome::Exported(destination) => state.set_status(format!(
                        "{}: {}",
                        state.t("app.exported"),
                        destination.display()
                    )),
                    ExportOutcome::PrintPreview => {}
                    ExportOutcome::Failed(error) => {
                        state.set_status(format!("{}: {error}", state.t("app.error")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        if self.prompt_open {
            return;
        }
        if let Some(index) = self.active_tab {
            self.sync_tab_source(index, cx);
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(document) = tab.markdown() else {
            return;
        };
        let suggested = export::default_pdf_path(&document.path);
        let directory = self.export_directory(&suggested);
        let file_name = suggested
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("document.pdf")
            .to_string();
        let source = document.source.clone();
        let title = document.title();
        let document_dir = document.path.parent().map(|parent| parent.to_path_buf());
        self.prompt_open = true;
        let receiver = cx.prompt_for_new_path(&directory, Some(&file_name));
        cx.spawn(async move |weak, cx| {
            let response = receiver.await;
            let Some(this) = weak.upgrade() else {
                return;
            };
            let destination = this.update(cx, |state, cx| {
                state.prompt_open = false;
                match response {
                    Ok(Ok(Some(destination))) => Some(destination),
                    Ok(Ok(None)) | Err(_) => None,
                    Ok(Err(error)) => {
                        state.set_status(format!("{}: {error}", state.t("app.error")));
                        cx.notify();
                        None
                    }
                }
            });
            let Some(destination) = destination else {
                return;
            };
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    match export::export_pdf(&destination, &source, &title, document_dir.as_deref())
                    {
                        Ok(()) => ExportOutcome::Exported(destination.to_path_buf()),
                        Err(scroll_core::PdfExportError::BrowserNotFound) => {
                            match export::write_print_preview(
                                &source,
                                &title,
                                document_dir.as_deref(),
                            )
                            .and_then(|path| open::that(path).map_err(Into::into))
                            {
                                Ok(()) => ExportOutcome::PrintPreview,
                                Err(error) => ExportOutcome::Failed(error.to_string()),
                            }
                        }
                        Err(error) => ExportOutcome::Failed(error.to_string()),
                    }
                })
                .await;
            this.update(cx, |state, cx| {
                match outcome {
                    ExportOutcome::Exported(destination) => state.set_status(format!(
                        "{}: {}",
                        state.t("app.pdf_exported"),
                        destination.display()
                    )),
                    ExportOutcome::PrintPreview => {
                        let message = state.t("app.pdf_fallback");
                        state.set_status(message);
                    }
                    ExportOutcome::Failed(error) => {
                        state.set_status(format!("{}: {error}", state.t("app.error")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_directory(&self, suggested: &Path) -> PathBuf {
        suggested
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .or_else(|| {
                self.workspace
                    .as_ref()
                    .map(|workspace| workspace.root.clone())
            })
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }

    fn refresh_workspace(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root.clone())
        else {
            return;
        };
        self.workspace_epoch = self.workspace_epoch.wrapping_add(1);
        let epoch = self.workspace_epoch;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { Workspace::open(&root) })
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |state, cx| {
                if state.workspace_epoch != epoch {
                    return;
                }
                match result {
                    Ok(workspace) => {
                        let truncated = workspace.truncated;
                        state.workspace = Some(workspace);
                        state.set_workspace_status(truncated);
                    }
                    Err(error) => {
                        state.set_status(format!("{}: {error}", state.t("app.error")));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_workspace_status(&mut self, truncated: bool) {
        if truncated {
            let message = self.t("app.workspace_truncated");
            self.set_status(message);
        } else {
            self.status.clear();
        }
    }

    fn toggle_directory(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.collapsed_dirs.remove(&path) {
            self.collapsed_dirs.insert(path);
        }
        cx.notify();
    }

    fn new_note(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.as_ref() else {
            self.choose_workspace(cx);
            return;
        };
        match workspace.create_note() {
            Ok(path) => {
                self.refresh_workspace(cx);
                self.open_file(path, cx);
            }
            Err(error) => {
                self.set_status(format!("{}: {error}", self.t("app.error")));
                cx.notify();
            }
        }
    }

    fn open_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.atom_editor = None;
        self.link_editor = None;
        self.active_outline = None;
        if let Some(index) = self.tabs.iter().position(|tab| tab.path() == path) {
            self.active_tab = Some(index);
            self.pending_reveal = None;
            cx.notify();
            return;
        }

        if is_image(&path) {
            match ImageDocument::open(&path) {
                Ok(document) => {
                    self.tabs.push(Tab {
                        content: TabContent::Image(document),
                        view: TabView::Wysiwyg,
                        editor: None,
                        source_editor: None,
                        scroll: ScrollHandle::new(),
                        subscriptions: Vec::new(),
                    });
                    self.active_tab = Some(self.tabs.len() - 1);
                    self.pending_reveal = None;
                    self.sync_file_watcher();
                    self.status.clear();
                    cx.notify();
                }
                Err(error) => {
                    self.set_status(format!("{}: {error}", self.t("app.error")));
                    cx.notify();
                }
            }
            return;
        }

        match MarkdownDocument::open(&path) {
            Ok(document) => {
                let large = std::fs::metadata(&path)
                    .map(|metadata| metadata.len() > 10 * 1024 * 1024)
                    .unwrap_or(false);
                self.tabs.push(Tab {
                    content: TabContent::Markdown(document),
                    view: TabView::Wysiwyg,
                    editor: None,
                    source_editor: None,
                    scroll: ScrollHandle::new(),
                    subscriptions: Vec::new(),
                });
                self.active_tab = Some(self.tabs.len() - 1);
                self.pending_reveal = None;
                self.sync_file_watcher();
                if large {
                    self.set_status(self.t("app.large_file_warning"));
                } else {
                    self.status.clear();
                }
                cx.notify();
            }
            Err(error) => {
                self.set_status(format!("{}: {error}", self.t("app.error")));
                cx.notify();
            }
        }
    }

    fn request_close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.sync_tab_source(index, cx);
        if self.tabs[index].dirty() {
            self.pending_close = Some(PendingClose::Tab(index));
            cx.notify();
            return;
        }
        self.remove_tab(index, cx);
    }

    fn remove_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        self.active_tab = match self.active_tab {
            Some(active) if active == index && self.tabs.is_empty() => None,
            Some(active) if active == index => Some(index.min(self.tabs.len() - 1)),
            Some(active) if active > index => Some(active - 1),
            active => active,
        };
        if self
            .atom_editor
            .as_ref()
            .is_some_and(|editor| editor.tab == index)
        {
            self.atom_editor = None;
        }
        if self
            .link_editor
            .as_ref()
            .is_some_and(|editor| editor.tab == index)
        {
            self.link_editor = None;
        }
        if self.pending_reveal.is_some_and(|(tab, _, _)| tab >= index) {
            self.pending_reveal = None;
        }
        if self
            .pending_source_reload
            .as_ref()
            .is_some_and(|(tab, _)| *tab >= index)
        {
            self.pending_source_reload = None;
        }
        self.pending_close = None;
        self.conflict_tab = match self.conflict_tab {
            Some(conflict) if conflict == index => None,
            Some(conflict) if conflict > index => Some(conflict - 1),
            conflict => conflict,
        };
        self.sync_file_watcher();
        cx.notify();
    }

    fn dirty_tab_indices(&self) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| tab.dirty().then_some(index))
            .collect()
    }

    fn sync_tab_source(&mut self, index: usize, cx: &mut Context<Self>) {
        if self
            .pending_source_reload
            .as_ref()
            .is_some_and(|(tab, _)| *tab == index)
        {
            if let Some((_, source)) = self.pending_source_reload.take() {
                self.update_tab_source(index, source);
            }
            return;
        }
        let source = self.tabs.get(index).and_then(|tab| {
            if !tab.is_markdown() {
                return None;
            }
            match tab.view {
                TabView::Wysiwyg => tab.editor.as_ref().map(|editor| editor.read(cx).source()),
                TabView::Source => tab
                    .source_editor
                    .as_ref()
                    .map(|editor| editor.read(cx).value().to_string()),
            }
        });
        if let Some(source) = source {
            self.update_tab_source(index, source);
        }
    }

    fn update_tab_source(&mut self, index: usize, source: String) {
        if let Some(tab) = self.tabs.get_mut(index)
            && let Some(document) = tab.markdown_mut()
            && document.source != source
        {
            document.source = source;
            document.blocks = parse_blocks(&document.source);
        }
    }

    fn reload_editors_from_disk(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(source) = self
            .tabs
            .get(index)
            .and_then(Tab::markdown)
            .map(|document| document.source.clone())
        else {
            return;
        };
        if self
            .atom_editor
            .as_ref()
            .is_some_and(|editor| editor.tab == index)
        {
            self.atom_editor = None;
        }
        if self
            .link_editor
            .as_ref()
            .is_some_and(|editor| editor.tab == index)
        {
            self.link_editor = None;
        }
        if let Some(editor) = self.tabs.get(index).and_then(|tab| tab.editor.as_ref()) {
            editor.update(cx, |state, cx| {
                let _ = state.set_source(&source, cx);
            });
        }
        if self
            .tabs
            .get(index)
            .is_some_and(|tab| tab.source_editor.is_some())
        {
            self.pending_source_reload = Some((index, source));
        }
    }

    fn save_tab(&mut self, index: usize, cx: &mut Context<Self>) -> Result<(), String> {
        self.sync_tab_source(index, cx);
        let Some(tab) = self.tabs.get(index) else {
            return Ok(());
        };
        let Some(document) = tab.markdown() else {
            return Ok(());
        };
        if document.has_external_change() && document.dirty() {
            self.conflict_tab = Some(index);
            return Err(self.t("app.conflict"));
        }
        let path = document.path.clone();
        let result = self.tabs[index]
            .markdown_mut()
            .expect("markdown tab checked above")
            .save()
            .map_err(|error| error.to_string());
        if result.is_ok() {
            self.ignored_file_events.insert(path);
            if self.conflict_tab == Some(index) {
                self.conflict_tab = None;
            }
        }
        result
    }

    fn save_active(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.active_tab {
            match self.save_tab(index, cx) {
                Ok(()) => self.set_status(self.t("app.saved")),
                Err(error) => self.set_status(error),
            }
            cx.notify();
        }
    }

    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.autosave_epoch = self.autosave_epoch.wrapping_add(1);
        let epoch = self.autosave_epoch;
        let delay = self.settings.autosave_ms.max(50);
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |state, cx| {
                if state.autosave_epoch != epoch {
                    return;
                }
                if let Some(index) = state.active_tab
                    && state.tabs.get(index).is_some_and(|tab| tab.dirty())
                {
                    let _ = state.save_tab(index, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn start_file_watch_loop(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let Some(this) = this.upgrade() else {
                    break;
                };
                this.update(cx, |state, cx| state.poll_file_events(cx));
            }
        })
        .detach();
    }

    fn sync_file_watcher(&mut self) {
        let desired: HashSet<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| tab.markdown().is_none_or(|document| !document.untitled))
            .filter_map(|tab| tab.path().parent().map(Path::to_path_buf))
            .collect();
        if desired.is_empty() {
            self.file_watcher = None;
            return;
        }

        if self.file_watcher.is_none() {
            let (sender, receiver) = mpsc::channel();
            match notify::recommended_watcher(move |event| {
                let _ = sender.send(event);
            }) {
                Ok(watcher) => {
                    self.file_watcher = Some(FileWatcher {
                        watcher,
                        receiver,
                        watched: HashSet::new(),
                    });
                }
                Err(error) => {
                    self.set_status(format!("{}: {error}", self.t("app.error")));
                    return;
                }
            }
        }

        let mut watch_error = None;
        if let Some(watcher) = self.file_watcher.as_mut() {
            let stale: Vec<_> = watcher.watched.difference(&desired).cloned().collect();
            for directory in stale {
                let _ = watcher.watcher.unwatch(&directory);
                watcher.watched.remove(&directory);
            }
            let new: Vec<_> = desired.difference(&watcher.watched).cloned().collect();
            for directory in new {
                match watcher
                    .watcher
                    .watch(&directory, RecursiveMode::NonRecursive)
                {
                    Ok(()) => {
                        watcher.watched.insert(directory);
                    }
                    Err(error) => watch_error = Some(error.to_string()),
                }
            }
        }
        if let Some(error) = watch_error {
            self.set_status(format!("{}: {error}", self.t("app.error")));
        }
    }

    fn poll_file_events(&mut self, cx: &mut Context<Self>) {
        let mut paths = Vec::new();
        let mut disconnected = false;
        if let Some(watcher) = self.file_watcher.as_ref() {
            loop {
                match watcher.receiver.try_recv() {
                    Ok(Ok(event)) => paths.extend(event.paths),
                    Ok(Err(_)) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.file_watcher = None;
        }
        if !paths.is_empty() {
            paths.sort();
            paths.dedup();
            for path in paths {
                self.handle_file_event(&path, cx);
            }
        }
    }

    fn handle_file_event(&mut self, path: &Path, cx: &mut Context<Self>) {
        let indices: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(index, tab)| paths_equal(tab.path(), path).then_some(index))
            .collect();
        if indices.is_empty() {
            return;
        }

        let mut changed = false;
        let mut reloaded = false;
        for index in indices {
            let path = self.tabs[index].path().to_path_buf();
            let is_image_tab = self.tabs[index].image().is_some();
            let externally_changed = if is_image_tab {
                self.tabs[index]
                    .image()
                    .is_some_and(ImageDocument::has_external_change)
            } else {
                self.tabs[index]
                    .markdown()
                    .is_some_and(MarkdownDocument::has_external_change)
            };
            if !externally_changed {
                self.take_ignored_event(path.as_path());
                continue;
            }
            if is_image_tab {
                match ImageDocument::open(&path) {
                    Ok(document) => {
                        self.tabs[index].content = TabContent::Image(document);
                        reloaded = true;
                        changed = true;
                    }
                    Err(error) => {
                        self.set_status(format!("{}: {error}", self.t("app.error")));
                        changed = true;
                    }
                }
                continue;
            }
            if self.tabs[index].dirty() {
                self.conflict_tab = Some(index);
                self.set_status(self.t("app.conflict"));
                changed = true;
                continue;
            }
            match MarkdownDocument::open(&path) {
                Ok(document) => {
                    self.tabs[index].content = TabContent::Markdown(document);
                    self.reload_editors_from_disk(index, cx);
                    reloaded = true;
                    changed = true;
                }
                Err(error) => {
                    self.set_status(format!("{}: {error}", self.t("app.error")));
                    changed = true;
                }
            }
        }
        if changed {
            if reloaded {
                self.set_status(self.t("app.external_reload"));
            }
            cx.notify();
        }
    }

    fn take_ignored_event(&mut self, path: &Path) -> bool {
        let ignored = self
            .ignored_file_events
            .iter()
            .find(|ignored| paths_equal(ignored, path))
            .cloned();
        if let Some(ignored) = ignored {
            self.ignored_file_events.remove(&ignored);
            true
        } else {
            false
        }
    }

    fn reveal_block(&mut self, index: usize, select: bool, cx: &mut Context<Self>) {
        let Some(tab_index) = self.active_tab else {
            return;
        };
        if self
            .tabs
            .get(tab_index)
            .and_then(Tab::markdown)
            .is_none_or(|document| index >= document.blocks.len())
        {
            return;
        }
        self.pending_reveal = Some((tab_index, index, select));
        self.active_outline = Some(index);
        cx.notify();
    }

    fn on_window_should_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_close.is_some() {
            cx.notify();
            return false;
        }
        if let Some(index) = self.active_tab {
            self.sync_tab_source(index, cx);
        }
        if self.tabs.iter().any(Tab::dirty) {
            self.pending_close = Some(PendingClose::Quit);
            self.set_status(self.t("app.close_confirm_hint"));
            cx.notify();
            false
        } else {
            true
        }
    }

    fn save_all_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_close else {
            return;
        };
        for index in self.dirty_tab_indices() {
            if let Err(error) = self.save_tab(index, cx) {
                self.pending_close = Some(pending);
                self.set_status(error);
                cx.notify();
                return;
            }
        }
        self.pending_close = None;
        match pending {
            PendingClose::Tab(index) => self.remove_tab(index, cx),
            PendingClose::Quit => window.remove_window(),
        }
    }

    fn discard_pending(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.pending_close.take() {
            Some(PendingClose::Tab(index)) => self.remove_tab(index, cx),
            Some(PendingClose::Quit) => window.remove_window(),
            None => {}
        }
    }

    fn cancel_pending(&mut self, cx: &mut Context<Self>) {
        self.pending_close = None;
        cx.notify();
    }

    fn editor_style(&self, cx: &App) -> BlockEditorStyle {
        let colors = self.colors(cx);
        BlockEditorStyle::default()
            .with_foreground(colors.text)
            .with_muted_foreground(colors.muted)
            .with_caret(colors.accent)
            .with_selection(colors.accent_soft)
    }

    fn refresh_editor_styles(&mut self, cx: &mut Context<Self>) {
        let style = self.editor_style(cx);
        let image_max_width = px(self.settings.content_width);
        for tab in &mut self.tabs {
            if let Some(editor) = tab.editor.as_ref() {
                editor.update(cx, |state, cx| {
                    state.set_editor_style(style.clone(), cx);
                    state.set_image_max_width(image_max_width, cx);
                });
            }
        }
    }

    fn ensure_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<BlockEditorState>> {
        if let Some(editor) = self.tabs.get(index).and_then(|tab| tab.editor.as_ref()) {
            return Some(editor.clone());
        }
        let document = self.tabs.get(index)?.markdown()?;
        let source = document.source.clone();
        let base_dir = self.tabs[index]
            .path()
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let extensions = self.markdown_extensions.clone();
        if BlockEditorModel::from_markdown(&source, extensions.clone()).is_err() {
            self.tabs[index].view = TabView::Source;
            self.set_status(self.t("app.parse_error"));
            return None;
        }
        let scroll = self.tabs[index].scroll.clone();
        let editor = cx.new(|cx| {
            let mut state = BlockEditorState::new(window, cx)
                .with_extensions(extensions)
                .with_base_dir(base_dir)
                .with_source(&source)
                .with_image_max_width(px(self.settings.content_width))
                .with_clipboard_policy(ClipboardPolicy::Host);
            state.set_scroll_handle(scroll);
            state
        });
        let style = self.editor_style(cx);
        editor.update(cx, |state, cx| state.set_editor_style(style, cx));
        let subscription = cx.subscribe(
            &editor,
            move |this, editor, event: &BlockEditorEvent, cx| {
                this.handle_editor_event(index, &editor, event, cx);
            },
        );
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.editor = Some(editor.clone());
            tab.subscriptions.push(subscription);
        }
        Some(editor)
    }

    fn ensure_source_editor(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<TextareaState>> {
        if let Some(editor) = self
            .tabs
            .get(index)
            .and_then(|tab| tab.source_editor.as_ref())
        {
            return Some(editor.clone());
        }
        let source = self.tabs.get(index)?.markdown()?.source.clone();
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(source)
                .auto_grow(1, 10_000)
        });
        let subscription = cx.subscribe(&editor, move |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let source = editor.read(cx).value().to_string();
                this.update_tab_source(index, source);
                this.schedule_autosave(cx);
                cx.notify();
            }
        });
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.source_editor = Some(editor.clone());
            tab.subscriptions.push(subscription);
        }
        Some(editor)
    }

    fn handle_editor_event(
        &mut self,
        index: usize,
        editor: &Entity<BlockEditorState>,
        event: &BlockEditorEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            BlockEditorEvent::Changed { .. } => {
                let source = editor.read(cx).source();
                self.update_tab_source(index, source);
                self.schedule_autosave(cx);
                cx.notify();
            }
            BlockEditorEvent::EditAtomRequested { atom } => {
                self.open_atom_editor(index, atom.clone(), cx);
            }
            BlockEditorEvent::EditLinkRequested { url } => {
                self.atom_editor = None;
                self.link_editor = Some(LinkEditor {
                    tab: index,
                    url: url.clone(),
                    input: None,
                    closing: false,
                });
                cx.notify();
            }
            BlockEditorEvent::LinkClicked { url } => {
                self.follow_link(index, url, cx);
            }
            BlockEditorEvent::PasteRequested { request, item } => {
                self.paste_clipboard(index, editor, request, item, cx);
            }
            _ => {}
        }
    }

    fn paste_clipboard(
        &mut self,
        index: usize,
        editor: &Entity<BlockEditorState>,
        request: &PasteRequest,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) {
        let images: Vec<_> = item
            .entries()
            .iter()
            .filter_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some(image),
                _ => None,
            })
            .collect();
        if images.is_empty() {
            let text = item.text();
            editor.update(cx, |state, cx| {
                state.apply_paste(request, text.as_deref(), cx);
            });
            return;
        }

        let Some(assets) = self.asset_directory(index) else {
            self.set_status(self.t("app.image_paste_failed"));
            cx.notify();
            editor.update(cx, |state, cx| {
                state.apply_paste(request, None, cx);
            });
            return;
        };
        let note_dir = self.tabs[index]
            .path()
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();

        let mut references = Vec::new();
        for image in images {
            match save_clipboard_image(&assets, image.format().extension(), image.bytes()) {
                Ok(path) => references.push(format!(
                    "![image]({})",
                    relative_asset_path(&note_dir, &path)
                )),
                Err(error) => {
                    self.set_status(format!("{}: {error}", self.t("app.image_paste_failed")));
                    cx.notify();
                }
            }
        }
        let markdown = references.join("\n\n");
        editor.update(cx, |state, cx| {
            if markdown.is_empty() {
                state.apply_paste(request, None, cx);
            } else {
                state.apply_paste(request, Some(&markdown), cx);
            }
        });
    }

    fn asset_directory(&self, index: usize) -> Option<PathBuf> {
        let note_dir = self.tabs.get(index)?.path().parent();
        if let Some(note_dir) = note_dir.filter(|dir| !dir.as_os_str().is_empty()) {
            return Some(note_dir.join("assets"));
        }
        self.workspace
            .as_ref()
            .map(|workspace| workspace.root.join("assets"))
    }

    fn set_tab_view(&mut self, target: TabView, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.active_tab else {
            return;
        };
        if !self.tabs[index].is_markdown() || self.tabs[index].view == target {
            return;
        }
        self.toggle_source_mode(window, cx);
    }

    fn toggle_source_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.active_tab else {
            return;
        };
        if !self.tabs[index].is_markdown() {
            return;
        }
        self.sync_tab_source(index, cx);
        let view = match self.tabs[index].view {
            TabView::Wysiwyg => TabView::Source,
            TabView::Source => TabView::Wysiwyg,
        };
        if view == TabView::Wysiwyg {
            let source = self.tabs[index].markdown().unwrap().source.clone();
            let extensions = self.markdown_extensions.clone();
            if BlockEditorModel::from_markdown(&source, extensions).is_err() {
                self.set_status(self.t("app.parse_error"));
                cx.notify();
                return;
            }
            self.tabs[index].view = view;
            if let Some(editor) = self.ensure_editor(index, window, cx) {
                editor.update(cx, |state, cx| {
                    let _ = state.set_source(&source, cx);
                    state.focus(window, cx);
                });
            }
        } else if let Some(editor) = self.ensure_source_editor(index, window, cx) {
            self.tabs[index].view = view;
            let source = self.tabs[index].markdown().unwrap().source.clone();
            editor.update(cx, |state, cx| {
                state.set_value(source, window, cx);
                state.focus(window, cx);
            });
        }
        cx.notify();
    }

    fn apply_pending_reveal(
        &mut self,
        index: usize,
        editor: &Entity<BlockEditorState>,
        cx: &mut Context<Self>,
    ) {
        let Some((tab, block, select)) = self.pending_reveal else {
            return;
        };
        if tab != index {
            return;
        }
        self.pending_reveal = None;
        if select {
            let selection = {
                let state = editor.read(cx);
                block_selection(state.model(), block, select)
            };
            if let Some(selection) = selection {
                editor.update(cx, |state, cx| {
                    let _ = state.set_selection(selection, cx);
                    state.reveal_caret(cx);
                });
            }
        } else {
            editor.update(cx, |state, cx| {
                let _ = state.reveal_top_level(block, cx);
            });
        }
    }

    fn open_atom_editor(&mut self, tab: usize, atom: AtomRef, cx: &mut Context<Self>) {
        self.link_editor = None;
        self.atom_editor = Some(AtomEditor {
            tab,
            atom,
            input: None,
            error: None,
            closing: false,
        });
        cx.notify();
    }

    fn apply_atom_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, atom, input, closing)) = self.atom_editor.as_ref().map(|editor| {
            (
                editor.tab,
                editor.atom.clone(),
                editor.input.clone(),
                editor.closing,
            )
        }) else {
            return;
        };
        if closing {
            return;
        }
        let Some(input) = input else {
            return;
        };
        let markdown = input.read(cx).value().to_string();
        let Some(target) = self.tabs.get(tab).and_then(|tab| tab.editor.clone()) else {
            return;
        };
        let result = target.update(cx, |state, cx| state.replace_atom(&atom, &markdown, cx));
        match result {
            Ok(()) => {
                target.update(cx, |state, cx| state.focus(window, cx));
                self.close_atom_editor(cx);
            }
            Err(error) => {
                if let Some(editor) = self.atom_editor.as_mut() {
                    editor.error = Some(error.to_string());
                }
                cx.notify();
            }
        }
    }

    fn remove_atom_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, atom, closing)) = self
            .atom_editor
            .as_ref()
            .map(|editor| (editor.tab, editor.atom.clone(), editor.closing))
        else {
            return;
        };
        if closing {
            return;
        }
        let Some(target) = self.tabs.get(tab).and_then(|tab| tab.editor.clone()) else {
            return;
        };
        let result = target.update(cx, |state, cx| state.remove_atom(&atom, cx));
        match result {
            Ok(()) => {
                target.update(cx, |state, cx| state.focus(window, cx));
                self.close_atom_editor(cx);
            }
            Err(error) => {
                self.set_status(error.to_string());
                cx.notify();
            }
        }
    }

    fn apply_link_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((tab, input, closing)) = self
            .link_editor
            .as_ref()
            .map(|editor| (editor.tab, editor.input.clone(), editor.closing))
        else {
            return;
        };
        if closing {
            return;
        }
        let Some(input) = input else {
            return;
        };
        let url = input.read(cx).value().to_string();
        let Some(target) = self.tabs.get(tab).and_then(|tab| tab.editor.clone()) else {
            return;
        };
        let url = url.trim();
        target.update(cx, |state, cx| {
            state.set_link((!url.is_empty()).then_some(url), cx);
            state.focus(window, cx);
        });
        self.close_link_editor(cx);
    }

    fn follow_link(&mut self, tab: usize, url: &str, cx: &mut Context<Self>) {
        if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
            if let Err(error) = open::that_detached(url) {
                self.set_status(format!("{}: {error}", self.t("app.error")));
            }
            cx.notify();
            return;
        }
        let Some(base) = self.tabs.get(tab).and_then(|tab| tab.path().parent()) else {
            return;
        };
        let path = base.join(url);
        if path.is_file() {
            self.open_file(path, cx);
        } else {
            self.set_status(self.t("app.link_not_found"));
            cx.notify();
        }
    }

    fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.locale = self.locale.other();
        self.settings.language = self.locale.code().to_string();
        self.persist_settings();
        cx.notify();
    }

    fn open_palette(&mut self, kind: PaletteKind, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match kind {
            PaletteKind::QuickOpen => self.t("app.quick_open_placeholder"),
            PaletteKind::Commands => self.t("app.command_placeholder"),
            PaletteKind::Search => self.t("app.search_placeholder"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let handle = input.read(cx).focus_handle(cx).clone();
        window.focus(&handle, cx);
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Change => {
                if let Some(palette) = this.palette.as_mut() {
                    palette.selected = 0;
                }
                cx.notify();
            }
            InputEvent::PressEnter {
                secondary: false, ..
            } => {
                this.activate_selected_palette_item(cx);
            }
            _ => {}
        })
        .detach();
        self.palette = Some(Palette {
            kind,
            input,
            selected: 0,
            closing: false,
        });
        cx.notify();
    }

    fn close_palette(&mut self, cx: &mut Context<Self>) {
        let Some(palette) = self.palette.as_mut() else {
            return;
        };
        if palette.closing {
            return;
        }
        palette.closing = true;
        cx.notify();
        Self::schedule_overlay_clear(cx, |state| {
            if state
                .palette
                .as_ref()
                .is_some_and(|palette| palette.closing)
            {
                state.palette = None;
            }
        });
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_open = true;
        self.settings_closing = false;
        cx.notify();
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if !self.settings_open || self.settings_closing {
            return;
        }
        self.settings_closing = true;
        cx.notify();
        Self::schedule_overlay_clear(cx, |state| {
            if state.settings_closing {
                state.settings_open = false;
                state.settings_closing = false;
            }
        });
    }

    fn close_atom_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.atom_editor.as_mut() else {
            return;
        };
        if editor.closing {
            return;
        }
        editor.closing = true;
        cx.notify();
        Self::schedule_overlay_clear(cx, |state| {
            if state
                .atom_editor
                .as_ref()
                .is_some_and(|editor| editor.closing)
            {
                state.atom_editor = None;
            }
        });
    }

    fn close_link_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.link_editor.as_mut() else {
            return;
        };
        if editor.closing {
            return;
        }
        editor.closing = true;
        cx.notify();
        Self::schedule_overlay_clear(cx, |state| {
            if state
                .link_editor
                .as_ref()
                .is_some_and(|editor| editor.closing)
            {
                state.link_editor = None;
            }
        });
    }

    fn palette_query(&self, cx: &App) -> String {
        self.palette
            .as_ref()
            .map(|palette| palette.input.read(cx).value().to_lowercase())
            .unwrap_or_default()
    }

    fn palette_items(&self, cx: &App) -> Vec<PaletteItem> {
        let Some(palette) = self.palette.as_ref() else {
            return Vec::new();
        };
        let query = self.palette_query(cx);
        match palette.kind {
            PaletteKind::QuickOpen => {
                let Some(workspace) = self.workspace.as_ref() else {
                    return Vec::new();
                };
                workspace
                    .openable_files()
                    .filter(|entry| {
                        query.is_empty()
                            || entry.name.to_lowercase().contains(&query)
                            || workspace
                                .relative(&entry.path)
                                .to_lowercase()
                                .contains(&query)
                    })
                    .take(40)
                    .map(|entry| PaletteItem::File(entry.path.clone()))
                    .collect()
            }
            PaletteKind::Commands => {
                let mut items: Vec<_> = [
                    CommandId::NewNote,
                    CommandId::OpenFolder,
                    CommandId::Save,
                    CommandId::ExportHtml,
                    CommandId::ExportPdf,
                    CommandId::ToggleTheme,
                    CommandId::ToggleSidebar,
                    CommandId::ToggleOutline,
                    CommandId::Settings,
                    CommandId::ToggleSourceMode,
                ]
                .into_iter()
                .filter(|command| {
                    query.is_empty() || self.command_label(*command).to_lowercase().contains(&query)
                })
                .map(PaletteItem::Command)
                .collect();
                items.truncate(30);
                items
            }
            PaletteKind::Search => {
                if query.trim().is_empty() {
                    return Vec::new();
                }
                let Some(workspace) = self.workspace.as_ref() else {
                    return Vec::new();
                };
                let mut hits = Vec::new();
                for entry in workspace.markdown_files() {
                    if hits.len() >= 40 {
                        break;
                    }
                    let Some(source) = read_searchable(&entry.path) else {
                        continue;
                    };
                    for (line_index, line) in source.lines().enumerate() {
                        if line.to_lowercase().contains(&query) {
                            hits.push(PaletteItem::SearchHit {
                                path: entry.path.clone(),
                                line: line_index + 1,
                                preview: line.trim().chars().take(120).collect(),
                            });
                            if hits.len() >= 40 {
                                break;
                            }
                        }
                    }
                }
                hits
            }
        }
    }

    fn activate_selected_palette_item(&mut self, cx: &mut Context<Self>) {
        let items = self.palette_items(cx);
        let selected = self
            .palette
            .as_ref()
            .map(|palette| palette.selected)
            .unwrap_or(0);
        if let Some(item) = items.get(selected).cloned() {
            self.activate_palette_item(item, cx);
        }
    }

    fn activate_palette_item(&mut self, item: PaletteItem, cx: &mut Context<Self>) {
        if self.palette.as_ref().is_some_and(|palette| palette.closing) {
            return;
        }
        self.close_palette(cx);
        match item {
            PaletteItem::File(path) => {
                self.open_file(path, cx);
            }
            PaletteItem::SearchHit { path, line, .. } => {
                self.open_file(path, cx);
                if let Some(index) = self
                    .active_tab()
                    .and_then(Tab::markdown)
                    .and_then(|document| document.block_index_for_line(line))
                {
                    self.reveal_block(index, true, cx);
                }
            }
            PaletteItem::Command(command) => self.execute_command(command, cx),
        }
    }

    fn command_label(&self, command: CommandId) -> String {
        match command {
            CommandId::NewNote => self.t("app.new_note"),
            CommandId::OpenFolder => self.t("app.open_folder"),
            CommandId::Save => self.t("app.save"),
            CommandId::ExportHtml => self.t("app.export_html"),
            CommandId::ExportPdf => self.t("app.export_pdf"),
            CommandId::ToggleTheme => self.t("app.theme"),
            CommandId::ToggleSidebar => self.t("app.toggle_sidebar"),
            CommandId::ToggleOutline => self.t("app.toggle_outline"),
            CommandId::Settings => self.t("app.settings"),
            CommandId::ToggleSourceMode => self.t("app.toggle_source_mode"),
        }
    }

    fn execute_command(&mut self, command: CommandId, cx: &mut Context<Self>) {
        match command {
            CommandId::NewNote => self.new_note(cx),
            CommandId::OpenFolder => self.choose_workspace(cx),
            CommandId::Save => self.save_active(cx),
            CommandId::ExportHtml => self.export_html(cx),
            CommandId::ExportPdf => self.export_pdf(cx),
            CommandId::ToggleTheme => {
                let dark = cx.theme().is_dark();
                self.settings.theme = if dark {
                    ThemePreference::Light
                } else {
                    ThemePreference::Dark
                };
                Theme::change(
                    if dark {
                        ThemeMode::Light
                    } else {
                        ThemeMode::Dark
                    },
                    None,
                    cx,
                );
                self.refresh_editor_styles(cx);
                self.persist_settings();
                cx.notify();
            }
            CommandId::ToggleSidebar => {
                self.sidebar_visible = !self.sidebar_visible;
                cx.notify();
            }
            CommandId::ToggleOutline => {
                self.outline_visible = !self.outline_visible;
                cx.notify();
            }
            CommandId::Settings => {
                self.settings_open = !self.settings_open;
                cx.notify();
            }
            CommandId::ToggleSourceMode => {
                self.pending_source_toggle = true;
                cx.notify();
            }
        }
    }

    fn resolve_conflict_keep_local(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.conflict_tab else {
            return;
        };
        let Some(path) = self.tabs.get(index).map(|tab| tab.path().to_path_buf()) else {
            self.conflict_tab = None;
            return;
        };
        self.sync_tab_source(index, cx);
        let Some(document) = self.tabs[index].markdown_mut() else {
            self.conflict_tab = None;
            return;
        };
        match document.save() {
            Ok(()) => {
                self.conflict_tab = None;
                self.ignored_file_events.insert(path);
                self.set_status(self.t("app.saved"));
            }
            Err(error) => {
                self.set_status(format!("{}: {error}", self.t("app.error")));
            }
        }
        self.sync_file_watcher();
        cx.notify();
    }

    fn resolve_conflict_reload(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.conflict_tab else {
            return;
        };
        let Some(path) = self.tabs.get(index).map(|tab| tab.path().to_path_buf()) else {
            self.conflict_tab = None;
            return;
        };
        match MarkdownDocument::open(&path) {
            Ok(doc) => {
                self.tabs[index].content = TabContent::Markdown(doc);
                self.reload_editors_from_disk(index, cx);
                self.conflict_tab = None;
                self.set_status(self.t("app.external_reload"));
            }
            Err(error) => self.set_status(format!("{}: {error}", self.t("app.error"))),
        }
        self.sync_file_watcher();
        cx.notify();
    }

    fn on_save(&mut self, _: &SaveDocument, _: &mut Window, cx: &mut Context<Self>) {
        self.save_active(cx);
    }

    fn on_new_note(&mut self, _: &NewNote, _: &mut Window, cx: &mut Context<Self>) {
        self.new_note(cx);
    }

    fn on_open_folder(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.choose_workspace(cx);
    }

    fn on_toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        cx.notify();
    }

    fn on_toggle_outline(&mut self, _: &ToggleOutline, _: &mut Window, cx: &mut Context<Self>) {
        self.outline_visible = !self.outline_visible;
        cx.notify();
    }

    fn on_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        if self.settings_open && !self.settings_closing {
            self.close_settings(cx);
        } else {
            self.open_settings(cx);
        }
    }

    fn on_quick_open(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(PaletteKind::QuickOpen, window, cx);
    }

    fn on_command_palette(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_palette(PaletteKind::Commands, window, cx);
    }

    fn on_export_html(&mut self, _: &ExportHtml, _: &mut Window, cx: &mut Context<Self>) {
        self.export_html(cx);
    }

    fn on_export_pdf(&mut self, _: &ExportPdf, _: &mut Window, cx: &mut Context<Self>) {
        self.export_pdf(cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_tab {
            self.request_close_tab(index, cx);
        }
    }

    fn on_cancel(&mut self, _: &Cancel, _: &mut Window, cx: &mut Context<Self>) {
        if self.atom_editor.is_some() {
            self.close_atom_editor(cx);
        } else if self.link_editor.is_some() {
            self.close_link_editor(cx);
        } else if self.pending_close.is_some() {
            self.pending_close = None;
        } else if self.conflict_tab.is_some() {
            self.conflict_tab = None;
        } else if self.settings_open {
            self.close_settings(cx);
        } else if self.palette.is_some() {
            self.close_palette(cx);
        }
        cx.notify();
    }

    fn on_toggle_source_mode(
        &mut self,
        _: &ToggleSourceMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_source_mode(window, cx);
    }

    fn rail_button(
        &self,
        id: &'static str,
        icon: AssetIconName,
        active: bool,
        cx: &mut Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> AnyElement {
        let colors = self.colors(cx);
        let background = if active {
            colors.rail_active
        } else {
            colors.rail_hover.opacity(0.0)
        };
        let foreground = if active {
            colors.rail_text_active
        } else {
            colors.rail_text
        };
        let hover_background = if active {
            colors.rail_active
        } else {
            colors.rail_hover
        };
        let hover_foreground = colors.rail_text_active;
        div()
            .id(id)
            .size(px(36.))
            .mb(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(9.))
            .bg(background)
            .cursor_pointer()
            .hover(move |style| style.bg(hover_background).text_color(hover_foreground))
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
            .child(Icon::new(icon).with_size(px(17.)).text_color(foreground))
            .into_any_element()
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let search_active = self
            .palette
            .as_ref()
            .is_some_and(|palette| palette.kind == PaletteKind::Search && !palette.closing);
        let avatar = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.root.file_name())
            .and_then(|name| name.to_str())
            .and_then(|name| name.chars().find(|character| !character.is_whitespace()))
            .map(|character| character.to_uppercase().to_string())
            .unwrap_or_else(|| "S".to_string());
        div()
            .w(px(56.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(12.))
            .pb(px(10.))
            .bg(colors.rail)
            .child(
                div()
                    .size(px(36.))
                    .mb(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.))
                    .bg(colors.rail_active)
                    .child(brand_image(22.0)),
            )
            .child(self.rail_button(
                "rail-notes",
                AssetIconName::BookOpen,
                self.sidebar_visible,
                cx,
                |this, _, cx| {
                    this.sidebar_visible = !this.sidebar_visible;
                    cx.notify();
                },
            ))
            .child(self.rail_button(
                "rail-search",
                AssetIconName::Search,
                search_active,
                cx,
                |this, window, cx| this.open_palette(PaletteKind::Search, window, cx),
            ))
            .child(self.rail_button(
                "rail-outline",
                AssetIconName::PanelRight,
                self.outline_visible,
                cx,
                |this, _, cx| {
                    this.outline_visible = !this.outline_visible;
                    cx.notify();
                },
            ))
            .child(self.rail_button(
                "rail-export",
                AssetIconName::ArrowDown,
                false,
                cx,
                |this, _, cx| this.export_html(cx),
            ))
            .child(
                div()
                    .w(px(24.))
                    .h(px(1.))
                    .my(px(8.))
                    .bg(colors.rail_separator),
            )
            .child(self.rail_button(
                "rail-refresh",
                AssetIconName::RefreshCw,
                false,
                cx,
                |this, _, cx| this.refresh_workspace(cx),
            ))
            .child(div().flex_1())
            .child(self.rail_button(
                "rail-settings",
                AssetIconName::Settings,
                self.settings_open,
                cx,
                |this, _, cx| this.open_settings(cx),
            ))
            .child(
                div()
                    .mt(px(6.))
                    .size(px(30.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(colors.rail_active)
                    .text_size(px(10.5))
                    .text_color(colors.rail_text)
                    .child(avatar),
            )
            .into_any_element()
    }

    fn render_sidebar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let accent_hover = colors.accent_deep;
        let workspace_name = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.root.file_name())
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.t("app.workspace"));
        let file_count = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.openable_files().count())
            .unwrap_or(0);

        let mut entries: Vec<AnyElement> = Vec::new();
        if let Some(workspace) = self.workspace.as_ref() {
            for entry in workspace.visible_entries(&self.collapsed_dirs) {
                entries.push(self.render_file_entry(entry, window, cx));
            }
        }

        div()
            .w(px(234.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(colors.sidebar)
            .border_r_1()
            .border_color(colors.border)
            .child(
                div()
                    .h(px(50.))
                    .flex_shrink_0()
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child(self.t("app.library")),
                    )
                    .child(
                        div()
                            .id("sidebar-collapse")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.row_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sidebar_visible = !this.sidebar_visible;
                                cx.notify();
                            }))
                            .child(
                                Icon::new(AssetIconName::PanelLeftClose)
                                    .with_size(px(14.))
                                    .text_color(colors.faint),
                            ),
                    ),
            )
            .child(
                div()
                    .id("workspace-switch")
                    .mx(px(10.))
                    .mb(px(10.))
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.paper)
                    .cursor_pointer()
                    .hover(|style| style.border_color(colors.border_strong))
                    .on_click(cx.listener(|this, _, _, cx| this.choose_workspace(cx)))
                    .child(
                        Icon::new(AssetIconName::Folder)
                            .with_size(px(13.))
                            .text_color(colors.faint),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(colors.text_secondary)
                            .child(workspace_name),
                    )
                    .child(
                        Icon::new(AssetIconName::ChevronDown)
                            .with_size(px(12.))
                            .text_color(colors.faint),
                    ),
            )
            .child(
                div()
                    .id("sidebar-new")
                    .mx(px(10.))
                    .mb(px(12.))
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .rounded(px(7.))
                    .bg(colors.accent)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.rail_text_active)
                    .cursor_pointer()
                    .hover(move |style| style.bg(accent_hover))
                    .on_click(cx.listener(|this, _, _, cx| this.new_note(cx)))
                    .child(
                        Icon::new(AssetIconName::Plus)
                            .with_size(px(13.))
                            .text_color(colors.rail_text_active),
                    )
                    .child(self.t("app.new_note")),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(4.))
                    .pb(px(8.))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(9.5))
                    .text_color(colors.faint)
                    .child(self.t("app.files"))
                    .child(div().flex_1().h(px(1.)).bg(colors.border))
                    .child(file_count.to_string()),
            )
            .child(
                div()
                    .id("file-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .pb(px(4.))
                    .when(self.workspace.is_none(), |this| {
                        this.child(
                            div()
                                .px(px(8.))
                                .py(px(16.))
                                .text_size(px(11.5))
                                .text_color(colors.faint)
                                .child(self.t("app.no_workspace")),
                        )
                    })
                    .children(entries),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .p(px(8.))
                    .border_t_1()
                    .border_color(colors.border)
                    .flex()
                    .gap(px(2.))
                    .child(
                        div()
                            .id("sidebar-open")
                            .flex_1()
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(7.))
                            .rounded(px(6.))
                            .text_size(px(11.5))
                            .text_color(colors.muted)
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.row_hover).text_color(colors.text))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_workspace(cx)))
                            .child(
                                Icon::new(AssetIconName::FolderOpen)
                                    .with_size(px(13.))
                                    .text_color(colors.muted),
                            )
                            .child(self.t("app.open_folder")),
                    )
                    .child(
                        div()
                            .id("sidebar-refresh")
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.row_hover))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_workspace(cx)))
                            .child(
                                Icon::new(AssetIconName::RefreshCw)
                                    .with_size(px(13.))
                                    .text_color(colors.muted),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_file_entry(
        &self,
        entry: &FileEntry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = self.colors(cx);
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        let collapsed = is_dir && self.collapsed_dirs.contains(&entry.path);
        let active = self
            .active_tab()
            .is_some_and(|tab| tab.path() == entry.path);
        let dirty = !is_dir
            && self
                .tabs
                .iter()
                .find(|tab| tab.path() == entry.path)
                .is_some_and(Tab::dirty);
        let child_count = if is_dir {
            self.workspace
                .as_ref()
                .map(|workspace| {
                    workspace
                        .entries
                        .iter()
                        .filter(|candidate| {
                            !candidate.is_dir && candidate.path.starts_with(&entry.path)
                        })
                        .count()
                })
                .unwrap_or(0)
        } else {
            0
        };
        let path_key = entry.path.to_string_lossy().to_string();
        let background = gpui_kit::base::motion::transition(
            ("file-active", path_key.clone()),
            if active {
                colors.accent_soft
            } else {
                colors.accent_soft.opacity(0.0)
            },
            ui_motion::fast_transition(),
            window,
            cx,
        );
        let chevron_turn = gpui_kit::base::motion::transition(
            ("folder-chevron", path_key),
            if collapsed { 0.0 } else { 1.0 },
            ui_motion::fast_transition(),
            window,
            cx,
        );
        let icon_color = if active { colors.accent } else { colors.faint };
        let entry_icon = if is_dir {
            Icon::new(AssetIconName::Folder)
                .with_size(px(13.))
                .text_color(icon_color)
                .into_any_element()
        } else if entry.is_image {
            Icon::new(AssetIconName::GalleryVerticalEnd)
                .with_size(px(13.))
                .text_color(icon_color)
                .into_any_element()
        } else {
            Icon::new(AssetIconName::FileText)
                .with_size(px(13.))
                .text_color(icon_color)
                .into_any_element()
        };
        let text_color = if active {
            colors.accent_deep
        } else if is_dir {
            colors.muted
        } else {
            colors.text_secondary
        };
        div()
            .id(ElementId::Name(
                format!("file-{}", entry.path.to_string_lossy()).into(),
            ))
            .h(px(28.))
            .pl(px(8.0 + entry.depth as f32 * 16.0))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(7.))
            .rounded(px(6.))
            .bg(background)
            .cursor_pointer()
            .hover(|style| {
                if active {
                    style.bg(colors.accent_soft)
                } else {
                    style.bg(colors.row_hover)
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_dir {
                    this.toggle_directory(path.clone(), cx);
                } else {
                    this.open_file(path.clone(), cx);
                }
            }))
            .when(is_dir, |this| {
                this.child(
                    div()
                        .w(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(AssetIconName::ChevronRight)
                                .with_size(px(10.))
                                .text_color(colors.faint)
                                .rotate(radians(std::f32::consts::FRAC_PI_2 * chevron_turn)),
                        ),
                )
            })
            .child(entry_icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(if is_dir { 12.0 } else { 12.5 }))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(text_color)
                    .child(entry.name.clone()),
            )
            .when(is_dir && child_count > 0, |this| {
                this.child(
                    div()
                        .text_size(px(9.5))
                        .text_color(colors.faint)
                        .child(child_count.to_string()),
                )
            })
            .when(dirty, |this| {
                this.child(div().size(px(5.)).rounded_full().bg(colors.accent))
            })
            .into_any_element()
    }

    fn render_tabs(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let mut tabs = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = self.active_tab == Some(index);
            let background = gpui_kit::base::motion::transition(
                (("tab", index), "background"),
                if active {
                    colors.paper
                } else {
                    colors.paper.opacity(0.0)
                },
                ui_motion::fast_transition(),
                window,
                cx,
            );
            let icon_color = gpui_kit::base::motion::transition(
                (("tab", index), "icon"),
                if active { colors.accent } else { colors.faint },
                ui_motion::fast_transition(),
                window,
                cx,
            );
            let tab_icon = if tab.is_markdown() {
                Icon::new(AssetIconName::FileText)
                    .with_size(px(13.))
                    .text_color(icon_color)
            } else {
                Icon::new(AssetIconName::GalleryVerticalEnd)
                    .with_size(px(13.))
                    .text_color(icon_color)
            };
            let dirty = tab.dirty();
            tabs.push(
                div()
                    .id(("tab", index))
                    .h(px(26.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if active {
                        colors.border
                    } else {
                        colors.border.opacity(0.0)
                    })
                    .bg(background)
                    .text_size(px(12.))
                    .text_color(if active { colors.text } else { colors.muted })
                    .cursor_pointer()
                    .hover(|style| {
                        style.bg(if active {
                            colors.paper
                        } else {
                            colors.row_hover
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if index >= this.tabs.len() {
                            return;
                        }
                        this.active_tab = Some(index);
                        this.active_outline = None;
                        this.atom_editor = None;
                        this.link_editor = None;
                        this.pending_reveal = None;
                        cx.notify();
                    }))
                    .child(tab_icon)
                    .child(
                        div()
                            .max_w(px(140.))
                            .truncate()
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .child(tab.title()),
                    )
                    .when(dirty, |this| {
                        this.child(div().size(px(5.)).rounded_full().bg(colors.accent))
                    })
                    .child(
                        div()
                            .id(("tab-close", index))
                            .debug_selector(move || format!("tab-close-{index}"))
                            .size(px(16.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|style| style.bg(colors.border))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.request_close_tab(index, cx);
                            }))
                            .child(
                                Icon::new(AssetIconName::Close)
                                    .with_size(px(10.))
                                    .text_color(colors.faint),
                            ),
                    ),
            );
        }
        div()
            .h(px(36.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .bg(colors.tab_bar)
            .border_b_1()
            .border_color(colors.border)
            .children(tabs)
            .child(
                div()
                    .id("tab-add")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.row_hover))
                    .on_click(cx.listener(|this, _, _, cx| this.new_note(cx)))
                    .child(
                        Icon::new(AssetIconName::Plus)
                            .with_size(px(12.))
                            .text_color(colors.faint),
                    ),
            )
            .into_any_element()
    }

    fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let Some(index) = self.active_tab else {
            return self.render_empty_editor(cx);
        };
        if self.pending_source_toggle {
            self.pending_source_toggle = false;
            if self.tabs[index].is_markdown() {
                self.toggle_source_mode(window, cx);
            }
        }
        let content_width = px(self.settings.content_width + 80.0);
        let inner = match &self.tabs[index].content {
            TabContent::Markdown(_) => match self.tabs[index].view {
                TabView::Wysiwyg => {
                    let Some(editor) = self.ensure_editor(index, window, cx) else {
                        return self.render_source_mode(index, window, cx);
                    };
                    self.apply_pending_reveal(index, &editor, cx);
                    div()
                        .w_full()
                        .max_w(content_width)
                        .mx_auto()
                        .px(px(40.))
                        .pb(px(4.))
                        .child(MarkdownEditor::new(&editor).w_full().min_h(px(400.)))
                        .into_any_element()
                }
                TabView::Source => self.render_source_mode(index, window, cx),
            },
            TabContent::Image(document) => {
                self.render_image_view(document, content_width, window, cx)
            }
        };
        let scroll = self.tabs[index].scroll.clone();
        div()
            .id("editor-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .bg(colors.paper)
            .text_size(px(self.settings.font_size))
            .line_height(px(self.settings.font_size * 1.8))
            .child(div().h(px(34.)))
            .child(inner)
            .child(div().h(px(60.)))
            .into_any_element()
    }

    fn render_image_view(
        &self,
        document: &ImageDocument,
        content_width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = self.colors(cx);
        let viewport_height = f32::from(window.viewport_size().height);
        let max_height = (viewport_height - 190.0).max(240.0);
        let max_width = f32::from(content_width);
        let image = img(ImageSource::Image(document.image.clone())).object_fit(ObjectFit::Contain);
        let image = if let Some((width, height)) =
            scaled_image_size(document.dimensions, max_width, max_height)
        {
            image.w(px(width)).h(px(height))
        } else {
            image.w(px(max_width)).h(px(max_height))
        };
        let relative = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.relative(&document.path))
            .unwrap_or_else(|| document.title());

        div()
            .w_full()
            .max_w(content_width)
            .mx_auto()
            .px(px(40.))
            .py_4()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.app_bg)
                    .p(px(8.))
                    .child(image),
            )
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(px(11.))
                    .text_color(colors.faint)
                    .child(relative),
            )
            .into_any_element()
    }

    fn render_source_mode(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(editor) = self.ensure_source_editor(index, window, cx) else {
            return div().into_any_element();
        };
        let reload = if self
            .pending_source_reload
            .as_ref()
            .is_some_and(|(tab, _)| *tab == index)
        {
            self.pending_source_reload.take().map(|(_, source)| source)
        } else {
            None
        };
        if let Some(source) = reload {
            editor.update(cx, |state, cx| state.set_value(source, window, cx));
        }
        let colors = self.colors(cx);
        let content_width = px(self.settings.content_width + 80.0);
        div()
            .w_full()
            .max_w(content_width)
            .mx_auto()
            .px(px(40.))
            .pt(px(10.))
            .child(
                div()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.control_bg)
                    .p(px(16.))
                    .child(
                        Textarea::new(&editor)
                            .appearance(false)
                            .bordered(false)
                            .w_full()
                            .min_h(px(400.))
                            .text_size(px(self.settings.font_size * 0.88))
                            .font_family(cx.theme().mono_font_family.clone()),
                    ),
            )
            .into_any_element()
    }

    fn render_empty_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let accent_hover = colors.accent_deep;
        let content = div()
            .w_full()
            .max_w(px(520.))
            .mx_auto()
            .py(px(120.))
            .px_8()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(
                div()
                    .size(px(60.))
                    .rounded(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(colors.rail)
                    .child(brand_image(36.0)),
            )
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(colors.text)
                    .child("Scroll"),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.text)
                    .child(self.t("app.welcome")),
            )
            .child(
                div()
                    .text_sm()
                    .text_center()
                    .text_color(colors.muted)
                    .child(self.t("app.welcome_hint")),
            )
            .child(
                div()
                    .mt(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .id("welcome-open")
                            .h(px(32.))
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .rounded(px(7.))
                            .bg(colors.accent)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.rail_text_active)
                            .cursor_pointer()
                            .hover(move |style| style.bg(accent_hover))
                            .on_click(cx.listener(|this, _, _, cx| this.choose_workspace(cx)))
                            .child(
                                Icon::new(AssetIconName::FolderOpen)
                                    .with_size(px(14.))
                                    .text_color(colors.rail_text_active),
                            )
                            .child(self.t("app.open_folder")),
                    )
                    .when(self.workspace.is_some(), |this| {
                        this.child(
                            div()
                                .id("welcome-new")
                                .h(px(32.))
                                .px(px(14.))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(colors.border)
                                .bg(colors.paper)
                                .text_size(px(12.5))
                                .text_color(colors.text_secondary)
                                .cursor_pointer()
                                .hover(|style| style.bg(colors.row_hover))
                                .on_click(cx.listener(|this, _, _, cx| this.new_note(cx)))
                                .child(
                                    Icon::new(AssetIconName::Plus)
                                        .with_size(px(14.))
                                        .text_color(colors.muted),
                                )
                                .child(self.t("app.new_note")),
                        )
                    }),
            );

        div()
            .flex_1()
            .min_h_0()
            .id("empty-scroll")
            .overflow_y_scroll()
            .bg(colors.paper)
            .child(content)
            .into_any_element()
    }

    fn inspector_tab_button(
        &self,
        tab: InspectorTab,
        label: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = self.colors(cx);
        let active = self.inspector_tab == tab;
        div()
            .id(match tab {
                InspectorTab::Outline => "inspector-outline",
                InspectorTab::Info => "inspector-info",
            })
            .relative()
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_size(px(11.5))
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if active { colors.text } else { colors.faint })
            .hover(|style| {
                style.text_color(if active {
                    colors.text
                } else {
                    colors.text_secondary
                })
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.inspector_tab = tab;
                cx.notify();
            }))
            .when(active, |this| {
                this.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(2.))
                        .bg(colors.accent),
                )
            })
            .child(label)
            .into_any_element()
    }

    fn render_outline(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let header = div()
            .h(px(44.))
            .flex_shrink_0()
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(18.))
            .border_b_1()
            .border_color(colors.border)
            .child(self.inspector_tab_button(InspectorTab::Outline, self.t("app.outline"), cx))
            .child(self.inspector_tab_button(InspectorTab::Info, self.t("app.doc_info"), cx));

        let body: AnyElement = if let Some(tab) = self.active_tab()
            && let Some(document) = tab.markdown()
        {
            let paragraphs = paragraph_count(document);
            let words = document.word_count();
            let characters = document.character_count();
            let reading = document.reading_minutes();
            let kv = |label: String, value: String| {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(px(3.))
                    .text_size(px(11.5))
                    .text_color(colors.muted)
                    .child(label)
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text_secondary)
                            .child(value),
                    )
            };
            match self.inspector_tab {
                InspectorTab::Outline => {
                    let outline = document.outline();
                    let active_block = self
                        .active_outline
                        .or_else(|| outline.first().map(|(_, _, index)| *index));
                    let rows: Vec<AnyElement> = outline
                        .into_iter()
                        .map(|(level, title, index)| {
                            let is_active = active_block == Some(index);
                            div()
                                .id(("outline", index))
                                .debug_selector(move || format!("outline-item-{index}"))
                                .relative()
                                .h(px(29.))
                                .pl(px(12.0 + level.saturating_sub(1) as f32 * 12.0))
                                .pr(px(9.))
                                .flex()
                                .items_center()
                                .rounded(px(6.))
                                .bg(if is_active {
                                    colors.accent_soft
                                } else {
                                    colors.accent_soft.opacity(0.0)
                                })
                                .text_size(px(if level == 1 { 12.0 } else { 11.5 }))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_active {
                                    colors.accent_deep
                                } else {
                                    colors.muted
                                })
                                .cursor_pointer()
                                .hover(|style| {
                                    if is_active {
                                        style.bg(colors.accent_soft).text_color(colors.accent_deep)
                                    } else {
                                        style.bg(colors.row_hover).text_color(colors.text)
                                    }
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.reveal_block(index, false, cx)
                                }))
                                .when(is_active, |this| {
                                    this.child(
                                        div()
                                            .absolute()
                                            .left(px(4.))
                                            .top(px(8.))
                                            .bottom(px(8.))
                                            .w(px(2.))
                                            .rounded_full()
                                            .bg(colors.accent),
                                    )
                                })
                                .child(div().min_w_0().flex_1().truncate().child(title))
                                .into_any_element()
                        })
                        .collect();
                    let max_offset = f32::from(tab.scroll.max_offset().y);
                    let offset = f32::from(tab.scroll.offset().y);
                    let progress = if max_offset > 0.0 {
                        (offset / max_offset).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let percent = (progress * 100.0).round() as i32;
                    let card = div()
                        .flex_shrink_0()
                        .mx(px(12.))
                        .mt(px(12.))
                        .mb(px(12.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.paper)
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .mb(px(9.))
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.faint)
                                .child(self.t("app.doc_info")),
                        )
                        .child(kv(self.t("app.word_count"), words.to_string()))
                        .child(kv(self.t("app.characters"), characters.to_string()))
                        .child(kv(self.t("app.paragraphs"), paragraphs.to_string()))
                        .child(kv(
                            self.t("app.reading_time"),
                            format!("{} {}", reading, self.t("app.minutes")),
                        ));
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .id("outline-list")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .px(px(8.))
                                .py(px(12.))
                                .when(rows.is_empty(), |this| {
                                    this.child(
                                        div()
                                            .px(px(6.))
                                            .py(px(8.))
                                            .text_size(px(11.5))
                                            .text_color(colors.faint)
                                            .child(self.t("app.no_document")),
                                    )
                                })
                                .children(rows),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .mx(px(14.))
                                .pt(px(12.))
                                .border_t_1()
                                .border_color(colors.border)
                                .child(
                                    div()
                                        .mb(px(6.))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .text_size(px(10.5))
                                        .text_color(colors.faint)
                                        .child(self.t("app.reading_progress"))
                                        .child(
                                            div()
                                                .text_color(colors.muted)
                                                .child(format!("{percent}%")),
                                        ),
                                )
                                .child(
                                    div()
                                        .h(px(2.))
                                        .w_full()
                                        .rounded_full()
                                        .bg(colors.border)
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(progress))
                                                .rounded_full()
                                                .bg(colors.accent)
                                                .opacity(0.8),
                                        ),
                                ),
                        )
                        .child(card)
                        .into_any_element()
                }
                InspectorTab::Info => {
                    let relative_path = self
                        .workspace
                        .as_ref()
                        .map(|workspace| workspace.relative(&document.path))
                        .unwrap_or_else(|| document.title());
                    let card = div()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.paper)
                        .p(px(12.))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .mb(px(9.))
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.faint)
                                .child(self.t("app.doc_info")),
                        )
                        .child(kv(self.t("app.path"), relative_path))
                        .child(kv(
                            self.t("app.format"),
                            self.t("app.markdown").to_uppercase(),
                        ))
                        .child(kv(
                            self.t("app.lines"),
                            document.source.lines().count().to_string(),
                        ))
                        .child(kv(self.t("app.paragraphs"), paragraphs.to_string()))
                        .child(kv(self.t("app.word_count"), words.to_string()))
                        .child(kv(self.t("app.characters"), characters.to_string()))
                        .child(kv(
                            self.t("app.reading_time"),
                            format!("{} {}", reading, self.t("app.minutes")),
                        ));
                    div()
                        .id("inspector-info-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(12.))
                        .py(px(12.))
                        .child(card)
                        .into_any_element()
                }
            }
        } else {
            div()
                .flex_1()
                .px(px(16.))
                .py(px(16.))
                .text_size(px(11.5))
                .text_color(colors.faint)
                .child(self.t("app.no_document"))
                .into_any_element()
        };

        div()
            .w(px(256.))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(colors.sidebar)
            .border_l_1()
            .border_color(colors.border)
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let active_tab = self.active_tab();
        let markdown_active = active_tab.is_some_and(Tab::is_markdown);
        let workspace_name = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.root.file_name())
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.t("app.workspace"));
        let title = active_tab
            .map(Tab::title)
            .unwrap_or_else(|| self.t("app.name"));
        let parent = match (active_tab, self.workspace.as_ref()) {
            (Some(tab), Some(workspace)) => {
                let relative = workspace.relative(tab.path());
                let parent = Path::new(&relative)
                    .parent()
                    .map(|path| path.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                if parent.is_empty() {
                    workspace_name
                } else {
                    parent
                }
            }
            _ => workspace_name,
        };
        let dirty = active_tab.is_some_and(Tab::dirty);
        let current_view = active_tab.map(|tab| tab.view).unwrap_or(TabView::Wysiwyg);
        let edit_active = current_view == TabView::Wysiwyg;
        let source_active = current_view == TabView::Source;

        div()
            .h(px(48.))
            .flex_shrink_0()
            .px(px(18.))
            .flex()
            .items_center()
            .gap(px(12.))
            .bg(colors.paper)
            .border_b_1()
            .border_color(colors.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_size(px(12.))
                    .text_color(colors.faint)
                    .child(div().truncate().child(parent))
                    .child(div().text_color(colors.border_strong).child("/"))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .child(title),
                    )
                    .when(dirty, |this| {
                        this.child(div().size(px(5.)).rounded_full().bg(colors.accent))
                    }),
            )
            .when(markdown_active, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .p(px(2.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.control_bg)
                        .child(
                            div()
                                .id("view-edit")
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(5.))
                                .text_size(px(11.5))
                                .font_weight(if edit_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if edit_active {
                                    colors.text
                                } else {
                                    colors.muted
                                })
                                .when(edit_active, |this| this.bg(colors.paper).shadow_xs())
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_tab_view(TabView::Wysiwyg, window, cx);
                                }))
                                .child(self.t("app.edit_mode")),
                        )
                        .child(
                            div()
                                .id("view-source")
                                .px(px(10.))
                                .py(px(4.))
                                .rounded(px(5.))
                                .text_size(px(11.5))
                                .font_weight(if source_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if source_active {
                                    colors.text
                                } else {
                                    colors.muted
                                })
                                .when(source_active, |this| this.bg(colors.paper).shadow_xs())
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.set_tab_view(TabView::Source, window, cx);
                                }))
                                .child(self.t("app.source_short")),
                        ),
                )
            })
            .child(
                div()
                    .id("top-search")
                    .h(px(28.))
                    .px(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.paper)
                    .text_size(px(11.5))
                    .text_color(colors.text_secondary)
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.row_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(PaletteKind::Search, window, cx)
                    }))
                    .child(
                        Icon::new(AssetIconName::Search)
                            .with_size(px(13.))
                            .text_color(colors.muted),
                    )
                    .child(self.t("app.search")),
            )
            .when(markdown_active, |this| {
                this.child(
                    div()
                        .id("top-export")
                        .h(px(28.))
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(colors.accent)
                        .bg(colors.paper)
                        .text_size(px(11.5))
                        .text_color(colors.accent_deep)
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.accent_soft))
                        .on_click(cx.listener(|this, _, _, cx| this.export_html(cx)))
                        .child(
                            Icon::new(AssetIconName::ArrowDown)
                                .with_size(px(13.))
                                .text_color(colors.accent),
                        )
                        .child(self.t("app.export")),
                )
                .child(
                    div()
                        .id("top-export-pdf")
                        .h(px(28.))
                        .px(px(9.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(7.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.paper)
                        .text_size(px(11.5))
                        .text_color(colors.text_secondary)
                        .cursor_pointer()
                        .hover(|style| style.bg(colors.row_hover))
                        .on_click(cx.listener(|this, _, _, cx| this.export_pdf(cx)))
                        .child(
                            Icon::new(AssetIconName::FileText)
                                .with_size(px(13.))
                                .text_color(colors.muted),
                        )
                        .child("PDF"),
                )
            })
            .child(
                div()
                    .id("top-more")
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.paper)
                    .cursor_pointer()
                    .hover(|style| style.bg(colors.row_hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(PaletteKind::Commands, window, cx)
                    }))
                    .child(
                        Icon::new(AssetIconName::Ellipsis)
                            .with_size(px(14.))
                            .text_color(colors.muted),
                    ),
            )
            .into_any_element()
    }

    fn render_statusbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let dot = || div().size(px(2.)).rounded_full().bg(colors.border_strong);
        let mut left: Vec<AnyElement> = Vec::new();
        let mut format: Option<String> = None;
        if let Some(tab) = self.active_tab() {
            match &tab.content {
                TabContent::Markdown(document) => {
                    let dirty = document.dirty();
                    left.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(colors.muted)
                            .child(div().size(px(5.)).rounded_full().bg(if dirty {
                                colors.accent
                            } else {
                                colors.good
                            }))
                            .child(if dirty {
                                self.t("app.unsaved")
                            } else {
                                self.t("app.saved")
                            })
                            .into_any_element(),
                    );
                    left.push(
                        div()
                            .child(format!("{} {}", document.word_count(), self.t("app.words")))
                            .into_any_element(),
                    );
                    left.push(dot().into_any_element());
                    left.push(
                        div()
                            .child(format!(
                                "{} {}",
                                document.source.lines().count(),
                                self.t("app.lines_short")
                            ))
                            .into_any_element(),
                    );
                    left.push(dot().into_any_element());
                    left.push(
                        div()
                            .child(format!(
                                "{} {}",
                                paragraph_count(document),
                                self.t("app.paragraphs_short")
                            ))
                            .into_any_element(),
                    );
                    format = Some(self.t("app.markdown").to_uppercase());
                }
                TabContent::Image(document) => {
                    let extension = document
                        .path
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .unwrap_or_default()
                        .to_uppercase();
                    let dimensions = document
                        .dimensions
                        .map(|(width, height)| format!(" · {width} × {height}"))
                        .unwrap_or_default();
                    format = Some(format!("{extension}{dimensions}"));
                }
            }
        }
        if !self.status.is_empty() {
            if !left.is_empty() {
                left.push(dot().into_any_element());
            }
            left.push(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(colors.text_secondary)
                    .child(self.status.clone())
                    .into_any_element(),
            );
        } else if left.is_empty() {
            left.push(
                div()
                    .min_w_0()
                    .truncate()
                    .child(self.t("app.footer_hint"))
                    .into_any_element(),
            );
        }
        let language = match self.locale {
            Locale::ZhCn => self.t("app.settings_language_zh"),
            Locale::EnUs => self.t("app.settings_language_en"),
        };
        let watching = self.file_watcher.is_some();
        div()
            .h(px(28.))
            .flex_shrink_0()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(14.))
            .bg(colors.sidebar)
            .border_t_1()
            .border_color(colors.border)
            .text_size(px(10.5))
            .text_color(colors.faint)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .children(left),
            )
            .when_some(format, |this, format| {
                this.child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.paper)
                        .text_size(px(9.5))
                        .text_color(colors.muted)
                        .child(format),
                )
            })
            .child(
                div()
                    .id("status-language")
                    .cursor_pointer()
                    .text_color(colors.muted)
                    .hover(|style| style.text_color(colors.text))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_language(cx)))
                    .child(language),
            )
            .when(watching, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_color(colors.good)
                        .child(div().size(px(5.)).rounded_full().bg(colors.good))
                        .child(self.t("app.file_watching")),
                )
            })
            .into_any_element()
    }

    fn render_palette(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let Some(palette) = self.palette.as_ref() else {
            return div().into_any_element();
        };
        let presence = ui_motion::overlay_presence("palette", !palette.closing).sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        let items = self.palette_items(cx);
        let selected = palette.selected.min(items.len().saturating_sub(1));
        let title = match palette.kind {
            PaletteKind::QuickOpen => self.t("app.quick_open"),
            PaletteKind::Commands => self.t("app.command_palette"),
            PaletteKind::Search => self.t("app.search_workspace"),
        };
        let title_icon = match palette.kind {
            PaletteKind::QuickOpen => IconName::Search,
            PaletteKind::Commands => IconName::SquareTerminal,
            PaletteKind::Search => IconName::Search,
        };
        let empty_message =
            if palette.kind == PaletteKind::Search && self.palette_query(cx).trim().is_empty() {
                self.t("app.search_hint")
            } else {
                self.t("app.no_results")
            };
        let rows: Vec<AnyElement> = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let (label, secondary, icon) = match item {
                    PaletteItem::File(path) => (
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or_default()
                            .to_string(),
                        self.workspace
                            .as_ref()
                            .map(|workspace| workspace.relative(path))
                            .unwrap_or_default(),
                        if is_image(path) {
                            AssetIconName::GalleryVerticalEnd
                        } else {
                            AssetIconName::FileText
                        },
                    ),
                    PaletteItem::Command(command) => (
                        self.command_label(*command),
                        String::new(),
                        AssetIconName::SquareTerminal,
                    ),
                    PaletteItem::SearchHit {
                        path,
                        line,
                        preview,
                    } => (
                        format!(
                            "{}:{line}  {preview}",
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or_default()
                        ),
                        String::new(),
                        AssetIconName::Search,
                    ),
                };
                let item = item.clone();
                let selected_background = gpui_kit::base::motion::transition(
                    (("palette-item", index), "selected"),
                    if index == selected {
                        colors.accent_soft
                    } else {
                        colors.accent_soft.opacity(0.0)
                    },
                    ui_motion::fast_transition(),
                    window,
                    cx,
                );
                div()
                    .id(("palette-item", index))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .flex()
                    .items_start()
                    .gap_2()
                    .bg(selected_background)
                    .hover(|style| style.bg(colors.accent_soft))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate_palette_item(item.clone(), cx)
                    }))
                    .child(
                        Icon::new(icon)
                            .with_size(px(15.))
                            .mt(px(1.))
                            .text_color(colors.muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(label))
                            .when(!secondary.is_empty(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .text_color(colors.muted)
                                        .child(secondary),
                                )
                            }),
                    )
                    .into_any_element()
            })
            .collect();

        div()
            .absolute()
            .inset_0()
            .id("palette-backdrop")
            .bg(rgba(0x00000066))
            .opacity(presence.progress)
            .flex()
            .justify_center()
            .pt(px(92.))
            .child(
                div()
                    .w(px(660.))
                    .max_h(px(520.))
                    .rounded_lg()
                    .bg(colors.paper)
                    .border_1()
                    .border_color(colors.border)
                    .shadow_lg()
                    .overflow_hidden()
                    .mt(ui_motion::overlay_lift(presence.progress))
                    .child(
                        div()
                            .px_4()
                            .pt_4()
                            .pb_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Icon::new(title_icon)
                                            .with_size(px(14.))
                                            .text_color(colors.muted),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colors.muted)
                                            .child(title),
                                    ),
                            )
                            .child(
                                Button::new("palette-close")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .compact()
                                    .tooltip(self.t("app.close"))
                                    .accessibility_label(self.t("app.close"))
                                    .on_click(cx.listener(|this, _, _, cx| this.close_palette(cx))),
                            ),
                    )
                    .child(
                        div().px_4().pb_3().child(
                            Input::new(&palette.input)
                                .appearance(false)
                                .bordered(false)
                                .w_full(),
                        ),
                    )
                    .child(
                        div()
                            .id("palette-results")
                            .max_h(px(400.))
                            .overflow_y_scroll()
                            .px_2()
                            .pb_2()
                            .children(rows)
                            .when(items.is_empty(), |this| {
                                this.child(
                                    div()
                                        .p_6()
                                        .text_center()
                                        .text_sm()
                                        .text_color(colors.muted)
                                        .child(empty_message),
                                )
                            }),
                    ),
            )
            .when(palette.kind == PaletteKind::Search, |this| {
                this.child(
                    div()
                        .px_4()
                        .pb_3()
                        .text_xs()
                        .text_color(colors.muted)
                        .child(self.t("app.search_skipped_large")),
                )
            })
            .into_any_element()
    }

    fn render_settings(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        if !self.settings_open {
            return div().into_any_element();
        }
        let presence =
            ui_motion::overlay_presence("settings", !self.settings_closing).sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        let language_label = if self.locale == Locale::ZhCn {
            self.t("app.settings_language_zh")
        } else {
            self.t("app.settings_language_en")
        };
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000066))
            .opacity(presence.progress)
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .w(px(540.))
                    .rounded_lg()
                    .bg(colors.paper)
                    .border_1()
                    .border_color(colors.border)
                    .shadow_lg()
                    .p_6()
                    .mt(ui_motion::overlay_lift(presence.progress))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .mb_5()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.t("app.settings")),
                            )
                            .child(
                                Button::new("settings-close")
                                    .icon(IconName::Close)
                                    .ghost()
                                    .small()
                                    .tooltip(self.t("app.close"))
                                    .accessibility_label(self.t("app.close"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_settings(cx);
                                    })),
                            ),
                    )
                    .child(self.settings_row(
                        self.t("app.theme"),
                        vec![
                            Button::new("theme-system")
                                .label(self.t("app.settings_theme_system"))
                                .small()
                                .when(
                                    self.settings.theme == ThemePreference::System,
                                    |button| button.primary(),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settings.theme = ThemePreference::System;
                                    apply_theme(&this.settings, window, cx);
                                    this.refresh_editor_styles(cx);
                                    this.persist_settings();
                                    cx.notify();
                                }))
                                .into_any_element(),
                            Button::new("theme-light")
                                .label(self.t("app.settings_theme_light"))
                                .small()
                                .when(
                                    self.settings.theme == ThemePreference::Light,
                                    |button| button.primary(),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settings.theme = ThemePreference::Light;
                                    apply_theme(&this.settings, window, cx);
                                    this.refresh_editor_styles(cx);
                                    this.persist_settings();
                                    cx.notify();
                                }))
                                .into_any_element(),
                            Button::new("theme-dark")
                                .label(self.t("app.settings_theme_dark"))
                                .small()
                                .when(
                                    self.settings.theme == ThemePreference::Dark,
                                    |button| button.primary(),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.settings.theme = ThemePreference::Dark;
                                    apply_theme(&this.settings, window, cx);
                                    this.refresh_editor_styles(cx);
                                    this.persist_settings();
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ],
                        cx,
                    ))
                    .child(self.settings_row(
                        self.t("app.language"),
                        vec![
                            Button::new("language-toggle")
                                .label(language_label)
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_language(cx)))
                                .into_any_element(),
                        ],
                        cx,
                    ))
                    .child(self.settings_row(
                        self.t("app.font_size"),
                        vec![
                            Button::new("font-minus")
                                .icon(IconName::Minus)
                                .small()
                                .accessibility_label(self.t("app.decrease"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.font_size =
                                        (this.settings.font_size - 1.0).clamp(13.0, 24.0);
                                    this.persist_settings();
                                    cx.notify();
                                }))
                                .into_any_element(),
                            div()
                                .w(px(48.))
                                .text_center()
                                .child(format!("{:.0}", self.settings.font_size))
                                .into_any_element(),
                            Button::new("font-plus")
                                .icon(IconName::Plus)
                                .small()
                                .accessibility_label(self.t("app.increase"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.font_size =
                                        (this.settings.font_size + 1.0).clamp(13.0, 24.0);
                                    this.persist_settings();
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ],
                        cx,
                    ))
                    .child(self.settings_row(
                        self.t("app.content_width"),
                        vec![
                            Button::new("width-minus")
                                .icon(IconName::Minus)
                                .small()
                                .accessibility_label(self.t("app.decrease"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.content_width =
                                        (this.settings.content_width - 40.0).clamp(560.0, 1000.0);
                                    this.persist_settings();
                                    this.refresh_editor_styles(cx);
                                    cx.notify();
                                }))
                                .into_any_element(),
                            div()
                                .w(px(64.))
                                .text_center()
                                .child(format!("{:.0}px", self.settings.content_width))
                                .into_any_element(),
                            Button::new("width-plus")
                                .icon(IconName::Plus)
                                .small()
                                .accessibility_label(self.t("app.increase"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.content_width =
                                        (this.settings.content_width + 40.0).clamp(560.0, 1000.0);
                                    this.persist_settings();
                                    this.refresh_editor_styles(cx);
                                    cx.notify();
                                }))
                                .into_any_element(),
                        ],
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn settings_row(
        &self,
        label: String,
        controls: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = self.colors(cx);
        div()
            .py_3()
            .border_b_1()
            .border_color(colors.border)
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_sm().child(label))
            .child(div().flex().items_center().gap_2().children(controls))
            .into_any_element()
    }

    fn render_atom_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self.atom_editor.as_ref().map(|editor| editor.tab) else {
            return div().into_any_element();
        };
        let closing = self
            .atom_editor
            .as_ref()
            .is_some_and(|editor| editor.closing);
        let presence = ui_motion::overlay_presence("atom-editor", !closing).sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        let kind = self
            .atom_editor
            .as_ref()
            .map(|editor| editor.atom.kind())
            .unwrap_or(AtomKind::Other);
        let title = match kind {
            AtomKind::InlineMath | AtomKind::BlockMath => self.t("app.edit_formula"),
            AtomKind::Mermaid => self.t("app.edit_diagram"),
            AtomKind::Other => self.t("app.edit_atom"),
        };
        let apply = self.t("app.apply");
        let remove = self.t("app.remove");
        let cancel = self.t("app.cancel");
        if self
            .atom_editor
            .as_ref()
            .is_some_and(|editor| editor.input.is_none())
        {
            let initial = self
                .atom_editor
                .as_ref()
                .map(|editor| editor.atom.markdown().to_string())
                .unwrap_or_default();
            let input = cx.new(|cx| {
                TextareaState::new(window, cx)
                    .default_value(initial)
                    .auto_grow(2, 12)
            });
            let handle = input.read(cx).focus_handle(cx).clone();
            window.focus(&handle, cx);
            if let Some(editor) = self.atom_editor.as_mut() {
                editor.input = Some(input);
            }
        }
        let (input, error) = self
            .atom_editor
            .as_ref()
            .map(|editor| (editor.input.clone(), editor.error.clone()))
            .unwrap_or((None, None));
        let Some(input) = input else {
            return div().into_any_element();
        };
        let colors = self.colors(cx);
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000066))
            .opacity(presence.progress)
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .w(px(560.))
                    .rounded_lg()
                    .bg(colors.paper)
                    .border_1()
                    .border_color(colors.border)
                    .p_5()
                    .mt(ui_motion::overlay_lift(presence.progress))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::SquareTerminal)
                                    .with_size(px(18.))
                                    .text_color(colors.accent),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .mt_2()
                            .text_xs()
                            .text_color(colors.muted)
                            .child(self.t("app.atom_editor_hint")),
                    )
                    .child(
                        div().mt_3().rounded_md().bg(colors.app_bg).p_2().child(
                            Textarea::new(&input)
                                .appearance(false)
                                .bordered(false)
                                .w_full()
                                .min_h(px(120.))
                                .text_size(px(self.settings.font_size - 1.0))
                                .font_family(cx.theme().mono_font_family.clone()),
                        ),
                    )
                    .when_some(error, |this, error| {
                        this.child(
                            div()
                                .mt_2()
                                .text_xs()
                                .text_color(colors.accent)
                                .child(error),
                        )
                    })
                    .child(
                        div()
                            .mt_4()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new(("atom-remove", tab))
                                    .label(remove)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.remove_atom_editor(window, cx)
                                    })),
                            )
                            .child(
                                Button::new(("atom-cancel", tab))
                                    .label(cancel)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_atom_editor(cx);
                                    })),
                            )
                            .child(
                                Button::new(("atom-apply", tab))
                                    .label(apply)
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_atom_editor(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_link_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = self.link_editor.as_ref().map(|editor| editor.tab) else {
            return div().into_any_element();
        };
        let closing = self
            .link_editor
            .as_ref()
            .is_some_and(|editor| editor.closing);
        let presence = ui_motion::overlay_presence("link-editor", !closing).sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        let title = self.t("app.edit_link");
        let placeholder = self.t("app.link_placeholder");
        let apply = self.t("app.apply");
        let remove = self.t("app.remove_link");
        let cancel = self.t("app.cancel");
        if self
            .link_editor
            .as_ref()
            .is_some_and(|editor| editor.input.is_none())
        {
            let initial = self
                .link_editor
                .as_ref()
                .and_then(|editor| editor.url.as_ref().map(ToString::to_string))
                .unwrap_or_default();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(initial)
            });
            let handle = input.read(cx).focus_handle(cx).clone();
            window.focus(&handle, cx);
            if let Some(editor) = self.link_editor.as_mut() {
                editor.input = Some(input);
            }
        }
        let input = self
            .link_editor
            .as_ref()
            .and_then(|editor| editor.input.clone());
        let Some(input) = input else {
            return div().into_any_element();
        };
        let colors = self.colors(cx);
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000066))
            .opacity(presence.progress)
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .w(px(480.))
                    .rounded_lg()
                    .bg(colors.paper)
                    .border_1()
                    .border_color(colors.border)
                    .p_5()
                    .mt(ui_motion::overlay_lift(presence.progress))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::Globe)
                                    .with_size(px(18.))
                                    .text_color(colors.accent),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            ),
                    )
                    .child(
                        div().mt_3().rounded_md().bg(colors.app_bg).p_2().child(
                            Input::new(&input)
                                .appearance(false)
                                .bordered(false)
                                .w_full(),
                        ),
                    )
                    .child(
                        div()
                            .mt_4()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new(("link-remove", tab))
                                    .label(remove)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(input) = this
                                            .link_editor
                                            .as_ref()
                                            .and_then(|editor| editor.input.clone())
                                        {
                                            input.update(cx, |state, cx| {
                                                state.set_value("", window, cx)
                                            });
                                        }
                                        this.apply_link_editor(window, cx)
                                    })),
                            )
                            .child(
                                Button::new(("link-cancel", tab))
                                    .label(cancel)
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_link_editor(cx);
                                    })),
                            )
                            .child(
                                Button::new(("link-apply", tab))
                                    .label(apply)
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.apply_link_editor(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_conflict(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        if self.conflict_tab.is_none() {
            return div().into_any_element();
        }
        let presence = ui_motion::overlay_presence("conflict", true).sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000066))
            .opacity(presence.progress)
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .w(px(440.))
                    .rounded_lg()
                    .bg(colors.paper)
                    .border_1()
                    .border_color(colors.border)
                    .p_6()
                    .mt(ui_motion::overlay_lift(presence.progress))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .with_size(px(18.))
                                    .text_color(colors.accent),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.t("app.conflict")),
                            ),
                    )
                    .child(
                        div()
                            .mt_2()
                            .text_sm()
                            .text_color(colors.muted)
                            .child(self.t("app.conflict_hint")),
                    )
                    .child(
                        div()
                            .mt_5()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("conflict-keep")
                                    .label(self.t("app.keep_local"))
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_conflict_keep_local(cx)
                                    })),
                            )
                            .child(
                                Button::new("conflict-reload")
                                    .label(self.t("app.reload"))
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_conflict_reload(cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_close_confirm(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        if self.pending_close.is_none() {
            return div().into_any_element();
        }
        let presence = ui_motion::overlay_presence("close-confirm", true).sample(window, cx);
        if !presence.should_render() {
            return div().into_any_element();
        }
        div()
            .absolute()
            .inset_0()
            .id("close-confirm")
            .bg(rgba(0x00000066))
            .opacity(presence.progress)
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .w(px(460.))
                    .rounded_lg()
                    .bg(colors.paper)
                    .border_1()
                    .border_color(colors.border)
                    .p_6()
                    .mt(ui_motion::overlay_lift(presence.progress))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Icon::new(IconName::CircleAlert)
                                    .with_size(px(18.))
                                    .text_color(colors.accent),
                            )
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.t("app.close_confirm")),
                            ),
                    )
                    .child(
                        div()
                            .mt_2()
                            .text_sm()
                            .text_color(colors.muted)
                            .child(self.t("app.close_confirm_hint")),
                    )
                    .child(
                        div()
                            .mt_5()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("close-save-all")
                                    .label(self.t("app.save_all"))
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_all_pending(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("close-discard")
                                    .label(self.t("app.discard"))
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.discard_pending(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("close-cancel")
                                    .label(self.t("app.cancel"))
                                    .ghost()
                                    .small()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.cancel_pending(cx)),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ScrollApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = self.colors(cx);
        let window_title = self
            .active_tab()
            .map(|tab| format!("{} — Scroll", tab.title()))
            .unwrap_or_else(|| "Scroll".to_string());
        window.set_window_title(&window_title);

        let sidebar_progress = self
            .sidebar_motion
            .sample(
                if self.sidebar_visible { 1.0 } else { 0.0 },
                ui_motion::panel_transition(),
                window,
                cx,
            )
            .value;
        let sidebar = if sidebar_progress > 0.001 {
            div()
                .w(px(234.0 * sidebar_progress))
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .opacity(0.7 + 0.3 * sidebar_progress)
                .child(self.render_sidebar(window, cx))
                .into_any_element()
        } else {
            div().into_any_element()
        };
        let outline_present =
            self.outline_visible && self.active_tab().is_some_and(Tab::is_markdown);
        let outline_progress = if self.active_tab.is_none() {
            self.outline_motion = Default::default();
            0.0
        } else {
            self.outline_motion
                .sample(
                    if outline_present { 1.0 } else { 0.0 },
                    ui_motion::panel_transition(),
                    window,
                    cx,
                )
                .value
        };
        let outline = if outline_progress > 0.001 {
            div()
                .w(px(256.0 * outline_progress))
                .h_full()
                .flex_shrink_0()
                .overflow_hidden()
                .opacity(0.7 + 0.3 * outline_progress)
                .child(self.render_outline(cx))
                .into_any_element()
        } else {
            div().into_any_element()
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.app_bg)
            .text_color(colors.text)
            .font_family(cx.theme().font_family.clone())
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_new_note))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_outline))
            .on_action(cx.listener(Self::on_settings))
            .on_action(cx.listener(Self::on_quick_open))
            .on_action(cx.listener(Self::on_command_palette))
            .on_action(cx.listener(Self::on_export_html))
            .on_action(cx.listener(Self::on_export_pdf))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_cancel))
            .on_action(cx.listener(Self::on_toggle_source_mode))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_rail(cx))
                    .child(sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.render_topbar(cx))
                            .child(self.render_tabs(window, cx))
                            .child(self.render_editor(window, cx))
                            .child(self.render_statusbar(cx)),
                    )
                    .child(outline),
            )
            .child(self.render_palette(window, cx))
            .child(self.render_settings(window, cx))
            .child(self.render_atom_editor(window, cx))
            .child(self.render_link_editor(window, cx))
            .child(self.render_conflict(window, cx))
            .child(self.render_close_confirm(window, cx))
    }
}

fn paragraph_count(document: &MarkdownDocument) -> usize {
    document
        .blocks
        .iter()
        .filter(|block| block.kind == BlockKind::Paragraph && !block.source.trim().is_empty())
        .count()
}

fn block_selection(model: &BlockEditorModel, index: usize, select: bool) -> Option<BlockSelection> {
    let document = model.document();
    let top = document.root().children().nth(index)?;
    let leaf = first_caret_leaf(top)?;
    let start = BlockPosition::new(leaf.id(), 0);
    Some(if select {
        let end = leaf.text().map_or(0, str::len);
        BlockSelection::Text {
            anchor: start,
            head: BlockPosition::new(leaf.id(), end),
        }
    } else {
        BlockSelection::caret(start)
    })
}

fn first_caret_leaf(block: markdown_editor::BlockRef<'_>) -> Option<markdown_editor::BlockRef<'_>> {
    if block.text().is_some() {
        return Some(block);
    }
    block.children().find_map(first_caret_leaf)
}

fn apply_theme(settings: &Settings, window: &mut Window, cx: &mut App) {
    let system_dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    let dark = match settings.theme {
        ThemePreference::System => system_dark,
        ThemePreference::Light => false,
        ThemePreference::Dark => true,
    };
    Theme::change(
        if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        },
        None,
        cx,
    );
    let theme = Theme::global_mut(cx);
    theme.font_family = "Segoe UI".into();
    theme.mono_font_family = "Cascadia Code".into();
}

fn install_window_close_handler(window: &mut Window, cx: &App, view: Entity<ScrollApp>) {
    window.on_window_should_close(cx, move |_, cx| {
        view.update(cx, |app, cx| app.on_window_should_close(cx))
    });
}

fn image_format(path: &Path) -> Option<ImageFormat> {
    match path
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" | "jpe" | "jfif" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::Webp),
        "gif" => Some(ImageFormat::Gif),
        "svg" => Some(ImageFormat::Svg),
        "bmp" => Some(ImageFormat::Bmp),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        "ico" => Some(ImageFormat::Ico),
        "pbm" | "ppm" | "pgm" | "pnm" => Some(ImageFormat::Pnm),
        _ => None,
    }
}

fn image_dimensions(path: &Path) -> Option<(u32, u32)> {
    use image::ImageDecoder as _;

    let reader = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    (width > 0 && height > 0).then_some((width, height))
}

fn scaled_image_size(
    dimensions: Option<(u32, u32)>,
    max_width: f32,
    max_height: f32,
) -> Option<(f32, f32)> {
    let (width, height) = dimensions?;
    let width = width as f32;
    let height = height as f32;
    let scale = (max_width / width).min(max_height / height).min(1.0);
    Some((width * scale, height * scale))
}

fn file_fingerprint(path: &Path) -> (Option<SystemTime>, u64) {
    match std::fs::metadata(path) {
        Ok(metadata) => (metadata.modified().ok(), metadata.len()),
        Err(_) => (None, 0),
    }
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-s", SaveDocument, None),
        KeyBinding::new("ctrl-n", NewNote, None),
        KeyBinding::new("ctrl-o", OpenFolder, None),
        KeyBinding::new("ctrl-\\", ToggleSidebar, None),
        KeyBinding::new("ctrl-shift-o", ToggleOutline, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-p", QuickOpen, None),
        KeyBinding::new("ctrl-shift-p", CommandPalette, None),
        KeyBinding::new("ctrl-shift-e", ExportHtml, None),
        KeyBinding::new("ctrl-shift-s", ExportPdf, None),
        KeyBinding::new("ctrl-w", CloseTab, None),
        KeyBinding::new("ctrl-/", ToggleSourceMode, None),
        KeyBinding::new("escape", Cancel, None),
    ]);
}

fn paths_equal(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let left = left.canonicalize().unwrap_or_else(|_| left.to_path_buf());
    let right = right.canonicalize().unwrap_or_else(|_| right.to_path_buf());
    if cfg!(windows) {
        left.to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
    } else {
        left == right
    }
}

fn read_searchable(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > MAX_SEARCH_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn save_clipboard_image(
    directory: &Path,
    extension: &str,
    bytes: &[u8],
) -> anyhow::Result<PathBuf> {
    use std::io::Write as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    std::fs::create_dir_all(directory)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    for attempt in 0..1000 {
        let name = if attempt == 0 {
            format!("image-{stamp}.{extension}")
        } else {
            format!("image-{stamp}-{attempt}.{extension}")
        };
        let path = directory.join(name);
        let mut file = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = file.write_all(bytes) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error.into());
        }
        if let Err(error) = file.flush() {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(error.into());
        }
        return Ok(path);
    }
    anyhow::bail!("could not allocate an image file name")
}

fn relative_asset_path(note_dir: &Path, asset: &Path) -> String {
    relative_path(note_dir, asset)
        .to_string_lossy()
        .replace('\\', "/")
}

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from: Vec<_> = from.components().collect();
    let to: Vec<_> = to.components().collect();
    let shared = from
        .iter()
        .zip(&to)
        .take_while(|(left, right)| left == right)
        .count();

    let mut relative = PathBuf::new();
    for _ in shared..from.len() {
        relative.push("..");
    }
    for component in &to[shared..] {
        relative.push(component.as_os_str());
    }
    if relative.as_os_str().is_empty() {
        relative.push(".");
    }
    relative
}

fn main() {
    let launch = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            scroll_editor::init();
            markdown_editor::init(cx);
            bind_keys(cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(120.), px(80.)),
                    size: size(px(1280.), px(840.)),
                })),
                window_min_size: Some(size(px(960.), px(640.))),
                ..Default::default()
            };
            let (_, view) = gpui_kit::open_window(options, cx, |window, cx| {
                let launch = launch.clone();
                let view = cx.new(|cx| ScrollApp::new(window, cx, launch));
                install_window_close_handler(window, cx, view.clone());
                view
            })
            .expect("failed to open Scroll window");
            view.update(cx, |app, cx| app.start_initial_load(cx));
        });
}

#[cfg(test)]
mod tests {
    use super::{
        AtomKind, BlockPosition, BlockSelection, CommandId, MAX_SEARCH_FILE_BYTES, PaletteItem,
        PaletteKind, PendingClose, ScrollApp, TabView, install_window_close_handler,
        read_searchable, relative_asset_path,
    };
    use ::gpui::{
        AppContext, ClipboardItem, Context, Image, ImageFormat, Modifiers, TestAppContext,
        VisualTestContext, Window, WindowHandle, px, size,
    };
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconNamed as _;
    use scroll_core::Locale;
    use std::path::{Path, PathBuf};

    struct Fixture {
        _directory: tempfile::TempDir,
        root: PathBuf,
        settings_path: PathBuf,
        window: WindowHandle<ScrollApp>,
    }

    impl Fixture {
        fn new(cx: &mut TestAppContext) -> Self {
            cx.update(gpui_kit::init);
            let directory = tempfile::tempdir().unwrap();
            let root = directory.path().join("workspace");
            std::fs::create_dir_all(root.join("notes")).unwrap();
            std::fs::write(
                root.join("alpha.md"),
                "# Alpha\n\nFirst paragraph.\n\n## Section\n\nTarget line unique.\n\nAfter target.\n",
            )
            .unwrap();
            std::fs::write(root.join("beta.md"), "# Beta\n\nSecond document.\n").unwrap();
            std::fs::write(root.join("notes").join("nested.md"), "# Nested\n").unwrap();
            image::RgbaImage::from_pixel(32, 16, image::Rgba([32, 64, 96, 255]))
                .save(root.join("photo.png"))
                .unwrap();
            let long = (1..=40)
                .map(|index| format!("Paragraph {index}."))
                .collect::<Vec<_>>()
                .join("\n\n");
            std::fs::write(
                root.join("long.md"),
                format!("# Start\n\n{long}\n\n## End\n\nFinal paragraph.\n"),
            )
            .unwrap();

            let settings_path = directory.path().join("settings.json");
            let root_for_build = root.clone();
            let settings_for_build = settings_path.clone();
            let window = cx.open_window(size(px(1280.), px(840.)), move |window, cx| {
                ScrollApp::new_with_settings_path(
                    window,
                    cx,
                    Some(root_for_build),
                    Some(settings_for_build),
                )
            });
            window
                .update(cx, |app, window, cx| {
                    app.start_initial_load(cx);
                    let view = cx.entity();
                    install_window_close_handler(window, cx, view);
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .unwrap();
            cx.run_until_parked();
            Self {
                _directory: directory,
                root,
                settings_path,
                window,
            }
        }

        fn update<R>(
            &self,
            cx: &mut TestAppContext,
            update: impl FnOnce(&mut ScrollApp, &mut Window, &mut Context<ScrollApp>) -> R,
        ) -> R {
            self.window.update(cx, update).unwrap()
        }

        fn render(&self, cx: &mut TestAppContext) {
            cx.update_window(self.window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .unwrap();
        }
    }

    #[test]
    fn bundled_ui_icons_resolve() {
        let assets = gpui_kit::assets::Assets;
        for icon in [
            gpui_kit::component::IconName::Plus,
            gpui_kit::component::IconName::RefreshCw,
            gpui_kit::component::IconName::Settings,
            gpui_kit::component::IconName::Close,
            gpui_kit::component::IconName::FolderOpen,
            gpui_kit::component::IconName::FolderClosed,
            gpui_kit::component::IconName::FileText,
            gpui_kit::component::IconName::ChevronRight,
            gpui_kit::component::IconName::PanelLeftClose,
            gpui_kit::component::IconName::PanelLeftOpen,
            gpui_kit::component::IconName::PanelRightClose,
            gpui_kit::component::IconName::PanelRightOpen,
            gpui_kit::component::IconName::Search,
            gpui_kit::component::IconName::SquareTerminal,
            gpui_kit::component::IconName::Globe,
            gpui_kit::component::IconName::Minus,
            gpui_kit::component::IconName::TriangleAlert,
            gpui_kit::component::IconName::CircleAlert,
        ] {
            let path = icon.path();
            assert!(
                assets.load(&path).unwrap().is_some(),
                "missing bundled icon {}",
                path
            );
        }
        for icon in [
            gpui_kit::assets::IconName::BookOpen,
            gpui_kit::assets::IconName::Search,
            gpui_kit::assets::IconName::PanelRight,
            gpui_kit::assets::IconName::ArrowDown,
            gpui_kit::assets::IconName::RefreshCw,
            gpui_kit::assets::IconName::Settings,
            gpui_kit::assets::IconName::PanelLeftClose,
            gpui_kit::assets::IconName::Folder,
            gpui_kit::assets::IconName::FolderOpen,
            gpui_kit::assets::IconName::ChevronDown,
            gpui_kit::assets::IconName::ChevronRight,
            gpui_kit::assets::IconName::Plus,
            gpui_kit::assets::IconName::GalleryVerticalEnd,
            gpui_kit::assets::IconName::FileText,
            gpui_kit::assets::IconName::Close,
            gpui_kit::assets::IconName::Ellipsis,
            gpui_kit::assets::IconName::SquareTerminal,
        ] {
            let path = icon.path();
            assert!(
                assets.load(&path).unwrap().is_some(),
                "missing bundled icon {}",
                path
            );
        }
    }

    #[::gpui::test]
    fn closing_palette_ignores_activation(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        fixture.update(cx, |app, window, cx| {
            let sidebar_visible = app.sidebar_visible;
            app.open_palette(PaletteKind::Commands, window, cx);
            app.palette.as_mut().unwrap().closing = true;
            app.activate_palette_item(PaletteItem::Command(CommandId::ToggleSidebar), cx);
            assert_eq!(app.sidebar_visible, sidebar_visible);
            assert!(app.palette.as_ref().is_some_and(|palette| palette.closing));
        });
    }

    #[::gpui::test]
    fn edits_update_source_and_save(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, window, cx| {
            app.open_file(path.clone(), cx);
            let editor = app.ensure_editor(0, window, cx).unwrap();
            editor.update(cx, |state, cx| {
                state.set_source("Edited paragraph.\n", cx).unwrap();
            });
            app.sync_tab_source(0, cx);
            assert!(app.tabs[0].dirty());
            app.save_tab(0, cx).unwrap();
            assert!(!app.tabs[0].dirty());
        });

        let saved = std::fs::read_to_string(path).unwrap();
        assert!(saved.contains("Edited paragraph."));
    }

    #[::gpui::test]
    fn pasting_an_image_saves_it_and_inserts_a_relative_reference(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let note_dir = fixture.root.join("notes");
        let path = note_dir.join("pasted.md");
        std::fs::write(&path, "# Pasted\n\nFirst paragraph.\n").unwrap();
        fixture.update(cx, |app, window, cx| {
            app.open_file(path, cx);
            let editor = app.ensure_editor(0, window, cx).unwrap();
            editor.update(cx, |state, cx| {
                let block = state.model().document().root().children().nth(1).unwrap();
                let end = block.text().map_or(0, str::len);
                state
                    .set_selection(
                        BlockSelection::caret(BlockPosition::new(block.id(), end)),
                        cx,
                    )
                    .unwrap();
                state.paste(
                    ClipboardItem::from(Image::from_bytes(
                        ImageFormat::Png,
                        b"\x89PNG\r\n\x1a\n".to_vec(),
                    )),
                    false,
                    cx,
                );
            });
        });
        cx.run_until_parked();

        fixture.update(cx, |app, _, _| {
            let assets = note_dir.join("assets");
            let files: Vec<_> = std::fs::read_dir(&assets)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(files.len(), 1);
            assert!(files[0].ends_with(".png"));
            assert!(
                app.tabs[0]
                    .markdown()
                    .unwrap()
                    .source
                    .contains(&format!("assets/{}", files[0]))
            );
            assert!(!fixture.root.join("assets").exists());
        });
    }

    #[test]
    fn assets_are_referenced_relative_to_the_note_directory() {
        let asset = PathBuf::from("C:/workspace/assets/image-1.png");
        assert_eq!(
            relative_asset_path(Path::new("C:/workspace"), &asset),
            "assets/image-1.png"
        );
        assert_eq!(
            relative_asset_path(Path::new("C:/workspace/notes"), &asset),
            "../assets/image-1.png"
        );
    }

    #[::gpui::test]
    fn closing_a_non_active_tab_preserves_the_active_document(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let alpha = fixture.root.join("alpha.md");
        let beta = fixture.root.join("beta.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(alpha, cx);
            app.open_file(beta, cx);
            assert_eq!(app.active_tab, Some(1));
            app.request_close_tab(0, cx);
            assert_eq!(app.active_tab, Some(0));
            assert_eq!(app.active_tab().unwrap().title(), "beta.md");
        });
    }

    #[::gpui::test]
    fn closing_the_last_tab_with_its_button_clears_the_selection(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let alpha = fixture.root.join("alpha.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(alpha, cx);
        });

        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        fixture
            .window
            .update(&mut visual, |app, _, cx| {
                app.save_tab(0, cx).unwrap();
            })
            .unwrap();
        let bounds = visual
            .debug_bounds("tab-close-0")
            .expect("tab close button should be laid out");
        visual.simulate_click(bounds.center(), Modifiers::default());
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        fixture
            .window
            .update(&mut visual, |app, _, _| {
                assert!(app.tabs.is_empty());
                assert_eq!(app.active_tab, None);
            })
            .unwrap();
    }

    #[::gpui::test]
    fn search_hit_opens_and_highlights_the_matching_block(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        let line = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .position(|line| line.contains("Target line unique"))
            .unwrap()
            + 1;
        fixture.update(cx, |app, _, cx| {
            app.activate_palette_item(
                PaletteItem::SearchHit {
                    path: path.clone(),
                    line,
                    preview: "Target line unique.".to_string(),
                },
                cx,
            );
            let block = app
                .active_tab()
                .unwrap()
                .markdown()
                .unwrap()
                .block_index_for_line(line);
            assert!(block.is_some());
            assert_eq!(app.pending_reveal, block.map(|block| (0, block, true)));
            assert!(app.palette.is_none());
        });
        fixture.render(cx);
        fixture.update(cx, |app, _, cx| {
            assert!(app.pending_reveal.is_none());
            let editor = app.tabs[0].editor.as_ref().unwrap().read(cx);
            assert!(!editor.selection().is_collapsed());
        });
    }

    #[::gpui::test]
    fn loaded_workspace_starts_collapsed_and_toggles_directories(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let notes = fixture.root.join("notes");
        fixture.update(cx, |app, _, cx| {
            let workspace = app.workspace.as_ref().unwrap();
            let visible: Vec<_> = workspace
                .visible_entries(&app.collapsed_dirs)
                .map(|entry| entry.name.as_str())
                .collect();
            assert!(visible.contains(&"notes"));
            assert!(!visible.contains(&"nested.md"));

            app.toggle_directory(notes.clone(), cx);
            let visible: Vec<_> = app
                .workspace
                .as_ref()
                .unwrap()
                .visible_entries(&app.collapsed_dirs)
                .map(|entry| entry.name.as_str())
                .collect();
            assert!(visible.contains(&"nested.md"));

            app.toggle_directory(notes, cx);
            let visible: Vec<_> = app
                .workspace
                .as_ref()
                .unwrap()
                .visible_entries(&app.collapsed_dirs)
                .map(|entry| entry.name.as_str())
                .collect();
            assert!(!visible.contains(&"nested.md"));
        });
    }

    #[::gpui::test]
    fn image_files_are_listed_and_open_in_a_read_only_tab(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("photo.png");
        let original = std::fs::read(&path).unwrap();
        fixture.update(cx, |app, _, _| {
            let workspace = app.workspace.as_ref().unwrap();
            assert!(
                workspace
                    .visible_entries(&app.collapsed_dirs)
                    .any(|entry| { entry.name == "photo.png" && entry.is_image && !entry.is_dir })
            );
        });
        fixture.update(cx, |app, window, cx| {
            app.open_file(path.clone(), cx);
            let tab = app.active_tab().unwrap();
            assert!(tab.image().is_some());
            assert!(!tab.dirty());
            app.save_tab(0, cx).unwrap();
            app.toggle_source_mode(window, cx);
            assert_eq!(app.tabs[0].view, TabView::Wysiwyg);
        });
        fixture.render(cx);
        cx.run_until_parked();
        assert_eq!(std::fs::read(&path).unwrap(), original);
        image::RgbaImage::from_pixel(48, 24, image::Rgba([96, 32, 16, 255]))
            .save(&path)
            .unwrap();
        fixture.update(cx, |app, _, cx| {
            app.handle_file_event(&path, cx);
            assert_eq!(app.tabs[0].image().unwrap().dimensions, Some((48, 24)));
            assert_eq!(app.status, app.t("app.external_reload"));
        });
    }

    #[::gpui::test]
    fn choosing_a_workspace_uses_the_platform_folder_prompt(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let target = fixture.root.join("notes");
        fixture.update(cx, |app, _, cx| app.choose_workspace(cx));
        assert!(cx.did_prompt_for_paths());

        let selected = target.clone();
        cx.simulate_path_prompt_response(move |options| {
            assert!(options.directories);
            assert!(!options.files);
            assert!(!options.multiple);
            Some(vec![selected])
        });
        cx.run_until_parked();

        fixture.update(cx, |app, _, _| {
            assert_eq!(app.workspace.as_ref().unwrap().root, target);
        });
    }

    #[::gpui::test]
    fn outline_reveal_keeps_the_caret_in_place(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("long.md");
        let last = fixture.update(cx, |app, _, cx| {
            app.open_file(path, cx);
            app.tabs[0].markdown().unwrap().blocks.len() - 1
        });
        fixture.render(cx);
        let (selection, scroll) = fixture.update(cx, |app, _, cx| {
            let editor = app.tabs[0].editor.as_ref().unwrap().read(cx);
            (editor.selection().clone(), app.tabs[0].scroll.offset().y)
        });
        fixture.update(cx, |app, _, cx| {
            app.reveal_block(last, false, cx);
            assert_eq!(app.pending_reveal, Some((0, last, false)));
        });
        for _ in 0..4 {
            fixture.render(cx);
        }
        fixture.update(cx, |app, _, cx| {
            assert!(app.pending_reveal.is_none());
            assert!(app.tabs[0].editor.is_some());
            let editor = app.tabs[0].editor.as_ref().unwrap().read(cx);
            assert_eq!(editor.selection(), &selection);
            assert!(app.tabs[0].scroll.offset().y < scroll);
        });
    }

    #[::gpui::test]
    fn clicking_outline_title_scrolls_to_heading(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("long.md");
        let end_index = fixture.update(cx, |app, _, cx| {
            app.open_file(path, cx);
            app.tabs[0]
                .markdown()
                .unwrap()
                .outline()
                .into_iter()
                .find(|(_, title, _)| title == "End")
                .map(|(_, _, index)| index)
                .unwrap()
        });
        assert_eq!(end_index, 41);

        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        let draw = |visual: &mut VisualTestContext| {
            visual.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
        };
        draw(&mut visual);
        draw(&mut visual);
        let (before, selection) = fixture
            .window
            .update(&mut visual, |app, _, cx| {
                (
                    app.tabs[0].scroll.offset().y,
                    app.tabs[0]
                        .editor
                        .as_ref()
                        .unwrap()
                        .read(cx)
                        .selection()
                        .clone(),
                )
            })
            .unwrap();
        let bounds = visual
            .debug_bounds("outline-item-41")
            .expect("outline item should be laid out");
        visual.simulate_click(bounds.center(), Modifiers::default());
        for _ in 0..4 {
            draw(&mut visual);
        }

        fixture
            .window
            .update(&mut visual, |app, _, cx| {
                assert!(app.pending_reveal.is_none());
                let editor = app.tabs[0].editor.as_ref().unwrap().clone();
                assert_eq!(editor.read(cx).selection().clone(), selection);
                assert!(app.tabs[0].scroll.offset().y < before);
            })
            .unwrap();
    }

    #[::gpui::test]
    fn outline_jump_stays_scroll_only_in_an_image_heavy_note(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        std::fs::create_dir_all(fixture.root.join("images")).unwrap();
        for index in 0..24 {
            image::RgbaImage::from_pixel(400, 200, image::Rgba([32, 64, 96, 255]))
                .save(
                    fixture
                        .root
                        .join("images")
                        .join(format!("photo-{index}.png")),
                )
                .unwrap();
        }
        let mut note = String::from("# Start\n\nIntro.\n\n");
        for index in 0..24 {
            if index % 6 == 0 {
                note.push_str(&format!("## Section {index}\n\n"));
            }
            note.push_str(&format!(
                "![photo](images/photo-{index}.png)\n\nParagraph {index}.\n\n"
            ));
        }
        note.push_str("## End\n\nFinal paragraph.\n");
        let path = fixture.root.join("image-heavy.md");
        std::fs::write(&path, note).unwrap();

        let end_index = fixture.update(cx, |app, _, cx| {
            app.open_file(path, cx);
            app.tabs[0]
                .markdown()
                .unwrap()
                .outline()
                .into_iter()
                .find(|(_, title, _)| title == "End")
                .map(|(_, _, index)| index)
                .unwrap()
        });
        fixture.render(cx);
        let (before, selection) = fixture.update(cx, |app, _, cx| {
            (
                app.tabs[0].scroll.offset().y,
                app.tabs[0]
                    .editor
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .selection()
                    .clone(),
            )
        });
        fixture.update(cx, |app, _, cx| {
            app.reveal_block(end_index, false, cx);
        });
        for _ in 0..4 {
            fixture.render(cx);
        }

        fixture.update(cx, |app, _, cx| {
            assert!(app.pending_reveal.is_none());
            let editor = app.tabs[0].editor.as_ref().unwrap().read(cx);
            assert_eq!(editor.selection(), &selection);
            assert!(app.tabs[0].scroll.offset().y < before);
        });
    }

    #[::gpui::test]
    fn language_toggle_persists_to_injected_settings_path(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        fixture.update(cx, |app, _, cx| {
            assert_eq!(app.locale, Locale::ZhCn);
            app.toggle_language(cx);
            assert_eq!(app.locale, Locale::EnUs);
        });
        let settings = std::fs::read_to_string(&fixture.settings_path).unwrap();
        assert!(settings.contains("\"language\": \"en-US\""));
    }

    #[::gpui::test]
    fn close_confirmation_can_cancel_save_or_discard(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(path.clone(), cx);
            app.tabs[0]
                .markdown_mut()
                .unwrap()
                .source
                .push_str("\nUnsaved.\n");
        });

        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        assert!(!visual.simulate_close());
        fixture
            .window
            .update(&mut visual, |app, _, _| {
                assert_eq!(app.pending_close, Some(PendingClose::Quit));
                assert!(app.tabs[0].dirty());
            })
            .unwrap();

        fixture
            .window
            .update(&mut visual, |app, _, cx| app.cancel_pending(cx))
            .unwrap();
        fixture
            .window
            .update(&mut visual, |app, _, _| {
                assert!(app.pending_close.is_none());
                assert_eq!(app.tabs.len(), 1);
            })
            .unwrap();

        fixture
            .window
            .update(&mut visual, |app, _, cx| app.request_close_tab(0, cx))
            .unwrap();
        fixture
            .window
            .update(&mut visual, |app, window, cx| {
                app.save_all_pending(window, cx);
            })
            .unwrap();
        fixture
            .window
            .update(&mut visual, |app, _, _| {
                assert!(app.pending_close.is_none());
                assert!(app.tabs.is_empty());
            })
            .unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("Unsaved."));

        fixture
            .window
            .update(&mut visual, |app, _, cx| {
                app.open_file(path, cx);
                app.tabs[0]
                    .markdown_mut()
                    .unwrap()
                    .source
                    .push_str("\nDiscard me.\n");
                app.request_close_tab(0, cx);
            })
            .unwrap();
        fixture
            .window
            .update(&mut visual, |app, window, cx| {
                app.discard_pending(window, cx);
            })
            .unwrap();
        fixture
            .window
            .update(&mut visual, |app, _, _| {
                assert!(app.tabs.is_empty());
            })
            .unwrap();
    }

    #[::gpui::test]
    fn save_failure_keeps_the_tab_and_confirmation_open(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("failure.md");
        std::fs::write(&path, "# Failure\n").unwrap();
        fixture.update(cx, |app, _, cx| {
            app.open_file(path.clone(), cx);
            app.tabs[0]
                .markdown_mut()
                .unwrap()
                .source
                .push_str("\nDirty.\n");
            std::fs::remove_file(&path).unwrap();
            std::fs::create_dir(&path).unwrap();
            app.request_close_tab(0, cx);
        });
        fixture.update(cx, |app, window, cx| {
            app.save_all_pending(window, cx);
            assert_eq!(app.pending_close, Some(PendingClose::Tab(0)));
            assert_eq!(app.tabs.len(), 1);
        });
    }

    #[::gpui::test]
    fn watcher_reloads_clean_files_and_conflicts_dirty_files(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(path.clone(), cx);
        });

        std::fs::write(
            &path,
            "# Alpha\n\nChanged on disk.\n\n## Section\n\nTarget line unique.\n",
        )
        .unwrap();
        fixture.update(cx, |app, _, cx| {
            app.handle_file_event(&path, cx);
            assert!(
                app.tabs[0]
                    .markdown()
                    .unwrap()
                    .source
                    .contains("Changed on disk.")
            );
            assert!(app.conflict_tab.is_none());
            assert_eq!(app.status, app.t("app.external_reload"));
        });

        fixture.update(cx, |app, _, _| {
            app.tabs[0]
                .markdown_mut()
                .unwrap()
                .source
                .push_str("\nLocal edit.\n");
        });
        std::fs::write(
            &path,
            "# Alpha\n\nAnother external change.\n\nLonger than before.\n",
        )
        .unwrap();
        fixture.update(cx, |app, _, cx| {
            app.handle_file_event(&path, cx);
            assert_eq!(app.conflict_tab, Some(0));
        });
    }

    #[::gpui::test]
    fn source_mode_round_trips_the_document(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, window, cx| {
            app.open_file(path, cx);
            app.toggle_source_mode(window, cx);
            assert_eq!(app.tabs[0].view, TabView::Source);
            let source_editor = app.tabs[0].source_editor.clone().unwrap();
            source_editor.update(cx, |state, cx| {
                state.set_value("# Changed\n\nFrom source.\n", window, cx);
            });
            app.sync_tab_source(0, cx);
            assert!(
                app.tabs[0]
                    .markdown()
                    .unwrap()
                    .source
                    .contains("From source.")
            );
        });
        fixture.render(cx);
        fixture.update(cx, |app, window, cx| {
            app.toggle_source_mode(window, cx);
            assert_eq!(app.tabs[0].view, TabView::Wysiwyg);
            let editor = app.tabs[0].editor.as_ref().unwrap().read(cx);
            assert!(editor.source().contains("From source."));
        });
    }

    #[::gpui::test]
    fn formula_atom_is_editable_in_place(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("formula.md");
        std::fs::write(&path, "Formula $x$.\n").unwrap();
        fixture.update(cx, |app, window, cx| {
            app.open_file(path, cx);
            let editor = app.ensure_editor(0, window, cx).unwrap();
            let atom = editor.update(cx, |state, cx| {
                let block = state.model().document().root().children().next().unwrap();
                let text = block.text().unwrap();
                let offset = text.find('\u{FFFC}').unwrap();
                state
                    .set_selection(
                        BlockSelection::Text {
                            anchor: BlockPosition::new(block.id(), offset),
                            head: BlockPosition::new(block.id(), offset + 3),
                        },
                        cx,
                    )
                    .unwrap();
                state.atom_at_selection().unwrap()
            });
            assert_eq!(atom.kind(), AtomKind::InlineMath);
            editor
                .update(cx, |state, cx| state.replace_atom(&atom, "$y$", cx))
                .unwrap();
            assert!(editor.read(cx).source().contains("$y$"));
        });
        cx.run_until_parked();
        fixture.update(cx, |app, _, _| {
            assert!(app.tabs[0].markdown().unwrap().source.contains("$y$"));
        });
    }

    #[::gpui::test]
    fn mermaid_block_atom_is_editable_in_place(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("diagram.md");
        std::fs::write(&path, "```mermaid\ngraph TD; A-->B\n```\n").unwrap();
        fixture.update(cx, |app, window, cx| {
            app.open_file(path, cx);
            let editor = app.ensure_editor(0, window, cx).unwrap();
            let atom = editor.update(cx, |state, cx| {
                let block = state.model().document().root().children().next().unwrap();
                state
                    .set_selection(
                        BlockSelection::Blocks {
                            anchor: block.id(),
                            head: block.id(),
                        },
                        cx,
                    )
                    .unwrap();
                state.atom_at_selection().unwrap()
            });
            assert_eq!(atom.kind(), AtomKind::Mermaid);
            editor
                .update(cx, |state, cx| {
                    state.replace_atom(&atom, "```mermaid\ngraph TD; A-->C\n```", cx)
                })
                .unwrap();
            assert!(editor.read(cx).source().contains("A-->C"));
        });
    }

    #[::gpui::test]
    fn own_save_does_not_create_a_conflict(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(path.clone(), cx);
            app.tabs[0]
                .markdown_mut()
                .unwrap()
                .source
                .push_str("\nSaved locally.\n");
            app.save_tab(0, cx).unwrap();
            app.handle_file_event(&path, cx);
            assert!(app.conflict_tab.is_none());
            assert!(
                app.tabs[0]
                    .markdown()
                    .unwrap()
                    .source
                    .ends_with("Saved locally.\n")
            );
        });
    }

    #[::gpui::test]
    fn search_reader_skips_files_larger_than_four_mebibytes(_: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let small = directory.path().join("small.md");
        std::fs::write(&small, "# Small").unwrap();
        assert!(read_searchable(&small).is_some());

        let large = directory.path().join("large.md");
        std::fs::write(&large, vec![b'a'; MAX_SEARCH_FILE_BYTES as usize + 1]).unwrap();
        assert!(read_searchable(&large).is_none());
    }
}

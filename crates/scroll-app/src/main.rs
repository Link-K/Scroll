#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Sizable, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};
use scroll_core::document::MarkdownDocument;
use scroll_core::export;
use scroll_core::{FileEntry, Locale, Settings, ThemePreference, Workspace, tr};

const MAX_SEARCH_FILE_BYTES: u64 = 4 * 1024 * 1024;
const HIGHLIGHT_MS: u64 = 1_800;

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
}

struct Tab {
    doc: MarkdownDocument,
    read_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingClose {
    Tab(usize),
    Quit,
}

struct ActiveBlock {
    index: usize,
    editor: Entity<TextareaState>,
}

struct FileWatcher {
    watcher: RecommendedWatcher,
    receiver: Receiver<notify::Result<notify::Event>>,
    watched: HashSet<PathBuf>,
}

struct Colors {
    app_bg: Hsla,
    sidebar: Hsla,
    paper: Hsla,
    text: Hsla,
    muted: Hsla,
    border: Hsla,
    accent: Hsla,
    accent_soft: Hsla,
}

impl Colors {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                app_bg: rgb(0x11100f).into(),
                sidebar: rgb(0x171513).into(),
                paper: rgb(0x1d1a17).into(),
                text: rgb(0xede8e1).into(),
                muted: rgb(0x9a9288).into(),
                border: rgb(0x302b26).into(),
                accent: rgb(0xe08a5f).into(),
                accent_soft: rgba(0xe08a5f33).into(),
            }
        } else {
            Self {
                app_bg: rgb(0xf4f1eb).into(),
                sidebar: rgb(0xeee9e1).into(),
                paper: rgb(0xfffdf8).into(),
                text: rgb(0x24211d).into(),
                muted: rgb(0x756d63).into(),
                border: rgb(0xded7cb).into(),
                accent: rgb(0xb85c38).into(),
                accent_soft: rgba(0xb85c3826).into(),
            }
        }
    }
}

struct ScrollApp {
    workspace: Option<Workspace>,
    tabs: Vec<Tab>,
    active_tab: Option<usize>,
    active_block: Option<ActiveBlock>,
    sidebar_visible: bool,
    outline_visible: bool,
    settings: Settings,
    locale: Locale,
    scroll: ScrollHandle,
    palette: Option<Palette>,
    settings_open: bool,
    conflict_tab: Option<usize>,
    pending_close: Option<PendingClose>,
    collapsed_dirs: HashSet<PathBuf>,
    highlighted_block: Option<usize>,
    highlight_epoch: u64,
    file_watcher: Option<FileWatcher>,
    ignored_file_events: HashSet<PathBuf>,
    settings_path: Option<PathBuf>,
    status: String,
    autosave_epoch: u64,
    markdown_extensions: gpui_kit::base::text::MarkdownExtensions,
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
            active_block: None,
            sidebar_visible: true,
            outline_visible: true,
            settings,
            locale,
            scroll: ScrollHandle::new(),
            palette: None,
            settings_open: false,
            conflict_tab: None,
            pending_close: None,
            collapsed_dirs: HashSet::new(),
            highlighted_block: None,
            highlight_epoch: 0,
            file_watcher: None,
            ignored_file_events: HashSet::new(),
            settings_path,
            status: String::new(),
            autosave_epoch: 0,
            markdown_extensions,
        };

        if let Some(path) = launch {
            if path.is_file() {
                let root = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| path.clone());
                app.load_workspace(root, cx);
                app.open_file(path, cx);
            } else if path.is_dir() {
                app.load_workspace(path, cx);
            }
        } else if let Some(path) = app.settings.last_workspace.clone()
            && path.is_dir()
        {
            app.load_workspace(path, cx);
        }
        app.start_file_watch_loop(cx);
        app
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
        match Workspace::open(&path) {
            Ok(workspace) => {
                self.workspace = Some(workspace);
                self.tabs.clear();
                self.active_tab = None;
                self.active_block = None;
                self.pending_close = None;
                self.collapsed_dirs.clear();
                self.highlighted_block = None;
                self.settings.last_workspace = Some(path);
                self.persist_settings();
                self.sync_file_watcher();
                self.status.clear();
                cx.notify();
            }
            Err(error) => {
                self.set_status(format!("{}: {error}", self.t("app.error")));
                cx.notify();
            }
        }
    }

    fn choose_workspace(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = rfd::FileDialog::new().pick_folder() {
            self.load_workspace(path, cx);
        }
    }

    fn refresh_workspace(&mut self, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspace.as_mut() {
            if let Err(error) = workspace.refresh() {
                self.set_status(format!("{}: {error}", self.t("app.error")));
            }
            cx.notify();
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
        if self.active_block.is_some() {
            self.commit_active(cx);
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.doc.path == path) {
            self.active_tab = Some(index);
            self.active_block = None;
            self.highlighted_block = None;
            cx.notify();
            return;
        }
        match MarkdownDocument::open(&path) {
            Ok(doc) => {
                let read_only = std::fs::metadata(&path)
                    .map(|metadata| metadata.len() > 10 * 1024 * 1024)
                    .unwrap_or(false);
                self.tabs.push(Tab { doc, read_only });
                self.active_tab = Some(self.tabs.len() - 1);
                self.active_block = None;
                self.highlighted_block = None;
                self.sync_file_watcher();
                self.status.clear();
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
        if self.active_block.is_some() {
            self.commit_active(cx);
        }
        if self.tabs[index].doc.dirty() {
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
        self.active_block = None;
        self.highlighted_block = None;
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
            .filter_map(|(index, tab)| tab.doc.dirty().then_some(index))
            .collect()
    }

    fn save_tab(&mut self, index: usize) -> Result<(), String> {
        let Some(tab) = self.tabs.get(index) else {
            return Ok(());
        };
        if tab.read_only {
            return Ok(());
        }
        if tab.doc.has_external_change() && tab.doc.dirty() {
            self.conflict_tab = Some(index);
            return Err(self.t("app.conflict"));
        }
        let path = tab.doc.path.clone();
        let result = self.tabs[index]
            .doc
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
        if self.active_block.is_some() {
            self.commit_active(cx);
        }
        if let Some(index) = self.active_tab {
            match self.save_tab(index) {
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
                    && state.tabs.get(index).is_some_and(|tab| tab.doc.dirty())
                {
                    let _ = state.save_tab(index);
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
            .filter(|tab| !tab.doc.untitled)
            .filter_map(|tab| tab.doc.path.parent().map(Path::to_path_buf))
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
            .filter_map(|(index, tab)| paths_equal(&tab.doc.path, path).then_some(index))
            .collect();
        if indices.is_empty() {
            return;
        }

        let mut changed = false;
        let mut reloaded = false;
        for index in indices {
            let path = self.tabs[index].doc.path.clone();
            if !self.tabs[index].doc.has_external_change() {
                self.take_ignored_event(path.as_path());
                continue;
            }
            if self.tabs[index].doc.dirty() {
                self.conflict_tab = Some(index);
                self.set_status(self.t("app.conflict"));
                changed = true;
                continue;
            }
            match MarkdownDocument::open(&path) {
                Ok(document) => {
                    self.tabs[index].doc = document;
                    if self.active_tab == Some(index) {
                        self.active_block = None;
                    }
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

    fn reveal_block(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if index >= tab.doc.blocks.len() {
            return;
        }
        if self.active_block.is_some() {
            self.commit_active(cx);
        }
        self.scroll.scroll_to_top_of_item(index + 1);
        self.highlighted_block = Some(index);
        self.highlight_epoch = self.highlight_epoch.wrapping_add(1);
        let epoch = self.highlight_epoch;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(HIGHLIGHT_MS))
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |state, cx| {
                if state.highlight_epoch == epoch {
                    state.highlighted_block = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn on_window_should_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.pending_close.is_some() {
            cx.notify();
            return false;
        }
        if self.active_block.is_some() {
            self.commit_active(cx);
        }
        if self.tabs.iter().any(|tab| tab.doc.dirty()) {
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
            if let Err(error) = self.save_tab(index) {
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

    fn enter_block(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .active_block
            .as_ref()
            .is_some_and(|active| active.index == index)
        {
            return;
        }
        if self.active_block.is_some() {
            self.commit_active(cx);
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.read_only {
            self.set_status(self.t("app.read_only"));
            cx.notify();
            return;
        }
        let Some(block) = tab.doc.blocks.get(index) else {
            return;
        };
        let source = block.source.clone();
        let editor = cx.new(|cx| {
            TextareaState::new(window, cx)
                .default_value(source)
                .auto_grow(1, 80)
        });
        let handle = editor.read(cx).focus_handle(cx).clone();
        window.focus(&handle, cx);
        cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) {
                this.commit_active(cx);
            }
        })
        .detach();
        self.active_block = Some(ActiveBlock { index, editor });
        self.highlighted_block = None;
        cx.notify();
    }

    fn commit_active(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active_block.take() else {
            return;
        };
        let Some(index) = self.active_tab else {
            return;
        };
        let replacement = active.editor.read(cx).value().to_string();
        let changed = self
            .tabs
            .get_mut(index)
            .is_some_and(|tab| tab.doc.replace_block(active.index, &replacement));
        if changed {
            self.schedule_autosave(cx);
        }
        cx.notify();
    }

    fn cancel_active(&mut self, cx: &mut Context<Self>) {
        self.active_block = None;
        cx.notify();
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
        });
        cx.notify();
    }

    fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette = None;
        cx.notify();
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
                    .markdown_files()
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
        self.palette = None;
        match item {
            PaletteItem::File(path) => {
                self.open_file(path, cx);
            }
            PaletteItem::SearchHit { path, line, .. } => {
                self.open_file(path, cx);
                if let Some(index) = self
                    .active_tab()
                    .and_then(|tab| tab.doc.block_index_for_line(line))
                {
                    self.reveal_block(index, cx);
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
        }
    }

    fn export_html(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let suggested = export::default_export_path(&tab.doc.path);
        let Some(destination) = rfd::FileDialog::new()
            .set_file_name(
                suggested
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("document.html"),
            )
            .add_filter("HTML", &["html", "htm"])
            .save_file()
        else {
            return;
        };
        let source = tab.doc.source.clone();
        let title = tab.doc.title();
        let root = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root.clone());
        match export::export_html(&destination, &source, &title, root.as_deref()) {
            Ok(()) => self.set_status(format!(
                "{}: {}",
                self.t("app.exported"),
                destination.display()
            )),
            Err(error) => self.set_status(format!("{}: {error}", self.t("app.error"))),
        }
        cx.notify();
    }

    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let suggested = export::default_pdf_path(&tab.doc.path);
        let Some(destination) = rfd::FileDialog::new()
            .set_file_name(
                suggested
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("document.pdf"),
            )
            .add_filter("PDF", &["pdf"])
            .save_file()
        else {
            return;
        };
        let source = tab.doc.source.clone();
        let title = tab.doc.title();
        let root = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root.clone());
        match export::export_pdf(&destination, &source, &title, root.as_deref()) {
            Ok(()) => self.set_status(format!(
                "{}: {}",
                self.t("app.pdf_exported"),
                destination.display()
            )),
            Err(scroll_core::PdfExportError::BrowserNotFound) => {
                match export::write_print_preview(&source, &title)
                    .and_then(|path| open::that(path).map_err(Into::into))
                {
                    Ok(()) => self.set_status(self.t("app.pdf_fallback")),
                    Err(error) => {
                        self.set_status(format!("{}: {error}", self.t("app.error")));
                    }
                }
            }
            Err(error) => self.set_status(format!("{}: {error}", self.t("app.error"))),
        }
        cx.notify();
    }

    fn resolve_conflict_keep_local(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.conflict_tab else {
            return;
        };
        let Some(path) = self.tabs.get(index).map(|tab| tab.doc.path.clone()) else {
            self.conflict_tab = None;
            return;
        };
        match self.tabs[index].doc.save() {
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
        let Some(path) = self.tabs.get(index).map(|tab| tab.doc.path.clone()) else {
            self.conflict_tab = None;
            return;
        };
        match MarkdownDocument::open(&path) {
            Ok(doc) => {
                self.tabs[index].doc = doc;
                self.conflict_tab = None;
                self.active_block = None;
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
        self.settings_open = !self.settings_open;
        cx.notify();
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
        if self.pending_close.is_some() {
            self.pending_close = None;
        } else if self.conflict_tab.is_some() {
            self.conflict_tab = None;
        } else if self.settings_open {
            self.settings_open = false;
        } else if self.palette.is_some() {
            self.palette = None;
        } else if self.active_block.is_some() {
            self.active_block = None;
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let workspace_name = self
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.root.file_name())
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.t("app.workspace"));

        let mut entries: Vec<AnyElement> = Vec::new();
        if let Some(workspace) = self.workspace.as_ref() {
            for entry in workspace.visible_entries(&self.collapsed_dirs) {
                entries.push(self.render_file_entry(entry, cx));
            }
        }

        div()
            .w(px(248.))
            .h_full()
            .flex()
            .flex_col()
            .bg(colors.sidebar)
            .border_r_1()
            .border_color(colors.border)
            .child(
                div()
                    .h(px(52.))
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(colors.border)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child("Scroll"),
                    )
                    .child(
                        Button::new("sidebar-new")
                            .label("＋")
                            .ghost()
                            .small()
                            .tooltip(self.t("app.new_note"))
                            .on_click(cx.listener(|this, _, _, cx| this.new_note(cx))),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(colors.muted)
                            .child(workspace_name),
                    )
                    .child(
                        Button::new("sidebar-refresh")
                            .label("↻")
                            .ghost()
                            .compact()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_workspace(cx))),
                    ),
            )
            .child(
                div()
                    .id("file-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_2()
                    .children(entries),
            )
            .child(
                div()
                    .p_3()
                    .border_t_1()
                    .border_color(colors.border)
                    .flex()
                    .gap_1()
                    .child(
                        Button::new("sidebar-open")
                            .label(self.t("app.open_folder"))
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.choose_workspace(cx))),
                    )
                    .child(
                        Button::new("sidebar-settings")
                            .label("⚙")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = true;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_file_entry(&self, entry: &FileEntry, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let path = entry.path.clone();
        let is_dir = entry.is_dir;
        let collapsed = is_dir && self.collapsed_dirs.contains(&entry.path);
        let active = self
            .active_tab()
            .is_some_and(|tab| tab.doc.path == entry.path);
        div()
            .id(ElementId::Name(
                format!("file-{}", entry.path.to_string_lossy()).into(),
            ))
            .h(px(29.))
            .pl(px(8.0 + entry.depth as f32 * 14.0))
            .pr_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded_md()
            .when(active, |this| this.bg(colors.accent_soft))
            .hover(|style| style.bg(colors.accent_soft))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if is_dir {
                    this.toggle_directory(path.clone(), cx);
                } else {
                    this.open_file(path.clone(), cx);
                }
            }))
            .child(
                div()
                    .text_xs()
                    .text_color(if is_dir { colors.muted } else { colors.accent })
                    .child(if is_dir {
                        if collapsed { "▸" } else { "▾" }
                    } else {
                        "·"
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .truncate()
                    .text_color(if is_dir { colors.muted } else { colors.text })
                    .child(entry.name.clone()),
            )
            .into_any_element()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let mut tabs = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            let active = self.active_tab == Some(index);
            tabs.push(
                div()
                    .id(("tab", index))
                    .h_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .border_r_1()
                    .border_color(colors.border)
                    .when(active, |this| {
                        this.bg(colors.paper)
                            .border_t_1()
                            .border_color(colors.accent)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = Some(index);
                        this.active_block = None;
                        this.highlighted_block = None;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .text_sm()
                            .max_w(px(160.))
                            .truncate()
                            .child(tab.doc.title()),
                    )
                    .child(
                        Button::new(("tab-close", index))
                            .label("×")
                            .ghost()
                            .compact()
                            .on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.request_close_tab(index, cx)
                                }),
                            ),
                    ),
            );
        }
        div()
            .h(px(38.))
            .flex()
            .items_center()
            .bg(colors.sidebar)
            .border_b_1()
            .border_color(colors.border)
            .children(tabs)
            .into_any_element()
    }

    fn render_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let Some(tab) = self.active_tab() else {
            return self.render_empty_editor(cx);
        };
        let tab_index = self.active_tab.unwrap_or_default();
        let doc = tab.doc.clone();
        let base = doc.path.parent().map(Path::to_path_buf).unwrap_or_default();
        let content_width = px(self.settings.content_width + 80.0);
        let mut children: Vec<AnyElement> = Vec::new();
        for (index, block) in doc.blocks.iter().enumerate() {
            let is_active = self
                .active_block
                .as_ref()
                .is_some_and(|active| active.index == index);
            let is_highlighted = self.highlighted_block == Some(index);
            if is_active {
                let Some(active) = self.active_block.as_ref() else {
                    continue;
                };
                let editor = active.editor.clone();
                children.push(
                    div()
                        .w_full()
                        .max_w(content_width)
                        .mx_auto()
                        .px(px(40.))
                        .child(
                            div()
                                .id(("active-block", index))
                                .my_2()
                                .pl_4()
                                .border_l_2()
                                .border_color(colors.accent)
                                .child(
                                    div()
                                        .mb_2()
                                        .text_xs()
                                        .text_color(colors.accent)
                                        .child(self.t("app.edit_hint")),
                                )
                                .child(
                                    div().rounded_md().bg(colors.app_bg).p_3().child(
                                        Textarea::new(&editor)
                                            .appearance(false)
                                            .bordered(false)
                                            .w_full()
                                            .text_size(px(self.settings.font_size - 1.0))
                                            .font_family(cx.theme().mono_font_family.clone()),
                                    ),
                                )
                                .child(
                                    div()
                                        .mt_2()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            Button::new(("commit-block", index))
                                                .label(self.t("app.done"))
                                                .primary()
                                                .small()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.commit_active(cx)
                                                })),
                                        )
                                        .child(
                                            Button::new(("cancel-block", index))
                                                .label(self.t("app.cancel"))
                                                .ghost()
                                                .small()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cancel_active(cx)
                                                })),
                                        ),
                                ),
                        )
                        .into_any_element(),
                );
                continue;
            }

            let source = block.source.clone();
            let block_id = block.id;
            let extensions = self.markdown_extensions.clone();
            let base = base.clone();
            let view = TextView::markdown(
                ElementId::Name(format!("block-{tab_index}-{block_id}").into()),
                source,
            )
            .selectable(false)
            .scrollable(false)
            .markdown_extensions(extensions)
            .image_source(move |uri| {
                let raw = uri.as_ref();
                if raw.starts_with("http://")
                    || raw.starts_with("https://")
                    || raw.starts_with("data:")
                {
                    return ImageSource::from(raw.to_string());
                }
                let path = Path::new(raw);
                let resolved = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    base.join(path)
                };
                ImageSource::from(resolved)
            });
            children.push(
                div()
                    .w_full()
                    .max_w(content_width)
                    .mx_auto()
                    .px(px(40.))
                    .child(
                        div()
                            .id(("block-view", index))
                            .min_h(px(self.settings.font_size * 1.5))
                            .py_1()
                            .px_2()
                            .rounded_md()
                            .cursor_text()
                            .when(is_highlighted, |this| this.bg(colors.accent_soft))
                            .hover(|style| style.bg(colors.app_bg))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.reveal_block(index, cx)),
                            )
                            .child(view),
                    )
                    .into_any_element(),
            );
        }

        div()
            .id("editor-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .bg(colors.paper)
            .text_size(px(self.settings.font_size))
            .line_height(px(self.settings.font_size * 1.8))
            .child(div().h(px(52.)))
            .children(children)
            .when(doc.blocks.is_empty(), |this| {
                this.child(
                    div()
                        .max_w(content_width)
                        .mx_auto()
                        .px(px(40.))
                        .py_12()
                        .text_color(colors.muted)
                        .child(self.t("app.no_document")),
                )
            })
            .child(div().h(px(80.)))
            .into_any_element()
    }

    fn render_empty_editor(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let mut content = div()
            .w_full()
            .max_w(px(560.))
            .mx_auto()
            .py(px(120.))
            .px_8()
            .flex()
            .flex_col()
            .items_center()
            .gap_4()
            .child(
                div()
                    .text_size(px(42.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(colors.accent)
                    .child("Scroll"),
            )
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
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
                Button::new("welcome-open")
                    .label(self.t("app.open_folder"))
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.choose_workspace(cx))),
            );

        if self.workspace.is_some() {
            content = content.child(
                Button::new("welcome-new")
                    .label(self.t("app.new_note"))
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.new_note(cx))),
            );
        }

        div()
            .flex_1()
            .min_h_0()
            .id("empty-scroll")
            .overflow_y_scroll()
            .bg(colors.paper)
            .child(content)
            .into_any_element()
    }

    fn render_outline(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };
        let mut items = Vec::new();
        for (level, title, index) in tab.doc.outline() {
            items.push(
                div()
                    .id(("outline", index))
                    .pl(px(8.0 + (level.saturating_sub(1)) as f32 * 12.0))
                    .py_1()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(if level == 1 {
                        colors.text
                    } else {
                        colors.muted
                    })
                    .hover(|style| style.text_color(colors.accent))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.enter_block(index, window, cx)),
                    )
                    .child(title),
            );
        }
        div()
            .w(px(248.))
            .h_full()
            .bg(colors.sidebar)
            .border_l_1()
            .border_color(colors.border)
            .child(
                div()
                    .h(px(44.))
                    .px_4()
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(colors.muted)
                    .child(self.t("app.outline")),
            )
            .child(
                div()
                    .id("outline-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_3()
                    .pb_4()
                    .children(items),
            )
            .into_any_element()
    }

    fn render_topbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let title = self
            .active_tab()
            .map(|tab| tab.doc.title())
            .unwrap_or_else(|| self.t("app.name"));
        div()
            .h(px(52.))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .bg(colors.paper)
            .border_b_1()
            .border_color(colors.border)
            .child(
                Button::new("top-sidebar")
                    .label("☰")
                    .ghost()
                    .small()
                    .tooltip(self.t("app.toggle_sidebar"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.sidebar_visible = !this.sidebar_visible;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title),
                    )
                    .when(
                        self.active_tab().is_some_and(|tab| tab.doc.dirty()),
                        |this| this.child(div().size(px(6.)).rounded_full().bg(colors.accent)),
                    ),
            )
            .child(
                Button::new("top-quick-open")
                    .label("⌕")
                    .ghost()
                    .small()
                    .tooltip(self.t("app.quick_open"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(PaletteKind::QuickOpen, window, cx)
                    })),
            )
            .child(
                Button::new("top-search")
                    .label(self.t("app.search"))
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_palette(PaletteKind::Search, window, cx)
                    })),
            )
            .child(
                Button::new("top-outline")
                    .label("≡")
                    .ghost()
                    .small()
                    .tooltip(self.t("app.toggle_outline"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.outline_visible = !this.outline_visible;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("top-export")
                    .label(self.t("app.export_html"))
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.export_html(cx))),
            )
            .child(
                Button::new("top-export-pdf")
                    .label(self.t("app.export_pdf"))
                    .ghost()
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.export_pdf(cx))),
            )
            .child(
                Button::new("top-settings")
                    .label("⚙")
                    .ghost()
                    .small()
                    .tooltip(self.t("app.settings"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_open = true;
                        cx.notify();
                    })),
            )
            .into_any_element()
    }

    fn render_statusbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let (words, chars, minutes, save) = if let Some(tab) = self.active_tab() {
            (
                tab.doc.word_count(),
                tab.doc.character_count(),
                tab.doc.reading_minutes(),
                if tab.doc.dirty() {
                    self.t("app.unsaved")
                } else {
                    self.t("app.saved")
                },
            )
        } else {
            (0, 0, 0, String::new())
        };
        div()
            .h(px(28.))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .bg(colors.sidebar)
            .border_t_1()
            .border_color(colors.border)
            .text_xs()
            .text_color(colors.muted)
            .child(div().flex_1().truncate().child(if self.status.is_empty() {
                self.t("app.footer_hint")
            } else {
                self.status.clone()
            }))
            .child(format!("{words} {}", self.t("app.words")))
            .child(format!("{chars} {}", self.t("app.characters")))
            .child(format!("{minutes} {}", self.t("app.reading_time")))
            .child(save)
            .child(
                Button::new("status-language")
                    .label(if self.locale == Locale::ZhCn {
                        "中"
                    } else {
                        "EN"
                    })
                    .text()
                    .compact()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_language(cx))),
            )
            .child("UTF-8")
            .into_any_element()
    }

    fn render_palette(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        let Some(palette) = self.palette.as_ref() else {
            return div().into_any_element();
        };
        let items = self.palette_items(cx);
        let selected = palette.selected.min(items.len().saturating_sub(1));
        let title = match palette.kind {
            PaletteKind::QuickOpen => self.t("app.quick_open"),
            PaletteKind::Commands => self.t("app.command_palette"),
            PaletteKind::Search => self.t("app.search_workspace"),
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
                let (label, secondary) = match item {
                    PaletteItem::File(path) => (
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or_default()
                            .to_string(),
                        self.workspace
                            .as_ref()
                            .map(|workspace| workspace.relative(path))
                            .unwrap_or_default(),
                    ),
                    PaletteItem::Command(command) => (self.command_label(*command), String::new()),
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
                    ),
                };
                let item = item.clone();
                div()
                    .id(("palette-item", index))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .when(index == selected, |this| this.bg(colors.accent_soft))
                    .hover(|style| style.bg(colors.accent_soft))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.activate_palette_item(item.clone(), cx)
                    }))
                    .child(div().text_sm().child(label))
                    .when(!secondary.is_empty(), |this| {
                        this.child(div().text_xs().text_color(colors.muted).child(secondary))
                    })
                    .into_any_element()
            })
            .collect();

        div()
            .absolute()
            .inset_0()
            .id("palette-backdrop")
            .bg(rgba(0x00000066))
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
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.muted)
                                    .child(title),
                            )
                            .child(
                                Button::new("palette-close")
                                    .label("×")
                                    .ghost()
                                    .compact()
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

    fn render_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        if !self.settings_open {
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
                                    .label("×")
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_open = false;
                                        cx.notify();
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
                                .label("−")
                                .small()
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
                                .label("+")
                                .small()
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
                                .label("−")
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.content_width =
                                        (this.settings.content_width - 40.0).clamp(560.0, 1000.0);
                                    this.persist_settings();
                                    cx.notify();
                                }))
                                .into_any_element(),
                            div()
                                .w(px(64.))
                                .text_center()
                                .child(format!("{:.0}px", self.settings.content_width))
                                .into_any_element(),
                            Button::new("width-plus")
                                .label("+")
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings.content_width =
                                        (this.settings.content_width + 40.0).clamp(560.0, 1000.0);
                                    this.persist_settings();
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

    fn render_conflict(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        if self.conflict_tab.is_none() {
            return div().into_any_element();
        }
        div()
            .absolute()
            .inset_0()
            .bg(rgba(0x00000066))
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
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.t("app.conflict")),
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

    fn render_close_confirm(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = self.colors(cx);
        if self.pending_close.is_none() {
            return div().into_any_element();
        }
        div()
            .absolute()
            .inset_0()
            .id("close-confirm")
            .bg(rgba(0x00000066))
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
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.t("app.close_confirm")),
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
            .map(|tab| format!("{} — Scroll", tab.doc.title()))
            .unwrap_or_else(|| "Scroll".to_string());
        window.set_window_title(&window_title);

        let sidebar = if self.sidebar_visible {
            self.render_sidebar(cx)
        } else {
            div().into_any_element()
        };
        let outline = if self.outline_visible && self.active_tab.is_some() {
            self.render_outline(cx)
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
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(self.render_topbar(cx))
                            .child(self.render_tabs(cx))
                            .child(self.render_editor(cx))
                            .child(self.render_statusbar(cx)),
                    )
                    .child(outline),
            )
            .child(self.render_palette(cx))
            .child(self.render_settings(cx))
            .child(self.render_conflict(cx))
            .child(self.render_close_confirm(cx))
    }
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

fn main() {
    let launch = std::env::args_os().nth(1).map(PathBuf::from);
    gpui_kit::application().run(move |cx| {
        gpui_kit::init(cx);
        scroll_editor::init();
        bind_keys(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(120.), px(80.)),
                size: size(px(1280.), px(840.)),
            })),
            window_min_size: Some(size(px(960.), px(640.))),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| {
            let launch = launch.clone();
            let view = cx.new(|cx| ScrollApp::new(window, cx, launch));
            install_window_close_handler(window, cx, view.clone());
            view
        })
        .expect("failed to open Scroll window");
    });
}

#[cfg(test)]
mod tests {
    use super::{
        MAX_SEARCH_FILE_BYTES, PaletteItem, PendingClose, ScrollApp, install_window_close_handler,
        read_searchable,
    };
    use ::gpui::{
        AppContext, Context, TestAppContext, VisualTestContext, Window, WindowHandle, px, size,
    };
    use scroll_core::Locale;
    use std::path::PathBuf;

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
                .update(cx, |_, window, cx| {
                    let view = cx.entity();
                    install_window_close_handler(window, cx, view);
                })
                .unwrap();
            cx.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
            })
            .unwrap();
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

    #[::gpui::test]
    fn edits_commit_and_save_a_block(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, window, cx| {
            app.open_file(path.clone(), cx);
            let paragraph = app.tabs[0]
                .doc
                .blocks
                .iter()
                .position(|block| block.kind == scroll_core::BlockKind::Paragraph)
                .unwrap();
            app.enter_block(paragraph, window, cx);
            let editor = app.active_block.as_ref().unwrap().editor.clone();
            editor.update(cx, |state, cx| {
                state.set_value("Edited paragraph.", window, cx);
            });
            app.commit_active(cx);
            assert!(app.tabs[0].doc.dirty());
            app.save_tab(0).unwrap();
            assert!(!app.tabs[0].doc.dirty());
        });

        let saved = std::fs::read_to_string(path).unwrap();
        assert!(saved.contains("Edited paragraph."));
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
            assert_eq!(app.active_tab().unwrap().doc.title(), "beta.md");
        });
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
            let block = app.active_tab().unwrap().doc.block_index_for_line(line);
            assert!(block.is_some());
            assert_eq!(app.highlighted_block, block);
            assert!(app.palette.is_none());
        });
    }

    #[::gpui::test]
    fn directory_collapse_hides_and_restores_descendants(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let notes = fixture.root.join("notes");
        fixture.update(cx, |app, _, cx| {
            app.toggle_directory(notes.clone(), cx);
            let workspace = app.workspace.as_ref().unwrap();
            let visible: Vec<_> = workspace
                .visible_entries(&app.collapsed_dirs)
                .map(|entry| entry.name.as_str())
                .collect();
            assert!(visible.contains(&"notes"));
            assert!(!visible.contains(&"nested.md"));
            assert!(!visible.contains(&"deep"));

            app.toggle_directory(notes, cx);
            let visible: Vec<_> = app
                .workspace
                .as_ref()
                .unwrap()
                .visible_entries(&app.collapsed_dirs)
                .map(|entry| entry.name.as_str())
                .collect();
            assert!(visible.contains(&"nested.md"));
        });
    }

    #[::gpui::test]
    fn outline_reveal_scrolls_without_entering_edit_mode(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("long.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(path, cx);
            let last = app.tabs[0].doc.blocks.len() - 1;
            app.reveal_block(last, cx);
            assert!(app.active_block.is_none());
            assert_eq!(app.highlighted_block, Some(last));
        });
        fixture.render(cx);
        fixture.render(cx);
        fixture.update(cx, |app, _, _| {
            assert!(
                app.scroll.top_item() > 0,
                "top={} max={:?} target={:?}",
                app.scroll.top_item(),
                app.scroll.max_offset(),
                app.scroll.bounds_for_item(app.tabs[0].doc.blocks.len())
            );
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
            app.tabs[0].doc.source.push_str("\nUnsaved.\n");
        });

        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        assert!(!visual.simulate_close());
        fixture
            .window
            .update(&mut visual, |app, _, _| {
                assert_eq!(app.pending_close, Some(PendingClose::Quit));
                assert!(app.tabs[0].doc.dirty());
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
                app.tabs[0].doc.source.push_str("\nDiscard me.\n");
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
            app.tabs[0].doc.source.push_str("\nDirty.\n");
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
            assert!(app.tabs[0].doc.source.contains("Changed on disk."));
            assert!(app.conflict_tab.is_none());
            assert_eq!(app.status, app.t("app.external_reload"));
        });

        fixture.update(cx, |app, _, _| {
            app.tabs[0].doc.source.push_str("\nLocal edit.\n");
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
    fn own_save_does_not_create_a_conflict(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let path = fixture.root.join("alpha.md");
        fixture.update(cx, |app, _, cx| {
            app.open_file(path.clone(), cx);
            app.tabs[0].doc.source.push_str("\nSaved locally.\n");
            app.save_tab(0).unwrap();
            app.handle_file_event(&path, cx);
            assert!(app.conflict_tab.is_none());
            assert!(app.tabs[0].doc.source.ends_with("Saved locally.\n"));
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

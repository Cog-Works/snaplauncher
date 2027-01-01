//! Snippets, quicklinks and aliases, edited in the settings window.
use std::{path::PathBuf, rc::Rc};

use snap_core::config::{Alias, Config, Quicklink, Snippet};
use zgx::{
    compose::{View, button, column, row, switch, text, text_area, text_input, text_signal},
    input::{EventPhase, InputEvent, Key, Modifiers},
    reactive::Signal,
    style::{Styled, Styles},
    theme::tok,
};

use crate::{
    i18n::{t, t_args},
    settings::{EDGE, Settings, hint_text, plain_button, section as settings_section, setting_row},
    theme,
    ui::CLEAR,
};

const STALE: &str = "That entry changed in the config file. Nothing was saved.";

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Library {
    snippets: Vec<Snippet>,
    quicklinks: Vec<Quicklink>,
    aliases: Vec<Alias>,
    web_searches: Vec<Quicklink>,
    file_roots: Vec<PathBuf>,
    file_excludes: Vec<PathBuf>,
    excluded_apps: Vec<String>,
}

impl Library {
    pub(crate) fn from_config(config: &Config) -> Self {
        Self {
            snippets: config.snippets.clone(),
            quicklinks: config.quicklinks.clone(),
            aliases: config.aliases.clone(),
            web_searches: config.web_searches.clone(),
            file_roots: config.file_roots.clone(),
            file_excludes: config.file_excludes.clone(),
            excluded_apps: config.clipboard.excluded_apps.clone(),
        }
    }

    fn entries(&self, kind: Kind) -> Vec<Entry> {
        match kind {
            Kind::Snippet => self.snippets.iter().cloned().map(Entry::Snippet).collect(),
            Kind::Quicklink => self
                .quicklinks
                .iter()
                .cloned()
                .map(Entry::Quicklink)
                .collect(),
            Kind::Alias => self.aliases.iter().cloned().map(Entry::Alias).collect(),
            Kind::WebSearch => self
                .web_searches
                .iter()
                .cloned()
                .map(Entry::WebSearch)
                .collect(),
            Kind::Folder => self.file_roots.iter().cloned().map(Entry::Folder).collect(),
            Kind::ExcludedFolder => self
                .file_excludes
                .iter()
                .cloned()
                .map(Entry::ExcludedFolder)
                .collect(),
            Kind::SkippedApp => self
                .excluded_apps
                .iter()
                .cloned()
                .map(Entry::SkippedApp)
                .collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Snippet,
    Quicklink,
    Alias,
    WebSearch,
    Folder,
    ExcludedFolder,
    SkippedApp,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Snippet => "Snippets",
            Self::Quicklink => "Quicklinks",
            Self::Alias => "Aliases",
            Self::WebSearch => "Web searches",
            Self::Folder => "Search folders",
            Self::ExcludedFolder => "Excluded folders",
            Self::SkippedApp => "Clipboard skip apps",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Snippet => "a snippet",
            Self::Quicklink => "a quicklink",
            Self::Alias => "an alias",
            Self::WebSearch => "a web search",
            Self::Folder => "a search folder",
            Self::ExcludedFolder => "an excluded folder",
            Self::SkippedApp => "a skipped app",
        }
    }

    fn add_label(self) -> &'static str {
        match self {
            Self::Snippet => "Add snippet",
            Self::Quicklink => "Add quicklink",
            Self::Alias => "Add alias",
            Self::WebSearch => "Add web search",
            Self::Folder => "Add folder",
            Self::ExcludedFolder => "Add exclusion",
            Self::SkippedApp => "Add app",
        }
    }

    fn name_label(self) -> &'static str {
        match self {
            Self::Snippet | Self::Quicklink | Self::WebSearch => "Name",
            Self::Alias => "Alias",
            Self::Folder | Self::ExcludedFolder => "Folder",
            Self::SkippedApp => "App",
        }
    }

    fn detail_label(self) -> &'static str {
        match self {
            Self::Snippet => "Text",
            Self::Quicklink => "Link or path",
            Self::Alias => "Title",
            Self::WebSearch => "Search link or URL",
            Self::Folder | Self::ExcludedFolder => "Folder",
            Self::SkippedApp => "App",
        }
    }

    fn is_single_field(self) -> bool {
        matches!(self, Self::Folder | Self::ExcludedFolder | Self::SkippedApp)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Entry {
    Snippet(Snippet),
    Quicklink(Quicklink),
    Alias(Alias),
    WebSearch(Quicklink),
    Folder(PathBuf),
    ExcludedFolder(PathBuf),
    SkippedApp(String),
}

impl Entry {
    fn kind(&self) -> Kind {
        match self {
            Self::Snippet(_) => Kind::Snippet,
            Self::Quicklink(_) => Kind::Quicklink,
            Self::Alias(_) => Kind::Alias,
            Self::WebSearch(_) => Kind::WebSearch,
            Self::Folder(_) => Kind::Folder,
            Self::ExcludedFolder(_) => Kind::ExcludedFolder,
            Self::SkippedApp(_) => Kind::SkippedApp,
        }
    }

    fn name(&self) -> String {
        match self {
            Self::Snippet(snippet) => snippet.name.clone(),
            Self::Quicklink(quicklink) => quicklink.name.clone(),
            Self::Alias(alias) => alias.alias.clone(),
            Self::WebSearch(link) => link.name.clone(),
            Self::Folder(path) | Self::ExcludedFolder(path) => path.display().to_string(),
            Self::SkippedApp(app) => app.clone(),
        }
    }

    fn detail(&self) -> String {
        match self {
            Self::Snippet(snippet) => snippet.text.clone(),
            Self::Quicklink(quicklink) => quicklink.target.clone(),
            Self::Alias(alias) => alias.title.clone(),
            Self::WebSearch(link) => link.target.clone(),
            Self::Folder(_) => t("Searched by Search Files."),
            Self::ExcludedFolder(_) => t("Left out of file search."),
            Self::SkippedApp(_) => t("Clipboard history ignores this app."),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Editing {
    pub(crate) kind: Kind,
    original: Option<Entry>,
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn find_entry(config: &Config, kind: Kind, original: &Entry) -> Option<usize> {
    match (kind, original) {
        (Kind::Snippet, Entry::Snippet(target)) => {
            config.snippets.iter().position(|snippet| snippet == target)
        }
        (Kind::Quicklink, Entry::Quicklink(target)) => {
            config.quicklinks.iter().position(|link| link == target)
        }
        (Kind::Alias, Entry::Alias(target)) => {
            config.aliases.iter().position(|alias| alias == target)
        }
        (Kind::WebSearch, Entry::WebSearch(target)) => {
            config.web_searches.iter().position(|link| link == target)
        }
        (Kind::Folder, Entry::Folder(target)) => {
            config.file_roots.iter().position(|path| path == target)
        }
        (Kind::ExcludedFolder, Entry::ExcludedFolder(target)) => {
            config.file_excludes.iter().position(|path| path == target)
        }
        (Kind::SkippedApp, Entry::SkippedApp(target)) => config
            .clipboard
            .excluded_apps
            .iter()
            .position(|app| app == target),
        _ => None,
    }
}

fn delete_entry(config: &mut Config, entry: &Entry) -> Result<(), String> {
    let kind = entry.kind();
    let index = find_entry(config, kind, entry).ok_or_else(|| t(STALE))?;
    match kind {
        Kind::Snippet => {
            config.snippets.remove(index);
        }
        Kind::Quicklink => {
            config.quicklinks.remove(index);
        }
        Kind::Alias => {
            config.aliases.remove(index);
        }
        Kind::WebSearch => {
            config.web_searches.remove(index);
        }
        Kind::Folder => {
            config.file_roots.remove(index);
        }
        Kind::ExcludedFolder => {
            config.file_excludes.remove(index);
        }
        Kind::SkippedApp => {
            config.clipboard.excluded_apps.remove(index);
        }
    }
    Ok(())
}

fn save_entry(
    config: &mut Config,
    editing: &Editing,
    name: &str,
    detail: &str,
) -> Result<(), String> {
    let index = match &editing.original {
        Some(original) => Some(find_entry(config, editing.kind, original).ok_or_else(|| t(STALE))?),
        None => None,
    };
    let name = name.trim();
    let kind = editing.kind;
    if name.is_empty() {
        return Err(t(match kind {
            Kind::Folder | Kind::ExcludedFolder => "Enter a folder path.",
            Kind::SkippedApp => "Enter an app name.",
            _ => "Give it a name.",
        }));
    }
    let trimmed = detail.trim();
    match kind {
        Kind::Snippet => {
            if trimmed.is_empty() {
                return Err(t("Enter the text to paste."));
            }
            if config
                .snippets
                .iter()
                .enumerate()
                .any(|(slot, snippet)| Some(slot) != index && same_name(&snippet.name, name))
            {
                return Err(duplicate_name(kind, name));
            }
            let snippet = Snippet {
                name: name.to_owned(),
                text: detail.to_owned(),
            };
            match index {
                Some(index) => config.snippets[index] = snippet,
                None => config.snippets.push(snippet),
            }
        }
        Kind::Quicklink => {
            if trimmed.is_empty() {
                return Err(t("Enter a link or path."));
            }
            if config
                .quicklinks
                .iter()
                .enumerate()
                .any(|(slot, link)| Some(slot) != index && same_name(&link.name, name))
            {
                return Err(duplicate_name(kind, name));
            }
            let link = Quicklink {
                name: name.to_owned(),
                target: trimmed.to_owned(),
            };
            match index {
                Some(index) => config.quicklinks[index] = link,
                None => config.quicklinks.push(link),
            }
        }
        Kind::Alias => {
            if trimmed.is_empty() {
                return Err(t("Give it a name."));
            }
            if config
                .aliases
                .iter()
                .enumerate()
                .any(|(slot, alias)| Some(slot) != index && same_name(&alias.alias, name))
            {
                return Err(duplicate_name(kind, name));
            }
            let alias = Alias {
                alias: name.to_owned(),
                title: trimmed.to_owned(),
            };
            match index {
                Some(index) => config.aliases[index] = alias,
                None => config.aliases.push(alias),
            }
        }
        Kind::WebSearch => {
            if trimmed.is_empty() {
                return Err(t("Enter a link or URL."));
            }
            if !trimmed.contains("{query}") {
                return Err(t("Add {query} where the search terms go."));
            }
            if config
                .web_searches
                .iter()
                .enumerate()
                .any(|(slot, link)| Some(slot) != index && same_name(&link.name, name))
            {
                return Err(duplicate_name(kind, name));
            }
            let link = Quicklink {
                name: name.to_owned(),
                target: trimmed.to_owned(),
            };
            match index {
                Some(index) => config.web_searches[index] = link,
                None => config.web_searches.push(link),
            }
        }
        Kind::Folder => {
            if config.file_roots.iter().enumerate().any(|(slot, path)| {
                Some(slot) != index && same_name(path.to_string_lossy().as_ref(), name)
            }) {
                return Err(t("That folder is already searched."));
            }
            let path = PathBuf::from(name);
            match index {
                Some(index) => config.file_roots[index] = path,
                None => config.file_roots.push(path),
            }
        }
        Kind::ExcludedFolder => {
            if config.file_excludes.iter().enumerate().any(|(slot, path)| {
                Some(slot) != index && same_name(path.to_string_lossy().as_ref(), name)
            }) {
                return Err(t("That folder is already excluded."));
            }
            let path = PathBuf::from(name);
            match index {
                Some(index) => config.file_excludes[index] = path,
                None => config.file_excludes.push(path),
            }
        }
        Kind::SkippedApp => {
            if config
                .clipboard
                .excluded_apps
                .iter()
                .enumerate()
                .any(|(slot, app)| Some(slot) != index && same_name(app, name))
            {
                return Err(t("That app is already skipped."));
            }
            let app = name.to_owned();
            match index {
                Some(index) => config.clipboard.excluded_apps[index] = app,
                None => config.clipboard.excluded_apps.push(app),
            }
        }
    }
    Ok(())
}

fn duplicate_name(kind: Kind, name: &str) -> String {
    t_args(
        "There is already {noun} called {name}.",
        &[("noun", &t(kind.noun())), ("name", name)],
    )
}

pub fn section(settings: Rc<Settings>) -> View {
    let key = settings.clone();
    switch(
        move || (key.library.get(), key.editing.get()),
        move |(library, editing), _| cards(settings.clone(), &library, editing.as_ref()),
    )
}

fn cards(settings: Rc<Settings>, library: &Library, editing: Option<&Editing>) -> View {
    let escape = settings.clone();
    column()
        .w_full()
        .gap(EDGE)
        .child(card(&settings, Kind::Snippet, library, editing))
        .child(card(&settings, Kind::Quicklink, library, editing))
        .child(card(&settings, Kind::Alias, library, editing))
        .child(card(&settings, Kind::WebSearch, library, editing))
        .child(card(&settings, Kind::Folder, library, editing))
        .child(card(&settings, Kind::ExcludedFolder, library, editing))
        .child(card(&settings, Kind::SkippedApp, library, editing))
        .on_event(move |cx| {
            if cx.phase == EventPhase::Capture || cx.default_prevented() {
                return;
            }
            let InputEvent::KeyDown { key, modifiers, .. } = &cx.event else {
                return;
            };
            if *key == Key::Escape
                && *modifiers == Modifiers::default()
                && escape.editing.with_untracked(|editing| editing.is_some())
            {
                cx.prevent_default();
                cx.stop_propagation();
                cancel_edit(&escape);
            }
        })
}

fn card(settings: &Rc<Settings>, kind: Kind, library: &Library, editing: Option<&Editing>) -> View {
    let entries = library.entries(kind);
    let mut rows = Vec::with_capacity(entries.len() + 3);
    if kind == Kind::SkippedApp {
        rows.push(row().w_full().px(16.).py(12.).child(hint_text(text(t(
            "Process names like keepass.exe. Clips copied from them are not saved.",
        )))));
    }
    for entry in entries {
        let here = editing.is_some_and(|editing| {
            editing.kind == kind && editing.original.as_ref() == Some(&entry)
        });
        let mut block = column().w_full().child(entry_row(settings, &entry));
        if here {
            block = block.child(editor(settings, kind).pt(4.));
        }
        rows.push(block);
    }
    if editing.is_some_and(|editing| editing.kind == kind && editing.original.is_none()) {
        rows.push(column().w_full().child(editor(settings, kind).pt(16.)));
    }
    let add_settings = settings.clone();
    let add = plain_button(kind.add_label(), move || begin_add(&add_settings, kind));
    rows.push(row().w_full().px(16.).py(12.).child(add));
    settings_section(kind.title(), rows)
}

fn entry_row(settings: &Rc<Settings>, entry: &Entry) -> View {
    let edit_settings = settings.clone();
    let edit_entry = entry.clone();
    let edit = plain_button("Edit", move || begin_edit(&edit_settings, &edit_entry));
    let delete = delete_button(settings.clone(), entry.clone());
    let controls = row().gap(8.).items_center().child(edit).child(delete);
    let detail = hint_text(text(entry.detail())).truncate();
    setting_row(&entry.name(), Some(detail), controls)
}

fn editor(settings: &Rc<Settings>, kind: Kind) -> View {
    let mut fields = column().w_full().gap(12.).px(16.).pb(16.);
    if kind.is_single_field() {
        let placeholder = match kind {
            Kind::Folder => "C:\\Projects",
            Kind::ExcludedFolder => "C:\\Windows",
            Kind::SkippedApp => "keepass.exe",
            Kind::Snippet | Kind::Quicklink | Kind::Alias | Kind::WebSearch => "",
        };
        fields = fields.child(input(
            kind.name_label(),
            settings.entry_name.clone(),
            placeholder,
        ));
    } else {
        fields = fields.child(input(
            kind.name_label(),
            settings.entry_name.clone(),
            kind.name_label(),
        ));
        let detail = match kind {
            Kind::Snippet => Some(text_area_input(
                kind.detail_label(),
                settings.entry_detail.clone(),
                kind.detail_label(),
            )),
            Kind::Quicklink => Some(input(
                kind.detail_label(),
                settings.entry_detail.clone(),
                "https://… or C:\\…",
            )),
            Kind::Alias => Some(input(
                kind.detail_label(),
                settings.entry_detail.clone(),
                "App or command title",
            )),
            Kind::WebSearch => Some(input(
                kind.detail_label(),
                settings.entry_detail.clone(),
                "https://example.com/search?q={query}",
            )),
            Kind::Folder | Kind::ExcludedFolder | Kind::SkippedApp => None,
        };
        if let Some(detail) = detail {
            fields = fields.child(detail);
        }
    }
    if kind == Kind::Alias {
        let hint_settings = settings.clone();
        // In a row of its own, or it comes after the buttons.
        fields = fields.child(column().w_full().child_when(
            move || {
                let title = hint_settings.entry_detail.get();
                let title = title.trim();
                (!title.is_empty()
                    && hint_settings
                        .app
                        .engine
                        .borrow()
                        .root_by_title(title)
                        .is_none())
                .then_some(())
            },
            move |(), _| hint_text(text(t("No app or command has this name yet."))),
        ));
    } else if kind == Kind::WebSearch {
        let hint_settings = settings.clone();
        fields = fields.child(column().w_full().child_when(
            move || {
                let target = hint_settings.entry_detail.get();
                let target = target.trim();
                (!target.is_empty() && !target.contains("{query}")).then_some(())
            },
            move |(), _| hint_text(text(t("Add {query} where the search terms go."))),
        ));
    }
    let save_settings = settings.clone();
    let save = plain_button("Save", move || save_click(&save_settings));
    let cancel_settings = settings.clone();
    let cancel = plain_button("Cancel", move || cancel_edit(&cancel_settings));
    fields
        .child(
            row()
                .w_full()
                .gap(8.)
                .justify_end()
                .child(save)
                .child(cancel),
        )
        .on_mount(|handle| {
            handle.focus();
        })
}

fn input(label: &str, value: Signal<String>, placeholder: &str) -> View {
    text_input(t(label), value)
        .placeholder(t(placeholder))
        .w_full()
        .h(38.)
        .px(10.)
        .rounded(10.)
        .text_size(theme::text_size(13.))
        .bg(CLEAR)
        .border(1.)
        .border_color(tok::BORDER_STRONG)
}

fn text_area_input(label: &str, value: Signal<String>, placeholder: &str) -> View {
    text_area(t(label), value)
        .placeholder(t(placeholder))
        .w_full()
        .h(120.)
        .px(10.)
        .py(8.)
        .rounded(10.)
        .text_size(theme::text_size(13.))
        .line_height(18.)
        .bg(CLEAR)
        .border(1.)
        .border_color(tok::BORDER_STRONG)
}

fn delete_button(settings: Rc<Settings>, entry: Entry) -> View {
    let style_settings = settings.clone();
    let style_entry = entry.clone();
    let label_settings = settings.clone();
    let label_entry = entry.clone();
    button()
        .h(34.)
        .py(0.)
        .px(14.)
        .items_center()
        .justify_center()
        .rounded(9.)
        .border(1.)
        .bg(CLEAR)
        .hover(|s| s.bg(theme::wash()))
        .text_size(theme::text_size(13.))
        .font_weight(500)
        .reactive_style(move || {
            if style_settings.deleting.get().as_ref() == Some(&style_entry) {
                Styles::new()
                    .border_color(tok::DANGER)
                    .text_color(tok::DANGER)
            } else {
                Styles::new()
                    .border_color(tok::BORDER_STRONG)
                    .text_color(tok::TEXT_PRIMARY)
            }
        })
        .on_click(move || click_delete(&settings, entry.clone()))
        .child(text_signal(move || {
            if label_settings.deleting.get().as_ref() == Some(&label_entry) {
                t("Delete?")
            } else {
                t("Delete")
            }
        }))
}

fn begin_edit(settings: &Settings, entry: &Entry) {
    settings.accept(Ok(()));
    settings.deleting.set(None);
    settings.entry_name.set(entry.name());
    settings.entry_detail.set(entry.detail());
    settings.editing.set(Some(Editing {
        kind: entry.kind(),
        original: Some(entry.clone()),
    }));
}

fn begin_add(settings: &Settings, kind: Kind) {
    settings.accept(Ok(()));
    settings.deleting.set(None);
    settings.entry_name.set(String::new());
    settings.entry_detail.set(String::new());
    settings.editing.set(Some(Editing {
        kind,
        original: None,
    }));
}

fn cancel_edit(settings: &Settings) {
    settings.accept(Ok(()));
    refresh_library(settings);
    settings.deleting.set(None);
    settings.editing.set(None);
    settings.entry_name.set(String::new());
    settings.entry_detail.set(String::new());
}

fn save_click(settings: &Settings) {
    settings.deleting.set(None);
    let Some(editing) = settings.editing.with_untracked(|editing| editing.clone()) else {
        return;
    };
    let name = settings.entry_name.with_untracked(|name| name.clone());
    let detail = settings
        .entry_detail
        .with_untracked(|detail| detail.clone());
    let result = settings
        .app
        .change_config(|config| save_entry(config, &editing, &name, &detail));
    if settings.accept(result) {
        refresh_library(settings);
        settings.editing.set(None);
        settings.entry_name.set(String::new());
        settings.entry_detail.set(String::new());
    }
}

fn click_delete(settings: &Settings, entry: Entry) {
    settings.accept(Ok(()));
    let confirming = settings
        .deleting
        .with_untracked(|pending| pending.as_ref() == Some(&entry));
    if !confirming {
        settings.deleting.set(Some(entry));
        return;
    }
    settings.deleting.set(None);
    let result = settings
        .app
        .change_config(|config| delete_entry(config, &entry));
    if settings.accept(result) {
        let edited = settings.editing.with_untracked(|editing| {
            editing
                .as_ref()
                .and_then(|editing| editing.original.as_ref())
                == Some(&entry)
        });
        if edited {
            settings.editing.set(None);
            settings.entry_name.set(String::new());
            settings.entry_detail.set(String::new());
        }
        refresh_library(settings);
    } else if settings.editing.with_untracked(Option::is_none) {
        refresh_library(settings);
    }
}

/// Lists what the file has now. After an edit by hand, the app's own copy
/// would offer an entry that can't be saved over until it reloads.
pub(crate) fn refresh_library(settings: &Settings) {
    settings
        .library
        .set(Library::from_config(&settings.app.saved_config()));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(name: &str, text: &str) -> Snippet {
        Snippet {
            name: name.to_owned(),
            text: text.to_owned(),
        }
    }

    fn snippet_editing(original: Option<Snippet>) -> Editing {
        Editing {
            kind: Kind::Snippet,
            original: original.map(Entry::Snippet),
        }
    }

    #[test]
    fn replacing_keeps_the_entry_in_place() {
        let mut config = Config {
            snippets: vec![
                snippet("First", "one"),
                snippet("Second", "two"),
                snippet("Third", "three"),
            ],
            ..Config::default()
        };
        let original = config.snippets[1].clone();
        save_entry(
            &mut config,
            &snippet_editing(Some(original)),
            "Renamed",
            "changed",
        )
        .unwrap();
        assert_eq!(
            config.snippets,
            [
                snippet("First", "one"),
                snippet("Renamed", "changed"),
                snippet("Third", "three"),
            ]
        );
    }

    #[test]
    fn a_changed_or_missing_original_is_refused_untouched() {
        let mut config = Config {
            snippets: vec![snippet("First", "one"), snippet("Second", "two")],
            ..Config::default()
        };
        let editing = snippet_editing(Some(config.snippets[1].clone()));
        config.snippets[1].text = "edited by hand".to_owned();
        let before = config.clone();
        assert_eq!(
            save_entry(&mut config, &editing, "Renamed", "changed"),
            Err(STALE.to_owned())
        );
        assert_eq!(config, before);

        let mut config = Config {
            snippets: vec![snippet("First", "one")],
            ..Config::default()
        };
        let editing = snippet_editing(Some(snippet("Missing", "gone")));
        let before = config.clone();
        assert_eq!(
            save_entry(&mut config, &editing, "Renamed", "changed"),
            Err(STALE.to_owned())
        );
        assert_eq!(config, before);
    }

    #[test]
    fn duplicate_names_are_refused_ignoring_case() {
        let mut config = Config {
            snippets: vec![snippet("Alpha", "a"), snippet("Beta", "b")],
            ..Config::default()
        };
        assert_eq!(
            save_entry(&mut config, &snippet_editing(None), "alpha", "new"),
            Err("There is already a snippet called alpha.".to_owned())
        );
        let second = snippet_editing(Some(config.snippets[1].clone()));
        assert_eq!(
            save_entry(&mut config, &second, "ALPHA", "new"),
            Err("There is already a snippet called ALPHA.".to_owned())
        );
        let first = snippet_editing(Some(config.snippets[0].clone()));
        save_entry(&mut config, &first, "ALPHA", "changed").unwrap();
        assert_eq!(config.snippets[0], snippet("ALPHA", "changed"));
    }

    #[test]
    fn blank_fields_are_refused() {
        let mut config = Config::default();
        assert_eq!(
            save_entry(&mut config, &snippet_editing(None), "  ", "text"),
            Err("Give it a name.".to_owned())
        );
        assert_eq!(
            save_entry(&mut config, &snippet_editing(None), "Name", " \n "),
            Err("Enter the text to paste.".to_owned())
        );
        let quicklink = Editing {
            kind: Kind::Quicklink,
            original: None,
        };
        assert_eq!(
            save_entry(&mut config, &quicklink, "Link", "  "),
            Err("Enter a link or path.".to_owned())
        );
        assert!(save_entry(&mut config, &quicklink, "  ", "https://example.com").is_err());
        let alias = Editing {
            kind: Kind::Alias,
            original: None,
        };
        assert!(save_entry(&mut config, &alias, "", "Editor").is_err());
        assert!(save_entry(&mut config, &alias, "ed", "  ").is_err());
        assert!(config.snippets.is_empty());
        assert!(config.quicklinks.is_empty());
        assert!(config.aliases.is_empty());
    }

    #[test]
    fn snippet_text_is_kept_untrimmed() {
        let mut config = Config::default();
        save_entry(
            &mut config,
            &snippet_editing(None),
            "  Name  ",
            "  keep this \n",
        )
        .unwrap();
        assert_eq!(config.snippets, [snippet("Name", "  keep this \n")]);
    }

    #[test]
    fn deleting_removes_the_matching_entry_only() {
        let mut config = Config {
            snippets: vec![snippet("First", "one"), snippet("Second", "two")],
            ..Config::default()
        };
        delete_entry(&mut config, &Entry::Snippet(snippet("First", "one"))).unwrap();
        assert_eq!(config.snippets, [snippet("Second", "two")]);
        let before = config.clone();
        assert_eq!(
            delete_entry(&mut config, &Entry::Snippet(snippet("Gone", "x"))),
            Err(STALE.to_owned())
        );
        assert_eq!(config, before);
    }

    #[test]
    fn web_searches_need_a_query_and_a_unique_name() {
        let mut config = Config::default();
        let editing = Editing {
            kind: Kind::WebSearch,
            original: None,
        };
        assert_eq!(
            save_entry(&mut config, &editing, "Maps", "https://maps.example/?q="),
            Err("Add {query} where the search terms go.".to_owned())
        );
        assert_eq!(
            save_entry(&mut config, &editing, "Maps", ""),
            Err("Enter a link or URL.".to_owned())
        );
        save_entry(
            &mut config,
            &editing,
            "Maps",
            " https://maps.example/?q={query} ",
        )
        .unwrap();
        assert!(config
            .web_searches
            .iter()
            .any(|link| link.name == "Maps" && link.target == "https://maps.example/?q={query}"));
        assert_eq!(
            save_entry(&mut config, &editing, "google", "https://x/?q={query}"),
            Err("There is already a web search called google.".to_owned())
        );
    }

    #[test]
    fn folders_and_exclusions_are_trimmed_unique_and_deletable() {
        let mut config = Config::default();
        let folder = Editing {
            kind: Kind::Folder,
            original: None,
        };
        assert_eq!(
            save_entry(&mut config, &folder, "  ", ""),
            Err("Enter a folder path.".to_owned())
        );
        save_entry(&mut config, &folder, "  C:\\Projects  ", "").unwrap();
        assert_eq!(config.file_roots, [PathBuf::from("C:\\Projects")]);
        assert_eq!(
            save_entry(&mut config, &folder, "c:\\projects", ""),
            Err("That folder is already searched.".to_owned())
        );
        let edit = Editing {
            kind: Kind::Folder,
            original: Some(Entry::Folder(PathBuf::from("C:\\Projects"))),
        };
        save_entry(&mut config, &edit, "D:\\Work", "").unwrap();
        assert_eq!(config.file_roots, [PathBuf::from("D:\\Work")]);
        delete_entry(&mut config, &Entry::Folder(PathBuf::from("D:\\Work"))).unwrap();
        assert!(config.file_roots.is_empty());

        let excluded = Editing {
            kind: Kind::ExcludedFolder,
            original: None,
        };
        assert_eq!(
            save_entry(&mut config, &excluded, "", ""),
            Err("Enter a folder path.".to_owned())
        );
        save_entry(&mut config, &excluded, "C:\\Cache", "").unwrap();
        assert_eq!(
            save_entry(&mut config, &excluded, "c:\\cache", ""),
            Err("That folder is already excluded.".to_owned())
        );
        delete_entry(
            &mut config,
            &Entry::ExcludedFolder(PathBuf::from("C:\\Cache")),
        )
        .unwrap();
        assert!(config.file_excludes.is_empty());
    }

    #[test]
    fn skipped_apps_are_trimmed_unique_ignoring_case() {
        let mut config = Config::default();
        let app = Editing {
            kind: Kind::SkippedApp,
            original: None,
        };
        assert_eq!(
            save_entry(&mut config, &app, "  ", ""),
            Err("Enter an app name.".to_owned())
        );
        save_entry(&mut config, &app, " Keepass.exe ", "").unwrap();
        assert_eq!(config.clipboard.excluded_apps, ["Keepass.exe"]);
        assert_eq!(
            save_entry(&mut config, &app, "keepass.EXE", ""),
            Err("That app is already skipped.".to_owned())
        );
        let edit = Editing {
            kind: Kind::SkippedApp,
            original: Some(Entry::SkippedApp("Keepass.exe".to_owned())),
        };
        save_entry(&mut config, &edit, "1password.exe", "").unwrap();
        assert_eq!(config.clipboard.excluded_apps, ["1password.exe"]);
    }
}

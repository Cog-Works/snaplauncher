//! Snippets, quicklinks and aliases, edited in the settings window.
use std::rc::Rc;

use snap_core::config::{Alias, Config, Quicklink, Snippet};
use zgx::{
    compose::{View, button, column, row, switch, text, text_area, text_input, text_signal},
    input::{EventPhase, InputEvent, Key, Modifiers},
    reactive::Signal,
    style::{Styled, Styles},
    theme::tok,
};

use crate::{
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
}

impl Library {
    pub(crate) fn from_config(config: &Config) -> Self {
        Self {
            snippets: config.snippets.clone(),
            quicklinks: config.quicklinks.clone(),
            aliases: config.aliases.clone(),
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
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Snippet,
    Quicklink,
    Alias,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Snippet => "Snippets",
            Self::Quicklink => "Quicklinks",
            Self::Alias => "Aliases",
        }
    }

    fn noun(self) -> &'static str {
        match self {
            Self::Snippet => "a snippet",
            Self::Quicklink => "a quicklink",
            Self::Alias => "an alias",
        }
    }

    fn add_label(self) -> &'static str {
        match self {
            Self::Snippet => "Add snippet",
            Self::Quicklink => "Add quicklink",
            Self::Alias => "Add alias",
        }
    }

    fn name_label(self) -> &'static str {
        match self {
            Self::Snippet | Self::Quicklink => "Name",
            Self::Alias => "Alias",
        }
    }

    fn detail_label(self) -> &'static str {
        match self {
            Self::Snippet => "Text",
            Self::Quicklink => "Link or path",
            Self::Alias => "Title",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Entry {
    Snippet(Snippet),
    Quicklink(Quicklink),
    Alias(Alias),
}

impl Entry {
    fn kind(&self) -> Kind {
        match self {
            Self::Snippet(_) => Kind::Snippet,
            Self::Quicklink(_) => Kind::Quicklink,
            Self::Alias(_) => Kind::Alias,
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Snippet(snippet) => &snippet.name,
            Self::Quicklink(quicklink) => &quicklink.name,
            Self::Alias(alias) => &alias.alias,
        }
    }

    fn detail(&self) -> &str {
        match self {
            Self::Snippet(snippet) => &snippet.text,
            Self::Quicklink(quicklink) => &quicklink.target,
            Self::Alias(alias) => &alias.title,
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
        _ => None,
    }
}

fn delete_entry(config: &mut Config, entry: &Entry) -> Result<(), String> {
    let kind = entry.kind();
    let index = find_entry(config, kind, entry).ok_or_else(|| STALE.to_owned())?;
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
        Some(original) => {
            Some(find_entry(config, editing.kind, original).ok_or_else(|| STALE.to_owned())?)
        }
        None => None,
    };
    let name = name.trim();
    if name.is_empty() {
        return Err("Give it a name.".to_owned());
    }
    let trimmed = detail.trim();
    let kind = editing.kind;
    match kind {
        Kind::Snippet => {
            if trimmed.is_empty() {
                return Err("Enter the text to paste.".to_owned());
            }
            if config
                .snippets
                .iter()
                .enumerate()
                .any(|(slot, snippet)| Some(slot) != index && same_name(&snippet.name, name))
            {
                return Err(format!("There is already {} called {name}.", kind.noun()));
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
                return Err("Enter a link or path.".to_owned());
            }
            if config
                .quicklinks
                .iter()
                .enumerate()
                .any(|(slot, link)| Some(slot) != index && same_name(&link.name, name))
            {
                return Err(format!("There is already {} called {name}.", kind.noun()));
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
                return Err("Give it a name.".to_owned());
            }
            if config
                .aliases
                .iter()
                .enumerate()
                .any(|(slot, alias)| Some(slot) != index && same_name(&alias.alias, name))
            {
                return Err(format!("There is already {} called {name}.", kind.noun()));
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
    }
    Ok(())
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
    let mut rows = Vec::with_capacity(entries.len() + 2);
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
    let detail = hint_text(text(entry.detail().to_owned())).truncate();
    setting_row(entry.name(), Some(detail), controls)
}

fn editor(settings: &Rc<Settings>, kind: Kind) -> View {
    let mut fields = column()
        .w_full()
        .gap(12.)
        .px(16.)
        .pb(16.)
        .child(input(
            kind.name_label(),
            settings.entry_name.clone(),
            kind.name_label(),
        ))
        .child(match kind {
            Kind::Snippet => text_area_input(
                kind.detail_label(),
                settings.entry_detail.clone(),
                kind.detail_label(),
            ),
            Kind::Quicklink | Kind::Alias => input(
                kind.detail_label(),
                settings.entry_detail.clone(),
                kind.detail_label(),
            ),
        });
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
            move |(), _| hint_text(text("No app or command has this name yet.")),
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
    text_input(label.to_owned(), value)
        .placeholder(placeholder.to_owned())
        .w_full()
        .h(38.)
        .px(10.)
        .rounded(10.)
        .text_size(13.)
        .bg(CLEAR)
        .border(1.)
        .border_color(tok::BORDER_STRONG)
}

fn text_area_input(label: &str, value: Signal<String>, placeholder: &str) -> View {
    text_area(label.to_owned(), value)
        .placeholder(placeholder.to_owned())
        .w_full()
        .h(120.)
        .px(10.)
        .py(8.)
        .rounded(10.)
        .text_size(13.)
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
        .text_size(13.)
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
                "Delete?".to_owned()
            } else {
                "Delete".to_owned()
            }
        }))
}

fn begin_edit(settings: &Settings, entry: &Entry) {
    settings.accept(Ok(()));
    settings.deleting.set(None);
    settings.entry_name.set(entry.name().to_owned());
    settings.entry_detail.set(entry.detail().to_owned());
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
fn refresh_library(settings: &Settings) {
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
}

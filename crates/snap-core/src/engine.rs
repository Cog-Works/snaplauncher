//! Turns what was typed, and where, into sections of rows.
use crate::{
    calc,
    calc_history::{CalcEntry, CalcHistory},
    clipboard::{Clip, History},
    config::{Config, Quicklink, percent_encode},
    currency,
    dates::{self, Date},
    emoji,
    frecency::Frecency,
    fuzzy,
    model::{
        Action, App, BrowserEntry, DesktopAction, Effect, Glyph, Icon, Item, OpenWindow, Placement,
        PowerMode, ProcessEntry, ScreenshotKind, Section, SystemCommand, View,
    },
    notes::Note,
    programmer,
    script::Script,
    settings_pages::PAGES,
    timers::{self, Timer},
    transforms::{self, Transform},
    update::Release,
};
use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{BinaryHeap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

const MAX_VIEW_ROWS: usize = 200;
const MAX_RESULTS: usize = 50;
const MAX_SUGGESTIONS: usize = 8;
const MAX_RECENT_EMOJI: usize = 24;
const MAX_ROOT_FILES: usize = 5;
const MAX_BROWSER_RESULTS: usize = 20;
// Name matches always outrank matches found only in the folder path.
const ROOT_FILE_NAME_BASE: f64 = 20_000.0;

/// Sources are replaced whole as background loads finish.
#[derive(Default)]
pub struct Sources {
    /// Preferences and user-defined search targets.
    pub config: Config,
    /// Installed applications.
    pub apps: Vec<App>,
    /// Commands from the scripts directory.
    pub scripts: Vec<Script>,
    /// Indexed paths in discovery order.
    pub files: Vec<PathBuf>,
    /// Open windows in foreground order.
    pub windows: Vec<OpenWindow>,
    /// Searchable clipboard entries.
    pub history: History,
    /// Use counts and timestamps for ranking.
    pub frecency: Frecency,
    /// Today's date for calculator date questions.
    pub today: Date,
    /// A newer published release, when one is known.
    pub update: Option<Release>,
    /// Daily exchange rates, when they have been fetched.
    pub rates: Option<currency::Rates>,
    /// Running processes for the Processes view.
    pub processes: Vec<ProcessEntry>,
    /// Recent calculator answers, newest first.
    pub calc_history: CalcHistory,
    /// Named calculator variables.
    pub variables: HashMap<String, f64>,
    /// Historical exchange rates by publication day, `YYYY-MM-DD`.
    pub historical_rates: HashMap<String, currency::Rates>,
    /// Browser bookmarks, history entries and open tabs.
    pub browser_entries: Vec<crate::model::BrowserEntry>,
    /// Recently opened documents.
    pub recent_documents: Vec<PathBuf>,
    /// Quick notes.
    pub notes: Vec<crate::notes::Note>,
    /// Active timers and reminders.
    pub timers: Vec<crate::timers::Timer>,
    /// Currently sampled color under the pointer.
    pub color: Option<(u8, u8, u8)>,
}

/// Character masks of one indexed file's name and full path.
struct RootFileMask {
    name: u64,
    path: u64,
}

fn root_file_masks(files: &[PathBuf]) -> Vec<RootFileMask> {
    files
        .iter()
        .map(|path| {
            let full = path.to_string_lossy();
            RootFileMask {
                name: fuzzy::char_mask(path_name(&full)),
                path: fuzzy::char_mask(&full),
            }
        })
        .collect()
}

/// Ranks search results without performing I/O.
pub struct Engine {
    /// Call [`Self::rebuild`] after changing cached sources.
    pub sources: Sources,
    /// Root rows built from apps, scripts, quicklinks and commands: rebuilt
    /// by `rebuild`, not per keystroke.
    root: Vec<Arc<Item>>,
    /// Masks for `sources.files`, in the same order; refreshed by `rebuild`.
    root_file_masks: Vec<RootFileMask>,
}
impl Engine {
    /// Build the root index from the initial sources.
    pub fn new(sources: Sources) -> Self {
        let mut engine = Self {
            sources,
            root: Vec::new(),
            root_file_masks: Vec::new(),
        };
        engine.rebuild();
        engine
    }

    /// Replace the indexed files used by root file suggestions.
    pub fn set_files(&mut self, files: Vec<PathBuf>) {
        self.sources.files = files;
        self.root_file_masks = root_file_masks(&self.sources.files);
    }
    /// Call after changing `sources.config`, `apps`, `scripts` or `files`.
    pub fn rebuild(&mut self) {
        let builtins = builtin_items();
        let capacity = self.sources.apps.len()
            + self.sources.scripts.len()
            + self.sources.config.quicklinks.len()
            + builtins.len();
        let mut root = Vec::with_capacity(capacity);
        let mut seen = HashSet::with_capacity(capacity);

        for app in &self.sources.apps {
            let path = app.path.as_ref();
            let path_text = path.map(|path| path.to_string_lossy().into_owned());
            let target: Arc<str> = Arc::from(app.target.as_str());
            let mut actions = Vec::with_capacity(if path.is_some() { 4 } else { 1 });
            actions.push(Action {
                title: "Open",
                effect: Effect::Open(target.clone()),
            });
            let mut keywords = Vec::with_capacity(1 + usize::from(path.is_some()));
            keywords.push(app.target.clone());
            if let (Some(path), Some(path_text)) = (path, path_text.as_ref()) {
                let location: Arc<str> = if path_text == &app.target {
                    target.clone()
                } else {
                    keywords.push(path_text.clone());
                    Arc::from(path_text.as_str())
                };
                actions.push(Action {
                    title: "Run as Administrator",
                    effect: Effect::OpenAsAdmin(location.clone()),
                });
                actions.push(Action {
                    title: "Show in Explorer",
                    effect: Effect::Reveal(path.clone()),
                });
                actions.push(Action {
                    title: "Copy Path",
                    effect: Effect::Copy(location),
                });
            }
            push_unique(
                &mut root,
                &mut seen,
                Item {
                    id: format!("app:{}", app.target),
                    title: app.name.clone(),
                    subtitle: path_text.unwrap_or_else(|| app.target.clone()),
                    kind: "Application",
                    icon: Icon::Shell(target),
                    keywords,
                    actions,
                },
            );
        }

        for script in &self.sources.scripts {
            if script.path.as_os_str().is_empty() {
                continue;
            }
            let path_text = script.path.to_string_lossy().into_owned();
            let mut keywords = Vec::with_capacity(
                3 + script.keywords.len() + usize::from(script.plugin.is_some()),
            );
            keywords.push(path_text.clone());
            keywords.push(script.title.clone());
            if !script.description.is_empty() {
                keywords.push(script.description.clone());
            }
            if let Some(plugin) = &script.plugin {
                keywords.push(plugin.clone());
            }
            keywords.extend(script.keywords.iter().cloned());
            let icon = match script.icon.as_deref() {
                Some(text) if text.chars().count() <= 2 => Icon::Text(Arc::from(text)),
                Some(text) => Icon::Shell(Arc::from(text)),
                None => Icon::Glyph(Glyph::Terminal),
            };
            push_unique(
                &mut root,
                &mut seen,
                Item {
                    id: format!("script:{path_text}"),
                    title: script.title.clone(),
                    subtitle: script.description.clone(),
                    kind: if script.plugin.is_some() {
                        "Plugin"
                    } else {
                        "Script"
                    },
                    icon,
                    keywords,
                    actions: vec![
                        Action {
                            title: "Run",
                            effect: Effect::RunScript(script.path.clone()),
                        },
                        Action {
                            title: "Reveal",
                            effect: Effect::Reveal(script.path.clone()),
                        },
                    ],
                },
            );
        }

        for link in &self.sources.config.quicklinks {
            push_unique(&mut root, &mut seen, quicklink_item(link));
        }

        for preset in &self.sources.config.window_presets {
            if let Some(item) = layout_item(preset) {
                push_unique(&mut root, &mut seen, item);
            }
        }
        for macro_ in &self.sources.config.macros {
            if let Some(item) = macro_item(macro_) {
                push_unique(&mut root, &mut seen, item);
            }
        }
        for note in &self.sources.notes {
            push_unique(&mut root, &mut seen, note_item(note));
        }
        for timer in &self.sources.timers {
            push_unique(&mut root, &mut seen, timer_item(timer, None));
        }

        for item in builtins {
            push_unique(&mut root, &mut seen, item);
        }
        self.root = root;
        self.root_file_masks = root_file_masks(&self.sources.files);
    }
    /// Never returns empty sections. `now`: Unix seconds.
    ///
    /// Root, nothing typed: "Pinned", "Suggestions" (8 by frecency), "Update"
    /// (when a newer release is known), then "Commands".
    /// Root, typed: "Calculator" (when it is one), "Results" (best 50 of the
    /// root rows and open windows, fuzzy score blended with frecency, an exact alias
    /// first), "Files" (up to 5 indexed files for two or more characters),
    /// then "Use \"…\" with" (web searches, and Search Files).
    /// Other views: their rows, filtered by the query, at most 200.
    pub fn search(&self, view: View, query: &str, now: u64) -> Vec<Section> {
        let query = query.trim();
        match view {
            View::Root if query.is_empty() => self.root_empty(now),
            View::Root => self.root_typed(query, now),
            View::Clipboard => self.clipboard(query, now),
            View::Files => self.files(query, now),
            View::Windows => self.windows(query),
            View::Snippets => self.snippets(query, now),
            View::Emoji => self.emoji(query, now),
            View::Processes => self.processes(query),
            View::CalcHistory => self.calc_history(query),
            View::Timers => self.timers(query, now),
            View::Notes => self.notes(query),
            View::ColorPicker => self.color_picker(),
            View::Script | View::Prompt => Vec::new(),
        }
    }

    /// The root row with `title`, ignoring case.
    pub fn root_by_title(&self, title: &str) -> Option<&Item> {
        let title = title.trim();
        if title.is_empty() {
            return None;
        }
        self.root
            .iter()
            .map(|item| item.as_ref())
            .find(|item| item.title.eq_ignore_ascii_case(title))
    }

    /// The root row with `id`.
    pub fn root_by_id(&self, id: &str) -> Option<&Item> {
        self.root
            .iter()
            .map(|item| item.as_ref())
            .find(|item| item.id == id)
    }

    fn pinned_item(&self, id: &str) -> Option<Item> {
        if let Some(item) = self.root_by_id(id) {
            return Some(item.clone());
        }
        if let Some(path) = id.strip_prefix("file:") {
            let path = PathBuf::from(path);
            return self.sources.files.contains(&path).then(|| file_item(&path));
        }
        if id.starts_with("snippet:") {
            return self
                .sources
                .config
                .snippets
                .iter()
                .find(|snippet| snippet_id(snippet) == id)
                .map(snippet_item);
        }
        None
    }

    fn root_empty(&self, now: u64) -> Vec<Section> {
        let mut pinned_items = Vec::new();
        let mut pinned_ids = HashSet::new();
        for id in &self.sources.config.pinned {
            if !pinned_ids.insert(id.clone()) {
                continue;
            }
            if let Some(item) = self.pinned_item(id) {
                pinned_items.push(Arc::new(item));
            }
        }
        // Keep just the eight winners in rank order. Equal scores keep discovery order.
        let mut scored = Vec::with_capacity(MAX_SUGGESTIONS);
        for (index, item) in self.root.iter().enumerate() {
            if pinned_ids.contains(item.id.as_str()) {
                continue;
            }
            let score = self.sources.frecency.score(&item.id, now);
            if score <= 0.0 {
                continue;
            }
            let position = scored.partition_point(|&(_, earlier)| earlier >= score);
            if position < MAX_SUGGESTIONS {
                if scored.len() == MAX_SUGGESTIONS {
                    scored.pop();
                }
                scored.insert(position, (index, score));
            }
        }
        let mut sections = Vec::with_capacity(4);
        if !pinned_items.is_empty() {
            sections.push(Section {
                title: "Pinned".to_owned(),
                items: pinned_items,
            });
        }
        if !scored.is_empty() {
            let items = scored
                .iter()
                .map(|&(index, _)| self.root[index].clone())
                .collect();
            sections.push(Section {
                title: "Suggestions".to_owned(),
                items,
            });
        }
        if self.sources.config.online.updates
            && let Some(release) = &self.sources.update
        {
            sections.push(Section {
                title: "Update".to_owned(),
                items: vec![Arc::new(update_item(release))],
            });
        }
        let hidden: HashSet<&str> = scored
            .iter()
            .map(|&(index, _)| self.root[index].id.as_str())
            .collect();
        let mut visible_timers: Vec<&Timer> = self
            .sources
            .timers
            .iter()
            .filter(|timer| {
                let id = format!("timer:{}", timer.id);
                !pinned_ids.contains(&id) && !hidden.contains(id.as_str())
            })
            .collect();
        visible_timers.sort_by_key(|timer| timer.due_at);
        let timer_items: Vec<Arc<Item>> = visible_timers
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|timer| Arc::new(timer_item(timer, Some(timer.due_at.saturating_sub(now)))))
            .collect();
        if !timer_items.is_empty() {
            sections.push(Section {
                title: "Timers".to_owned(),
                items: timer_items,
            });
        }
        let note_items: Vec<Arc<Item>> = self
            .sources
            .notes
            .iter()
            .filter(|note| {
                let id = format!("note:{}", note.id);
                !pinned_ids.contains(&id) && !hidden.contains(id.as_str())
            })
            .take(MAX_SUGGESTIONS)
            .map(|note| Arc::new(note_item(note)))
            .collect();
        if !note_items.is_empty() {
            sections.push(Section {
                title: "Notes".to_owned(),
                items: note_items,
            });
        }
        let mut commands = Vec::with_capacity(self.root.len().saturating_sub(scored.len()));
        for (index, item) in self.root.iter().enumerate() {
            if item.kind != "Windows Setting"
                && item.kind != "Note"
                && item.kind != "Timer"
                && !pinned_ids.contains(item.id.as_str())
                && !scored.iter().any(|&(suggested, _)| suggested == index)
            {
                commands.push(Arc::clone(item));
            }
        }
        if !commands.is_empty() {
            sections.push(Section {
                title: "Commands".to_owned(),
                items: commands,
            });
        }
        sections
    }

    fn root_typed(&self, query: &str, now: u64) -> Vec<Section> {
        let mut sections = Vec::new();
        let tools = self.tool_items(query);
        if !tools.is_empty() {
            sections.push(Section {
                title: "Tools".to_owned(),
                items: tools,
            });
        }
        let answer = dates::evaluate(query, self.sources.today)
            .or_else(|| {
                if !self.sources.config.online.currency {
                    return None;
                }
                let conversion = currency::parse(query)?;
                let rates = match &conversion.date {
                    Some(date) => self.sources.historical_rates.get(date)?,
                    None => self.sources.rates.as_ref()?,
                };
                currency::answer(&conversion, rates)
            })
            .or_else(|| {
                let variables = &self.sources.variables;
                calc::evaluate_with_vars(query, variables)
                    .or_else(|| calc::assign(query, variables).map(|(_, _, answer)| answer))
            })
            .or_else(|| programmer::evaluate(query));
        if let Some(answer) = answer {
            sections.push(Section {
                title: "Calculator".to_owned(),
                items: vec![Arc::new(answer_item(query, answer))],
            });
        }

        let results = self.root_results(query, now);
        if !results.is_empty() {
            sections.push(Section {
                title: "Results".to_owned(),
                items: results,
            });
        }

        let mut files = self.root_files(query);
        if !self.sources.recent_documents.is_empty() && files.len() < MAX_ROOT_FILES {
            for recent in self.recent_files(query) {
                if files.len() >= MAX_ROOT_FILES {
                    break;
                }
                if !files.iter().any(|item| item.id == recent.id) {
                    files.push(recent);
                }
            }
        }
        if !files.is_empty() {
            sections.push(Section {
                title: "Files".to_owned(),
                items: files,
            });
        }

        let searches = &self.sources.config.web_searches;
        let mut use_items = Vec::with_capacity(searches.len() + 1);
        let mut used = HashSet::with_capacity(searches.len());
        let encoded = std::cell::LazyCell::new(|| percent_encode(query));
        for link in searches {
            if !used.insert((&link.name, &link.target)) {
                continue;
            }
            let target = link.target.replace("{query}", &encoded);
            use_items.push(Arc::new(Item {
                id: format!("web:{}|{}", link.name, link.target),
                title: link.name.clone(),
                subtitle: target.clone(),
                kind: "Web Search",
                icon: Icon::Glyph(Glyph::Globe),
                keywords: vec![link.target.clone()],
                actions: vec![Action {
                    title: "Search",
                    effect: Effect::OpenUrl(target),
                }],
            }));
        }
        use_items.push(Arc::new(Item {
            id: "web:search-files".to_owned(),
            title: "Search Files".to_owned(),
            subtitle: format!("Find files matching \"{query}\""),
            kind: "Command",
            icon: Icon::Glyph(Glyph::Search),
            keywords: vec!["files".to_owned(), "find".to_owned(), "folders".to_owned()],
            actions: vec![Action {
                title: "Search",
                effect: Effect::Push(View::Files),
            }],
        }));
        sections.push(Section {
            title: format!("Use \"{query}\" with"),
            items: use_items,
        });
        sections
    }

    /// Inline tools: transform prefixes, timer/reminder starts, volume and
    /// brightness setters, password generation and Wi-Fi profiles.
    fn tool_items(&self, query: &str) -> Vec<Arc<Item>> {
        let mut items = Vec::new();
        if let Some((transform, input)) = transforms::parse_prefix(query) {
            let title = match transforms::apply(transform, input) {
                Ok(result) => result,
                Err(message) => message,
            };
            let text: Arc<str> = Arc::from(title.as_str());
            let transform_name = transforms::name(transform);
            items.push(Arc::new(Item {
                id: format!("transform:{transform_name}"),
                title,
                subtitle: format!("Transform · {transform_name}"),
                kind: "Transform",
                icon: Icon::Glyph(Glyph::Calculator),
                keywords: vec![transform_name.to_owned(), "transform".to_owned()],
                actions: vec![
                    Action {
                        title: "Copy",
                        effect: Effect::Copy(text.clone()),
                    },
                    Action {
                        title: "Paste",
                        effect: Effect::Paste(text),
                    },
                ],
            }));
            return items;
        }

        if let Some((reminder, rest)) = timer_query(query) {
            let mut parts = rest.splitn(2, char::is_whitespace);
            let duration_text = parts.next().unwrap_or_default();
            if let Some(seconds) = timers::parse_duration(duration_text) {
                let written_label = parts.next().unwrap_or_default().trim();
                let label = if written_label.is_empty() {
                    if reminder { "Reminder" } else { "Timer" }.to_owned()
                } else {
                    written_label.to_owned()
                };
                let action_title = if reminder {
                    "Start Reminder"
                } else {
                    "Start Timer"
                };
                let duration = timers::format_remaining(seconds);
                let subtitle = if written_label.is_empty() {
                    duration
                } else {
                    format!("{duration} · {label}")
                };
                let mut keywords = vec![
                    if reminder { "reminder" } else { "timer" }.to_owned(),
                    "countdown".to_owned(),
                    duration_text.to_owned(),
                ];
                if !written_label.is_empty() {
                    keywords.push(label.clone());
                }
                items.push(Arc::new(Item {
                    id: format!(
                        "tool:{}:{seconds}:{label}",
                        if reminder { "remind" } else { "timer" }
                    ),
                    title: action_title.to_owned(),
                    subtitle,
                    kind: "Command",
                    icon: Icon::Glyph(Glyph::History),
                    keywords,
                    actions: vec![Action {
                        title: action_title,
                        effect: Effect::StartTimer {
                            seconds,
                            label,
                            reminder,
                        },
                    }],
                }));
            }
        }

        if let Some(percent) = command_arg(query, "volume").and_then(parse_percent) {
            items.push(Arc::new(Item {
                id: format!("tool:volume:{percent}"),
                title: format!("Set Volume to {percent}%"),
                subtitle: "System volume".to_owned(),
                kind: "Command",
                icon: Icon::Glyph(Glyph::Volume),
                keywords: vec![
                    "volume".to_owned(),
                    "sound".to_owned(),
                    "loudness".to_owned(),
                ],
                actions: vec![Action {
                    title: "Set Volume",
                    effect: Effect::System(SystemCommand::SetVolume(percent)),
                }],
            }));
        }
        if let Some(percent) = command_arg(query, "brightness").and_then(parse_percent) {
            items.push(Arc::new(Item {
                id: format!("tool:brightness:{percent}"),
                title: format!("Set Brightness to {percent}%"),
                subtitle: "Display brightness".to_owned(),
                kind: "Command",
                icon: Icon::Glyph(Glyph::Power),
                keywords: vec![
                    "brightness".to_owned(),
                    "display".to_owned(),
                    "screen".to_owned(),
                ],
                actions: vec![Action {
                    title: "Set Brightness",
                    effect: Effect::System(SystemCommand::SetBrightness(percent)),
                }],
            }));
        }
        if let Some(length) = password_length(query) {
            items.push(Arc::new(Item {
                id: "tool:password".to_owned(),
                title: "Generate Password".to_owned(),
                subtitle: format!("{length} characters"),
                kind: "Command",
                icon: Icon::Glyph(Glyph::Lock),
                keywords: vec![
                    "password".to_owned(),
                    "generate".to_owned(),
                    "random".to_owned(),
                    "secure".to_owned(),
                ],
                actions: vec![Action {
                    title: "Generate Password",
                    effect: Effect::GeneratePassword(length),
                }],
            }));
        }
        if let Some(profile) = strip_prefix_ci(query, "wifi:")
            .map(str::trim)
            .filter(|profile| !profile.is_empty())
        {
            items.push(Arc::new(Item {
                id: format!("wifi:{profile}"),
                title: format!("Connect to Wi-Fi \"{profile}\""),
                subtitle: "Wi-Fi profile".to_owned(),
                kind: "Command",
                icon: Icon::Glyph(Glyph::Globe),
                keywords: vec![
                    "wifi".to_owned(),
                    "wi-fi".to_owned(),
                    "network".to_owned(),
                    profile.to_owned(),
                ],
                actions: vec![Action {
                    title: "Connect",
                    effect: Effect::ConnectWifi(profile.to_owned()),
                }],
            }));
        }
        items
    }

    fn recent_files(&self, query: &str) -> Vec<Arc<Item>> {
        if query.chars().count() < 2 || self.sources.recent_documents.is_empty() {
            return Vec::new();
        }
        let prepared = fuzzy::Query::new(query);
        let wanted = fuzzy::char_mask(query);
        let mut matches: Vec<(f64, usize)> = Vec::new();
        for (index, path) in self.sources.recent_documents.iter().enumerate() {
            let full = path.to_string_lossy();
            let name = path_name(&full);
            let score = if wanted & !fuzzy::char_mask(name) == 0 {
                prepared
                    .score(name)
                    .map(|score| ROOT_FILE_NAME_BASE + f64::from(score))
            } else if wanted & !fuzzy::char_mask(&full) == 0 {
                prepared.score(&full).map(f64::from)
            } else {
                None
            };
            if let Some(score) = score {
                matches.push((score, index));
            }
        }
        matches.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        matches.truncate(MAX_ROOT_FILES);
        matches
            .into_iter()
            .map(|(_, index)| Arc::new(file_item(&self.sources.recent_documents[index])))
            .collect()
    }

    fn root_files(&self, query: &str) -> Vec<Arc<Item>> {
        if query.chars().count() < 2 || self.sources.files.is_empty() {
            return Vec::new();
        }
        let prepared = fuzzy::Query::new(query);
        let wanted = fuzzy::char_mask(query);
        let cached = self.root_file_masks.len() == self.sources.files.len();
        let mut best: Vec<(f64, usize)> = Vec::with_capacity(MAX_ROOT_FILES);
        for (index, path) in self.sources.files.iter().enumerate() {
            let full = path.to_string_lossy();
            let name = path_name(&full);
            let (name_mask, path_mask) = if cached {
                (
                    self.root_file_masks[index].name,
                    self.root_file_masks[index].path,
                )
            } else {
                (fuzzy::char_mask(name), fuzzy::char_mask(&full))
            };
            let name_score = if wanted & !name_mask == 0 {
                prepared.score(name)
            } else {
                None
            };
            let score = match name_score {
                Some(score) => ROOT_FILE_NAME_BASE + f64::from(score),
                None => {
                    if wanted & !path_mask != 0 {
                        continue;
                    }
                    let Some(score) = prepared.score(&full) else {
                        continue;
                    };
                    f64::from(score)
                }
            };
            let position = best.partition_point(|&(earlier, _)| earlier >= score);
            if position < MAX_ROOT_FILES {
                if best.len() == MAX_ROOT_FILES {
                    best.pop();
                }
                best.insert(position, (score, index));
            }
        }
        best.into_iter()
            .map(|(_, index)| Arc::new(file_item(&self.sources.files[index])))
            .collect()
    }

    fn root_results(&self, query: &str, now: u64) -> Vec<Arc<Item>> {
        let alias_matches: Vec<(usize, &str)> = self
            .sources
            .config
            .aliases
            .iter()
            .enumerate()
            .filter(|(_, alias)| alias.alias.trim().eq_ignore_ascii_case(query))
            .map(|(index, alias)| (index, alias.title.as_str()))
            .collect();
        let mut alias_used = vec![false; alias_matches.len()];
        let prepared = fuzzy::Query::new(query);

        let mut candidates = Vec::new();
        for (order, root) in self.root.iter().enumerate() {
            let (source, fuzzy) = match quicklink_query(root, query) {
                Some((rest, is_url)) => {
                    (Match::Quicklink { root, rest, is_url }, Some(fuzzy::EXACT))
                }
                None => (Match::Root(root), match_score(&prepared, root)),
            };
            let alias_rank = alias_rank(&root.title, &alias_matches, &mut alias_used);
            if fuzzy.is_none() && alias_rank.is_none() {
                continue;
            }
            let frecency = self.sources.frecency.score(&root.id, now);
            let rank = f64::from(fuzzy.unwrap_or(0)) * (1.0 + 0.1 * frecency.ln_1p());
            candidates.push(Candidate {
                order,
                alias_rank,
                rank,
                source,
            });
            if candidates.len() == 2 * MAX_RESULTS {
                Candidate::trim(&mut candidates);
            }
        }
        for (index, window) in self.sources.windows.iter().enumerate() {
            let exe = window.exe.to_string_lossy();
            let title = window_title(window, &exe);
            let fuzzy = score_window(&prepared, title, &exe);
            let alias_rank = alias_rank(title, &alias_matches, &mut alias_used);
            if fuzzy.is_some() || alias_rank.is_some() {
                candidates.push(Candidate {
                    order: self.root.len() + index,
                    alias_rank,
                    rank: f64::from(fuzzy.unwrap_or(0)),
                    source: Match::Window(window),
                });
                if candidates.len() == 2 * MAX_RESULTS {
                    Candidate::trim(&mut candidates);
                }
            }
        }
        let mut browser_matches: Vec<(u32, usize)> = self
            .sources
            .browser_entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                browser_match_score(&prepared, entry).map(|score| (score, index))
            })
            .collect();
        let compare_browser =
            |a: &(u32, usize), b: &(u32, usize)| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1));
        if browser_matches.len() > MAX_BROWSER_RESULTS {
            browser_matches.select_nth_unstable_by(MAX_BROWSER_RESULTS, compare_browser);
            browser_matches.truncate(MAX_BROWSER_RESULTS);
        }
        browser_matches.sort_unstable_by(compare_browser);
        let browser_base = self.root.len() + self.sources.windows.len();
        for (score, index) in browser_matches {
            let entry = &self.sources.browser_entries[index];
            let frecency = self
                .sources
                .frecency
                .score(&format!("browser:{}", entry.url), now);
            candidates.push(Candidate {
                order: browser_base + index,
                alias_rank: None,
                rank: f64::from(score) * (1.0 + 0.1 * frecency.ln_1p()),
                source: Match::Browser(entry),
            });
        }

        Candidate::trim(&mut candidates);
        candidates.sort_unstable_by(Candidate::compare);
        candidates
            .into_iter()
            .map(|candidate| candidate.source.into_item())
            .collect()
    }

    fn clipboard(&self, query: &str, now: u64) -> Vec<Section> {
        let prepared = fuzzy::Query::new(query);
        let folded = prepared.folded();
        let items: Vec<Arc<Item>> = self
            .sources
            .history
            .iter()
            .filter(|clip| clip.matches(&prepared, &folded))
            .take(MAX_VIEW_ROWS)
            .map(|clip| Arc::new(clip_item(clip, now)))
            .collect();
        if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Clipboard History".to_owned(),
                items,
            }]
        }
    }

    fn files(&self, query: &str, now: u64) -> Vec<Section> {
        FileSearch::new(self.sources.files.clone())
            .search(query, &self.sources.frecency, now, || false)
            .unwrap_or_default()
    }

    fn processes(&self, query: &str) -> Vec<Section> {
        let needle = query.trim().to_lowercase();
        let mut matching: Vec<&ProcessEntry> = self
            .sources
            .processes
            .iter()
            .filter(|process| {
                needle.is_empty()
                    || process.name.to_lowercase().contains(&needle)
                    || process.title.to_lowercase().contains(&needle)
                    || process.pid.to_string().contains(&needle)
            })
            .collect();
        matching.sort_unstable_by(|a, b| {
            b.memory_mb
                .cmp(&a.memory_mb)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.pid.cmp(&b.pid))
        });
        matching.truncate(MAX_VIEW_ROWS);
        if matching.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Processes".to_owned(),
                items: matching
                    .into_iter()
                    .map(|process| Arc::new(process_item(process)))
                    .collect(),
            }]
        }
    }

    fn calc_history(&self, query: &str) -> Vec<Section> {
        let needle = query.trim().to_lowercase();
        let items: Vec<Arc<Item>> = self
            .sources
            .calc_history
            .entries
            .iter()
            .filter(|entry| {
                needle.is_empty()
                    || entry.expression.to_lowercase().contains(&needle)
                    || entry.display.to_lowercase().contains(&needle)
                    || entry.copy.to_lowercase().contains(&needle)
            })
            .take(MAX_VIEW_ROWS)
            .map(|entry| Arc::new(calc_history_item(entry)))
            .collect();
        if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Calculator History".to_owned(),
                items,
            }]
        }
    }

    fn timers(&self, query: &str, now: u64) -> Vec<Section> {
        let needle = query.trim().to_lowercase();
        let mut timers: Vec<&Timer> = self
            .sources
            .timers
            .iter()
            .filter(|timer| {
                needle.is_empty()
                    || timer.label.to_lowercase().contains(&needle)
                    || (if timer.reminder { "reminder" } else { "timer" }).contains(&needle)
            })
            .collect();
        timers.sort_by_key(|timer| timer.due_at);
        let items: Vec<Arc<Item>> = timers
            .into_iter()
            .take(MAX_VIEW_ROWS)
            .map(|timer| Arc::new(timer_item(timer, Some(timer.due_at.saturating_sub(now)))))
            .collect();
        if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Timers".to_owned(),
                items,
            }]
        }
    }

    fn notes(&self, query: &str) -> Vec<Section> {
        let needle = query.trim().to_lowercase();
        let mut notes: Vec<&Note> = self
            .sources
            .notes
            .iter()
            .filter(|note| needle.is_empty() || note.text.to_lowercase().contains(&needle))
            .collect();
        notes.sort_unstable_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| b.id.cmp(&a.id))
        });
        let items: Vec<Arc<Item>> = notes
            .into_iter()
            .take(MAX_VIEW_ROWS)
            .map(|note| Arc::new(note_item(note)))
            .collect();
        if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Notes".to_owned(),
                items,
            }]
        }
    }

    fn color_picker(&self) -> Vec<Section> {
        let Some((r, g, b)) = self.sources.color else {
            return Vec::new();
        };
        let hex = format!("#{r:02x}{g:02x}{b:02x}");
        let rgb = format!("rgb({r}, {g}, {b})");
        let hex_text: Arc<str> = Arc::from(hex.as_str());
        let rgb_text: Arc<str> = Arc::from(rgb.as_str());
        vec![Section {
            title: "Color".to_owned(),
            items: vec![Arc::new(Item {
                id: format!("color:{hex}"),
                title: hex.clone(),
                subtitle: rgb.clone(),
                kind: "Color",
                icon: Icon::Glyph(Glyph::Image),
                keywords: vec![
                    "color".to_owned(),
                    "colour".to_owned(),
                    "hex".to_owned(),
                    "rgb".to_owned(),
                    hex,
                    rgb,
                ],
                actions: vec![
                    Action {
                        title: "Copy Hex",
                        effect: Effect::Copy(hex_text),
                    },
                    Action {
                        title: "Copy RGB",
                        effect: Effect::Copy(rgb_text),
                    },
                ],
            })],
        }]
    }

    fn windows(&self, query: &str) -> Vec<Section> {
        let items: Vec<Arc<Item>> = if query.is_empty() {
            self.sources
                .windows
                .iter()
                .take(MAX_VIEW_ROWS)
                .map(|window| Arc::new(window_item(window)))
                .collect()
        } else {
            let prepared = fuzzy::Query::new(query);
            let mut matches: Vec<(u32, usize, &OpenWindow)> = self
                .sources
                .windows
                .iter()
                .enumerate()
                .filter_map(|(index, window)| {
                    window_match_score(&prepared, window).map(|score| (score, index, window))
                })
                .collect();
            rank_view(&mut matches, |a, b| {
                b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
            });
            matches
                .into_iter()
                .map(|(_, _, window)| Arc::new(window_item(window)))
                .collect()
        };
        if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Windows".to_owned(),
                items,
            }]
        }
    }

    fn snippets(&self, query: &str, now: u64) -> Vec<Section> {
        let snippets = &self.sources.config.snippets;
        let items: Vec<Arc<Item>> = if query.is_empty() {
            snippets
                .iter()
                .take(MAX_VIEW_ROWS)
                .map(|snippet| Arc::new(snippet_item(snippet)))
                .collect()
        } else {
            let prepared = fuzzy::Query::new(query);
            let mut matches: Vec<(f64, usize)> = snippets
                .iter()
                .enumerate()
                .filter_map(|(index, snippet)| {
                    let fuzzy_score = snippet_match_score(&prepared, snippet)?;
                    let frecency = self.sources.frecency.score(&snippet_id(snippet), now);
                    let score = fuzzy_score as f64 * (1.0 + 0.1 * frecency.ln_1p());
                    Some((score, index))
                })
                .collect();
            rank_view(&mut matches, |a, b| {
                b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1))
            });
            matches
                .into_iter()
                .map(|(_, index)| Arc::new(snippet_item(&snippets[index])))
                .collect()
        };
        if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Snippets".to_owned(),
                items,
            }]
        }
    }

    fn emoji(&self, query: &str, now: u64) -> Vec<Section> {
        let entries = emoji::entries();
        if query.is_empty() {
            let mut recent: Vec<(f64, usize)> = entries
                .iter()
                .enumerate()
                .filter_map(|(index, entry)| {
                    let score = self.sources.frecency.score(&entry.id, now);
                    (score > 0.0).then_some((score, index))
                })
                .collect();
            recent.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            recent.truncate(MAX_RECENT_EMOJI);
            let mut sections = Vec::with_capacity(2);
            if !recent.is_empty() {
                sections.push(Section {
                    title: "Recent".to_owned(),
                    items: recent
                        .into_iter()
                        .map(|(_, index)| Arc::new(emoji_item(&entries[index])))
                        .collect(),
                });
            }
            let items: Vec<Arc<Item>> = entries
                .iter()
                .take(MAX_VIEW_ROWS)
                .map(|entry| Arc::new(emoji_item(entry)))
                .collect();
            sections.push(Section {
                title: "Emoji & Symbols".to_owned(),
                items,
            });
            return sections;
        }
        let prepared = fuzzy::Query::new(query);
        let mut matches: Vec<(f64, usize)> = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let by_name = prepared.score(entry.name);
                let by_shortcode = entry
                    .shortcodes
                    .iter()
                    .filter_map(|shortcode| prepared.score(shortcode).map(|score| score * 3 / 4))
                    .max();
                let fuzzy_score = match (by_name, by_shortcode) {
                    (Some(name), Some(shortcode)) => name.max(shortcode),
                    (Some(name), None) => name,
                    (None, Some(shortcode)) => shortcode,
                    (None, None) => return None,
                };
                let frecency = self.sources.frecency.score(&entry.id, now);
                let score = f64::from(fuzzy_score) * (1.0 + 0.1 * frecency.ln_1p());
                Some((score, index))
            })
            .collect();
        rank_view(&mut matches, |a, b| {
            b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1))
        });
        if matches.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Emoji & Symbols".to_owned(),
                items: matches
                    .into_iter()
                    .map(|(_, index)| Arc::new(emoji_item(&entries[index])))
                    .collect(),
            }]
        }
    }
}

fn rank_view<T>(matches: &mut Vec<T>, compare: impl Fn(&T, &T) -> Ordering) {
    if matches.len() > MAX_VIEW_ROWS {
        matches.select_nth_unstable_by(MAX_VIEW_ROWS, &compare);
        matches.truncate(MAX_VIEW_ROWS);
    }
    matches.sort_unstable_by(compare);
}

struct Candidate<'a> {
    order: usize,
    alias_rank: Option<usize>,
    rank: f64,
    source: Match<'a>,
}

impl Candidate<'_> {
    // Include discovery order so an unstable partition cannot change ties.
    fn compare(&self, other: &Self) -> std::cmp::Ordering {
        self.alias_rank
            .unwrap_or(usize::MAX)
            .cmp(&other.alias_rank.unwrap_or(usize::MAX))
            .then_with(|| other.rank.total_cmp(&self.rank))
            .then_with(|| self.order.cmp(&other.order))
    }

    fn trim(candidates: &mut Vec<Self>) {
        if candidates.len() > MAX_RESULTS {
            candidates.select_nth_unstable_by(MAX_RESULTS, Self::compare);
            candidates.truncate(MAX_RESULTS);
        }
    }
}

// Rank borrowed data; build the actions and expand templates only for visible results.
enum Match<'a> {
    Root(&'a Arc<Item>),
    Window(&'a OpenWindow),
    Browser(&'a BrowserEntry),
    Quicklink {
        root: &'a Item,
        rest: &'a str,
        is_url: bool,
    },
}

impl Match<'_> {
    fn into_item(self) -> Arc<Item> {
        match self {
            Self::Root(item) => Arc::clone(item),
            Self::Window(window) => Arc::new(window_item(window)),
            Self::Browser(entry) => Arc::new(browser_item(entry)),
            Self::Quicklink { root, rest, is_url } => {
                let query = if is_url {
                    Cow::Owned(percent_encode(rest))
                } else {
                    Cow::Borrowed(rest)
                };
                let target = root.subtitle.replace("{query}", &query);
                Arc::new(Item {
                    id: root.id.clone(),
                    title: root.title.clone(),
                    kind: root.kind,
                    icon: root.icon.clone(),
                    keywords: root.keywords.clone(),
                    actions: vec![quicklink_action(target.clone(), is_url)],
                    subtitle: target,
                })
            }
        }
    }
}

/// A worker-owned file index. Replacing the index also discards cached matches.
#[derive(Default)]
pub struct FileSearch {
    index: FileIndex,
    cache: MatchCache,
}

/// Paths in discovery order, in three flat buffers instead of one allocation
/// each: siblings share their folder's text, and a scan reads memory in order.
#[derive(Default)]
struct FileIndex {
    /// Folder paths, each with its closing separator, end to end.
    dirs: String,
    dir_ends: Vec<u32>,
    /// What follows the folder in each path, end to end.
    names: String,
    files: Vec<FileEntry>,
}

struct FileEntry {
    /// Which characters the name has: most names are ruled out by this alone.
    chars: u64,
    dir: u32,
    name_end: u32,
}

impl FileIndex {
    /// Paths that aren't valid Unicode can't be typed or opened as text: left out.
    fn new(paths: Vec<PathBuf>) -> Self {
        let mut index = Self {
            files: Vec::with_capacity(paths.len()),
            ..Self::default()
        };
        for path in paths {
            let Some(full) = path.to_str() else { continue };
            let split = split_name(full);
            let (dir, name) = full.split_at(split);
            if index.dir_ends.is_empty() || index.dir(index.dir_ends.len() - 1) != dir {
                index.dirs.push_str(dir);
                let Ok(end) = u32::try_from(index.dirs.len()) else {
                    break;
                };
                index.dir_ends.push(end);
            }
            index.names.push_str(name);
            let Ok(name_end) = u32::try_from(index.names.len()) else {
                break;
            };
            index.files.push(FileEntry {
                chars: fuzzy::char_mask(name),
                dir: index.dir_ends.len() as u32 - 1,
                name_end,
            });
        }
        index.dirs.shrink_to_fit();
        index.dir_ends.shrink_to_fit();
        index.names.shrink_to_fit();
        index.files.shrink_to_fit();
        index
    }

    fn dir(&self, dir: usize) -> &str {
        let start = if dir == 0 { 0 } else { self.dir_ends[dir - 1] };
        &self.dirs[start as usize..self.dir_ends[dir] as usize]
    }

    /// The folder and the name of one file: together, its path.
    fn parts(&self, file: usize) -> (&str, &str) {
        let start = if file == 0 {
            0
        } else {
            self.files[file - 1].name_end
        };
        let entry = &self.files[file];
        (
            self.dir(entry.dir as usize),
            &self.names[start as usize..entry.name_end as usize],
        )
    }

    fn path(&self, file: usize) -> PathBuf {
        let (dir, name) = self.parts(file);
        PathBuf::from([dir, name].concat())
    }
}

/// Where the last component starts. Closing separators stay with the name.
fn split_name(full: &str) -> usize {
    let bytes = full.as_bytes();
    let separator = |b: &u8| matches!(b, b'/' | b'\\');
    let end = bytes
        .iter()
        .rposition(|b| !separator(b))
        .map_or(0, |i| i + 1);
    bytes[..end]
        .iter()
        .rposition(separator)
        .map_or(0, |i| i + 1)
}

#[derive(Default)]
struct MatchCache {
    query: String,
    indices: Vec<u32>,
    // File actions and labels depend only on the path. Do not keep the row
    // alive when the user leaves Files or when a new index replaces this one.
    rows: Vec<(usize, Weak<Item>)>,
}

impl MatchCache {
    fn row(&mut self, slot: usize, index: usize, files: &FileIndex) -> Arc<Item> {
        if let Some((previous, item)) = self.rows.get(slot)
            && *previous == index
            && let Some(item) = item.upgrade()
        {
            return item;
        }
        let item = Arc::new(file_item(&files.path(index)));
        let entry = (index, Arc::downgrade(&item));
        if let Some(old) = self.rows.get_mut(slot) {
            *old = entry;
        } else {
            self.rows.push(entry);
        }
        item
    }
}

impl FileSearch {
    /// Take ownership of the paths in discovery order.
    pub fn new(files: Vec<PathBuf>) -> Self {
        Self {
            index: FileIndex::new(files),
            cache: MatchCache::default(),
        }
    }

    /// Return `None` if superseded. Only a complete scan can populate the cache.
    pub fn search(
        &mut self,
        query: &str,
        frecency: &Frecency,
        now: u64,
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<Section>> {
        if cancelled() {
            return None;
        }
        let query = query.trim();
        let items = if query.is_empty() {
            (0..self.index.files.len().min(MAX_VIEW_ROWS))
                .map(|file| Arc::new(file_item(&self.index.path(file))))
                .collect()
        } else {
            self.matches(query, frecency, now, cancelled)?
        };
        Some(if items.is_empty() {
            Vec::new()
        } else {
            vec![Section {
                title: "Files".to_owned(),
                items,
            }]
        })
    }

    fn matches(
        &mut self,
        query: &str,
        frecency: &Frecency,
        now: u64,
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<Arc<Item>>> {
        let Self { index, cache } = self;
        let prepared = fuzzy::Query::new(query);
        let wanted = fuzzy::char_mask(&prepared.folded());
        // Both filename subsequences and path substrings can only narrow on append.
        // Retain every match, not just the visible 200: a later exact match can jump to first.
        let narrow = !cache.query.is_empty() && query.starts_with(&cache.query);
        let count = if narrow {
            cache.indices.len()
        } else {
            index.files.len()
        };
        // Compaction overwrites the old list. A cancelled pass must not
        // advertise the partially overwritten indices as a valid prefix.
        cache.query.clear();
        let mut kept = 0;
        let spans_components = query.contains(['/', '\\']);
        let mut last_dir = None;
        let mut scratch = String::new();
        let mut heap = BinaryHeap::with_capacity(MAX_VIEW_ROWS.min(count));
        let usage = frecency.file_scorer(now);
        let used_lengths = frecency.file_lengths();
        for i in 0..count {
            if i % 1024 == 0 && cancelled() {
                return None;
            }
            let file = if narrow { cache.indices[i] as usize } else { i };
            let entry = &index.files[file];
            let by_name = if wanted & !entry.chars == 0 {
                let (_, name) = index.parts(file);
                prepared.score(name.trim_end_matches(['/', '\\']))
            } else {
                None
            };
            let score = match by_name {
                Some(score) => score,
                None => {
                    // A substring of the name would have matched above. Without a
                    // separator, only the folder can match, and siblings share it.
                    let matched = if spans_components {
                        let (dir, name) = index.parts(file);
                        join(&mut scratch, dir, name);
                        prepared.contains(&scratch)
                    } else if let Some((dir, matched)) = last_dir
                        && dir == entry.dir
                    {
                        matched
                    } else {
                        let dir = index.dir(entry.dir as usize);
                        let matched =
                            prepared.contains(dir.strip_suffix(['/', '\\']).unwrap_or(dir));
                        last_dir = Some((entry.dir, matched));
                        matched
                    };
                    if !matched {
                        continue;
                    }
                    fuzzy::SUBSTRING / 4
                }
            };
            // kept <= i, so a hit never overwrites an unread index.
            if kept < cache.indices.len() {
                cache.indices[kept] = file as u32;
            } else {
                cache.indices.push(file as u32);
            }
            kept += 1;
            let mut score = f64::from(score);
            let (dir, name) = index.parts(file);
            if used_lengths.contains(dir.len() + name.len()) {
                join(&mut scratch, dir, name);
                score *= 1.0 + 0.1 * usage(&scratch).ln_1p();
            }
            let candidate = FileCandidate { score, index: file };
            if heap.len() < MAX_VIEW_ROWS {
                heap.push(candidate);
            } else if let Some(mut worst) = heap.peek_mut()
                && candidate < *worst
            {
                *worst = candidate;
            }
        }
        if cancelled() {
            return None;
        }
        query.clone_into(&mut cache.query);
        cache.indices.truncate(kept);
        cache.rows.truncate(heap.len());
        Some(
            heap.into_sorted_vec()
                .into_iter()
                .enumerate()
                .map(|(slot, candidate)| cache.row(slot, candidate.index, index))
                .collect(),
        )
    }
}

fn join(out: &mut String, dir: &str, name: &str) {
    out.clear();
    out.push_str(dir);
    out.push_str(name);
}

struct FileCandidate {
    score: f64,
    index: usize,
}
impl Ord for FileCandidate {
    fn cmp(&self, other: &Self) -> Ordering {
        // The max-heap evicts the lowest score, breaking ties by latest index.
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.index.cmp(&other.index))
    }
}
impl PartialOrd for FileCandidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for FileCandidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for FileCandidate {}

fn push_unique(root: &mut Vec<Arc<Item>>, seen: &mut HashSet<String>, item: Item) {
    if seen.insert(item.id.clone()) {
        root.push(Arc::new(item));
    }
}

fn quicklink_action(target: String, is_url: bool) -> Action {
    let effect = if is_url {
        Effect::OpenUrl(target)
    } else {
        Effect::Open(target.into())
    };
    Action {
        title: "Open",
        effect,
    }
}

fn quicklink_item(link: &Quicklink) -> Item {
    let is_url = is_url(&link.target);
    let icon = if is_url { Glyph::Globe } else { Glyph::Link };
    Item {
        id: format!("quicklink:{}|{}", link.name, link.target),
        title: link.name.clone(),
        subtitle: link.target.clone(),
        kind: "Quicklink",
        icon: Icon::Glyph(icon),
        keywords: vec![link.target.clone()],
        actions: vec![quicklink_action(link.target.clone(), is_url)],
    }
}

fn layout_item(preset: &crate::config::WindowPreset) -> Option<Item> {
    let name = preset.name.trim();
    if name.is_empty() {
        return None;
    }
    let count = preset.windows.len();
    let subtitle = match count {
        0 => "Window layout".to_owned(),
        1 => "Window layout · 1 window".to_owned(),
        count => format!("Window layout · {count} windows"),
    };
    let mut keywords = vec![
        "layout".to_owned(),
        "window layout".to_owned(),
        "workspace".to_owned(),
        "preset".to_owned(),
        name.to_owned(),
    ];
    for window in &preset.windows {
        if !window.exe.is_empty() {
            keywords.push(window.exe.clone());
        }
        if !window.title.is_empty() {
            keywords.push(window.title.clone());
        }
    }
    Some(Item {
        id: format!("layout:{name}"),
        title: name.to_owned(),
        subtitle,
        kind: "Window Layout",
        icon: Icon::Glyph(Glyph::Window),
        keywords,
        actions: vec![
            Action {
                title: "Restore",
                effect: Effect::RestoreWindowLayout(name.to_owned()),
            },
            Action {
                title: "Delete",
                effect: Effect::DeleteWindowLayout(name.to_owned()),
            },
        ],
    })
}

fn macro_item(macro_: &crate::config::Macro) -> Option<Item> {
    let name = macro_.name.trim();
    if name.is_empty() {
        return None;
    }
    let steps = macro_.steps.len();
    let mut keywords = vec![
        "macro".to_owned(),
        "command chain".to_owned(),
        "automation".to_owned(),
    ];
    keywords.extend(macro_.keywords.iter().cloned());
    Some(Item {
        id: format!("macro:{name}"),
        title: name.to_owned(),
        subtitle: format!("Macro · {steps} step{}", if steps == 1 { "" } else { "s" }),
        kind: "Macro",
        icon: Icon::Glyph(Glyph::Terminal),
        keywords,
        actions: vec![Action {
            title: "Run Macro",
            effect: Effect::RunMacro(name.to_owned()),
        }],
    })
}

fn note_item(note: &Note) -> Item {
    let text: Arc<str> = Arc::from(note.text.as_str());
    let first_line = note.text.lines().next().unwrap_or_default().trim();
    let title: String = first_line.chars().take(80).collect();
    let title = if title.is_empty() {
        "Quick Note".to_owned()
    } else {
        title
    };
    Item {
        id: format!("note:{}", note.id),
        title,
        subtitle: "Quick Note".to_owned(),
        kind: "Note",
        icon: Icon::Glyph(Glyph::Snippet),
        keywords: vec![note.text.clone()],
        actions: vec![
            Action {
                title: "Copy",
                effect: Effect::Copy(text.clone()),
            },
            Action {
                title: "Paste",
                effect: Effect::Paste(text),
            },
            Action {
                title: "Delete",
                effect: Effect::DeleteNote(note.id),
            },
        ],
    }
}

fn timer_item(timer: &Timer, remaining: Option<u64>) -> Item {
    let kind = if timer.reminder { "Reminder" } else { "Timer" };
    let title = if timer.label.trim().is_empty() {
        kind.to_owned()
    } else {
        timer.label.clone()
    };
    let subtitle = match remaining {
        Some(seconds) => format!("{kind} · {} left", timers::format_remaining(seconds)),
        None => kind.to_owned(),
    };
    Item {
        id: format!("timer:{}", timer.id),
        title,
        subtitle,
        kind: "Timer",
        icon: Icon::Glyph(Glyph::History),
        keywords: vec![kind.to_owned(), "timer".to_owned()],
        actions: vec![Action {
            title: "Cancel",
            effect: Effect::CancelTimer(timer.id),
        }],
    }
}

fn browser_item(entry: &BrowserEntry) -> Item {
    let title = if entry.title.trim().is_empty() {
        entry.url.clone()
    } else {
        entry.title.clone()
    };
    Item {
        id: format!("browser:{}", entry.url),
        title,
        subtitle: entry.url.clone(),
        kind: "Browser",
        icon: Icon::Glyph(Glyph::Globe),
        keywords: vec![entry.title.clone(), entry.url.clone(), entry.source.clone()],
        actions: vec![Action {
            title: "Open",
            effect: Effect::OpenUrl(entry.url.clone()),
        }],
    }
}

fn browser_match_score(query: &fuzzy::Query<'_>, entry: &BrowserEntry) -> Option<u32> {
    let title = query.score(&entry.title);
    let url = query.score(&entry.url).map(|score| score * 3 / 4);
    let source = query.score(&entry.source).map(|score| score / 2);
    [title, url, source].into_iter().flatten().max()
}

fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// Returns what follows `keyword` when it is the whole query or separated by
/// whitespace, trimmed.
fn command_arg<'a>(query: &'a str, keyword: &str) -> Option<&'a str> {
    let rest = strip_prefix_ci(query, keyword)?;
    if rest.is_empty() {
        return Some("");
    }
    rest.chars()
        .next()
        .filter(|ch| ch.is_whitespace())
        .map(|_| rest.trim())
}

fn timer_query(query: &str) -> Option<(bool, &str)> {
    for (keyword, reminder) in [("timer", false), ("remind", true)] {
        if let Some(rest) = command_arg(query, keyword)
            && !rest.is_empty()
        {
            return Some((reminder, rest));
        }
    }
    None
}

fn parse_percent(text: &str) -> Option<u8> {
    let value: u16 = text.trim().trim_end_matches('%').trim().parse().ok()?;
    u8::try_from(value).ok().filter(|percent| *percent <= 100)
}

fn password_length(query: &str) -> Option<usize> {
    let rest = command_arg(query, "password").or_else(|| command_arg(query, "pw"))?;
    if rest.is_empty() {
        return Some(20);
    }
    if !rest.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let length: usize = rest.parse().ok()?;
    Some(length.clamp(8, 128))
}

fn builtin_items() -> Vec<Item> {
    let mut items = Vec::new();
    let mut push = |id: &str,
                    title: &str,
                    subtitle: &str,
                    kind: &'static str,
                    icon: Glyph,
                    title_action: &'static str,
                    effect: Effect,
                    keywords: &[&str]| {
        items.push(Item {
            id: id.to_owned(),
            title: title.to_owned(),
            subtitle: subtitle.to_owned(),
            kind,
            icon: Icon::Glyph(icon),
            keywords: keywords
                .iter()
                .map(|keyword| (*keyword).to_owned())
                .collect(),
            actions: vec![Action {
                title: title_action,
                effect,
            }],
        });
    };

    push(
        "cmd:view.clipboard",
        "Clipboard History",
        "",
        "Command",
        Glyph::Clipboard,
        "Open",
        Effect::Push(View::Clipboard),
        &["clipboard", "history", "clips", "paste", "copied"],
    );
    push(
        "cmd:view.files",
        "Search Files",
        "",
        "Command",
        Glyph::Search,
        "Open",
        Effect::Push(View::Files),
        &["files", "search files", "find", "folders", "explorer"],
    );
    push(
        "cmd:view.windows",
        "Switch Windows",
        "",
        "Command",
        Glyph::Window,
        "Open",
        Effect::Push(View::Windows),
        &["windows", "switch", "alt tab", "tasks", "focus"],
    );
    push(
        "cmd:view.snippets",
        "Search Snippets",
        "",
        "Command",
        Glyph::Snippet,
        "Open",
        Effect::Push(View::Snippets),
        &["snippets", "snippet", "text", "templates", "insert"],
    );
    push(
        "cmd:view.emoji",
        "Emoji & Symbols",
        "",
        "Command",
        Glyph::Emoji,
        "Open",
        Effect::Push(View::Emoji),
        &[
            "emoji",
            "emoticon",
            "smiley",
            "symbol",
            "character",
            "arrow",
        ],
    );
    push(
        "cmd:view.processes",
        "Processes",
        "Running apps and background processes",
        "Command",
        Glyph::Process,
        "Open",
        Effect::Push(View::Processes),
        &["process", "task", "kill", "end task", "processes"],
    );
    push(
        "cmd:view.calchistory",
        "Calculator History",
        "Past calculations and conversions",
        "Command",
        Glyph::History,
        "Open",
        Effect::Push(View::CalcHistory),
        &["calculator history", "calculations", "results"],
    );
    push(
        "cmd:clip.restore",
        "Restore Deleted Clips",
        "Bring back removed clipboard items",
        "Command",
        Glyph::History,
        "Run",
        Effect::RestoreClips,
        &["clipboard restore", "restore", "undo", "deleted clips"],
    );
    push(
        "cmd:view.notes",
        "Quick Notes",
        "Saved quick notes",
        "Command",
        Glyph::Snippet,
        "Open",
        Effect::Push(View::Notes),
        &[
            "notes",
            "note",
            "quick notes",
            "memo",
            "scratchpad",
            "writing",
        ],
    );
    push(
        "cmd:note.add",
        "Add Quick Note",
        "Save a short note",
        "Command",
        Glyph::Snippet,
        "Add",
        Effect::AddNote,
        &["add note", "new note", "quick note", "note", "memo"],
    );
    push(
        "cmd:view.timers",
        "Timers",
        "Countdown timers and reminders",
        "Command",
        Glyph::History,
        "Open",
        Effect::Push(View::Timers),
        &[
            "timers",
            "timer",
            "reminders",
            "reminder",
            "countdown",
            "stopwatch",
        ],
    );
    push(
        "cmd:tools.color",
        "Color Picker",
        "Pick a colour from the screen",
        "Command",
        Glyph::Image,
        "Pick",
        Effect::PickColor,
        &["color", "colour", "picker", "eyedropper", "hex", "rgb"],
    );
    push(
        "cmd:screenshot.region",
        "Screenshot Region",
        "Capture part of the screen to the clipboard",
        "Command",
        Glyph::Image,
        "Capture",
        Effect::Screenshot(ScreenshotKind::Region),
        &[
            "screenshot",
            "screen shot",
            "snip",
            "capture",
            "region",
            "area",
        ],
    );
    push(
        "cmd:screenshot.window",
        "Screenshot Window",
        "Capture the active window to the clipboard",
        "Command",
        Glyph::Image,
        "Capture",
        Effect::Screenshot(ScreenshotKind::Window),
        &["screenshot", "screen shot", "snip", "capture", "window"],
    );
    push(
        "cmd:screenshot.fullscreen",
        "Screenshot Full Screen",
        "Capture the primary screen to the clipboard",
        "Command",
        Glyph::Image,
        "Capture",
        Effect::Screenshot(ScreenshotKind::FullScreen),
        &[
            "screenshot",
            "screen shot",
            "snip",
            "capture",
            "full screen",
            "screen",
        ],
    );
    push(
        "cmd:clipboard.ocr",
        "OCR Clipboard Image",
        "Extract text from the clipboard image",
        "Command",
        Glyph::Clipboard,
        "Read Text",
        Effect::OcrClipboard,
        &[
            "ocr",
            "text from image",
            "clipboard image",
            "extract text",
            "recognize",
        ],
    );
    push(
        "cmd:clipboard.annotate",
        "Annotate Clipboard Image",
        "Open the clipboard image in Paint",
        "Command",
        Glyph::Image,
        "Annotate",
        Effect::AnnotateClipboard,
        &["annotate", "paint", "draw", "markup", "edit image"],
    );
    push(
        "cmd:tools.password",
        "Generate Password",
        "Copy a random secure password",
        "Command",
        Glyph::Lock,
        "Generate",
        Effect::GeneratePassword(20),
        &["password", "generate", "random", "secure", "passphrase"],
    );
    push(
        "cmd:layout.save",
        "Save Window Layout",
        "Remember the positions of open windows",
        "Command",
        Glyph::Window,
        "Save",
        Effect::SaveWindowLayout,
        &[
            "layout",
            "window layout",
            "workspace",
            "save windows",
            "arrange",
        ],
    );
    push(
        "cmd:plugins.install",
        "Install Plugin",
        "Install a plugin from a URL",
        "Command",
        Glyph::Folder,
        "Install",
        Effect::InstallPlugin,
        &["plugin", "install plugin", "extension", "addon"],
    );
    push(
        "cmd:plugins.update",
        "Update Plugins",
        "Update installed plugins",
        "Command",
        Glyph::Folder,
        "Update",
        Effect::UpdatePlugins,
        &["plugin", "update plugins", "extensions", "upgrade"],
    );
    push(
        "cmd:update.rollback",
        "Roll Back Previous Version",
        "Restore the launcher version saved before the last update",
        "Command",
        Glyph::History,
        "Roll Back",
        Effect::Rollback,
        &[
            "rollback",
            "roll back",
            "previous version",
            "downgrade",
            "undo update",
        ],
    );
    push(
        "cmd:open.wifi-settings",
        "Open Wi-Fi Settings",
        "Windows Wi-Fi settings",
        "Command",
        Glyph::Globe,
        "Open",
        Effect::OpenUrl("ms-settings:network-wifi".to_owned()),
        &["wifi settings", "wi-fi", "wireless", "network", "settings"],
    );
    push(
        "cmd:open.bluetooth-settings",
        "Bluetooth Settings",
        "Windows Bluetooth settings",
        "Command",
        Glyph::Link,
        "Open",
        Effect::OpenUrl("ms-settings:bluetooth".to_owned()),
        &[
            "bluetooth settings",
            "bluetooth",
            "pair",
            "device",
            "settings",
        ],
    );

    for (command, title, icon, keywords) in [
        (
            SystemCommand::Lock,
            "Lock",
            Glyph::Lock,
            &["lock", "lock screen", "secure"][..],
        ),
        (
            SystemCommand::Sleep,
            "Sleep",
            Glyph::Power,
            &["sleep", "suspend", "hibernate"][..],
        ),
        (
            SystemCommand::Restart,
            "Restart",
            Glyph::Power,
            &["restart", "reboot", "reset"][..],
        ),
        (
            SystemCommand::ShutDown,
            "Shut Down",
            Glyph::Power,
            &["shut down", "shutdown", "power off", "turn off"][..],
        ),
        (
            SystemCommand::SignOut,
            "Sign Out",
            Glyph::Power,
            &["sign out", "signout", "log out", "logout"][..],
        ),
        (
            SystemCommand::EmptyRecycleBin,
            "Empty Recycle Bin",
            Glyph::Trash,
            &[
                "empty recycle bin",
                "recycle",
                "bin",
                "trash",
                "clear trash",
            ][..],
        ),
        (
            SystemCommand::VolumeUp,
            "Volume Up",
            Glyph::Volume,
            &["volume up", "louder", "increase volume", "sound"][..],
        ),
        (
            SystemCommand::VolumeDown,
            "Volume Down",
            Glyph::Volume,
            &["volume down", "quieter", "decrease volume", "sound"][..],
        ),
        (
            SystemCommand::ToggleMute,
            "Toggle Mute",
            Glyph::Volume,
            &["toggle mute", "mute", "unmute", "silence"][..],
        ),
        (
            SystemCommand::DisplayOff,
            "Display Off",
            Glyph::Power,
            &["display off", "screen off", "monitor off"][..],
        ),
        (
            SystemCommand::BrightnessUp,
            "Brightness Up",
            Glyph::Power,
            &[
                "brightness up",
                "brighter",
                "brighten display",
                "increase brightness",
            ][..],
        ),
        (
            SystemCommand::BrightnessDown,
            "Brightness Down",
            Glyph::Power,
            &[
                "brightness down",
                "dimmer",
                "dim display",
                "decrease brightness",
            ][..],
        ),
        (
            SystemCommand::ToggleWifi,
            "Toggle Wi-Fi",
            Glyph::Globe,
            &["toggle wi-fi", "wifi", "wi-fi", "wireless"][..],
        ),
        (
            SystemCommand::ToggleBluetooth,
            "Toggle Bluetooth",
            Glyph::Link,
            &["toggle bluetooth", "bluetooth"][..],
        ),
        (
            SystemCommand::ToggleNightLight,
            "Toggle Night Light",
            Glyph::Power,
            &["toggle night light", "night light", "nightlight"][..],
        ),
        (
            SystemCommand::NextAudioOutput,
            "Next Audio Output",
            Glyph::Volume,
            &[
                "next audio output",
                "audio output",
                "sound output",
                "speaker",
                "headphones",
                "playback device",
            ][..],
        ),
        (
            SystemCommand::ToggleMicMute,
            "Mute Microphone",
            Glyph::Volume,
            &["mute microphone", "mic mute", "microphone", "mic"][..],
        ),
        (
            SystemCommand::MediaPlayPause,
            "Play/Pause",
            Glyph::Volume,
            &["play pause", "play", "pause", "media", "music"][..],
        ),
        (
            SystemCommand::MediaNext,
            "Next Track",
            Glyph::Volume,
            &["next track", "skip track", "next song", "media", "music"][..],
        ),
        (
            SystemCommand::MediaPrevious,
            "Previous Track",
            Glyph::Volume,
            &[
                "previous track",
                "last track",
                "previous song",
                "media",
                "music",
            ][..],
        ),
        (
            SystemCommand::MediaStop,
            "Stop Media",
            Glyph::Volume,
            &["stop media", "stop music", "media", "music"][..],
        ),
        (
            SystemCommand::NextWifiProfile,
            "Next Wi-Fi Network",
            Glyph::Globe,
            &[
                "next wifi",
                "next wi-fi network",
                "wifi",
                "wireless",
                "network",
                "connect",
            ][..],
        ),
    ] {
        let id = format!("cmd:system.{command:?}").to_lowercase();
        let subtitle = match command {
            SystemCommand::Lock => "Lock the workstation",
            SystemCommand::Sleep => "Put the computer to sleep",
            SystemCommand::Restart => "Restart the computer (reboot)",
            SystemCommand::ShutDown => "Shut down the computer",
            SystemCommand::SignOut => "Sign out of Windows",
            SystemCommand::EmptyRecycleBin => "Delete everything in the Recycle Bin",
            SystemCommand::VolumeUp => "Increase the volume",
            SystemCommand::VolumeDown => "Decrease the volume",
            SystemCommand::ToggleMute => "Mute or unmute the sound",
            SystemCommand::DisplayOff => "Turn the display off",
            SystemCommand::BrightnessUp => "Brighten the display",
            SystemCommand::BrightnessDown => "Dim the display",
            SystemCommand::ToggleWifi => "Turn Wi-Fi on or off",
            SystemCommand::ToggleBluetooth => "Turn Bluetooth on or off",
            SystemCommand::ToggleNightLight => "Turn night light on or off",
            SystemCommand::SetVolume(_) => "Set output volume",
            SystemCommand::ToggleMicMute => "Mute or unmute the microphone",
            SystemCommand::MediaPlayPause => "Play or pause media",
            SystemCommand::MediaNext => "Skip to the next track",
            SystemCommand::MediaPrevious => "Go to the previous track",
            SystemCommand::MediaStop => "Stop media playback",
            SystemCommand::NextAudioOutput => "Switch to the next audio output",
            SystemCommand::SetBrightness(_) => "Set display brightness",
            SystemCommand::PowerMode(_) => "Switch Windows power plan",
            SystemCommand::Desktop(_) => "Switch virtual desktops",
            SystemCommand::NextWifiProfile => "Connect to the next Wi-Fi profile",
        };
        push(
            &id,
            title,
            subtitle,
            "Command",
            icon,
            "Run",
            Effect::System(command),
            keywords,
        );
    }

    for (mode, title, subtitle, keywords) in [
        (
            PowerMode::PowerSaver,
            "Power Saver",
            "Switch to the power saver plan",
            &[
                "power saver",
                "battery saver",
                "battery",
                "power mode",
                "power plan",
                "eco",
            ][..],
        ),
        (
            PowerMode::Balanced,
            "Balanced",
            "Switch to the balanced power plan",
            &["balanced", "power mode", "power plan", "power"][..],
        ),
        (
            PowerMode::HighPerformance,
            "High Performance",
            "Switch to the high performance power plan",
            &[
                "high performance",
                "performance",
                "power mode",
                "power plan",
                "power",
            ][..],
        ),
    ] {
        let id = format!("cmd:powermode.{title}")
            .replace(' ', "-")
            .to_lowercase();
        push(
            &id,
            title,
            subtitle,
            "Command",
            Glyph::Power,
            "Run",
            Effect::System(SystemCommand::PowerMode(mode)),
            keywords,
        );
    }

    for (action, title, subtitle, keywords) in [
        (
            DesktopAction::Left,
            "Virtual Desktop Left",
            "Switch to the desktop on the left",
            &[
                "virtual desktop left",
                "previous desktop",
                "desktop",
                "workspace",
            ][..],
        ),
        (
            DesktopAction::Right,
            "Virtual Desktop Right",
            "Switch to the desktop on the right",
            &[
                "virtual desktop right",
                "next desktop",
                "desktop",
                "workspace",
            ][..],
        ),
        (
            DesktopAction::New,
            "New Virtual Desktop",
            "Create a new virtual desktop",
            &[
                "new desktop",
                "new virtual desktop",
                "create desktop",
                "workspace",
            ][..],
        ),
        (
            DesktopAction::Close,
            "Close Virtual Desktop",
            "Close the current virtual desktop",
            &[
                "close desktop",
                "close virtual desktop",
                "remove desktop",
                "workspace",
            ][..],
        ),
    ] {
        let id = format!("cmd:desktop.{action:?}").to_lowercase();
        push(
            &id,
            title,
            subtitle,
            "Command",
            Glyph::Window,
            "Run",
            Effect::System(SystemCommand::Desktop(action)),
            keywords,
        );
    }

    for placement in PLACEMENTS {
        let title = placement_title(placement);
        let id = format!("cmd:place.{}", title.replace(' ', "-").to_lowercase());
        push(
            &id,
            title,
            "",
            "Window",
            Glyph::Window,
            "Place",
            Effect::Place(placement),
            placement_keywords(placement),
        );
    }

    push(
        "cmd:settings",
        "Open Settings",
        "",
        "Command",
        Glyph::Settings,
        "Open",
        Effect::OpenSettings,
        &[
            "settings",
            "preferences",
            "options",
            "hotkey",
            "theme",
            "appearance",
        ],
    );
    push(
        "cmd:config",
        "Edit Config File",
        "Snippets, quicklinks, aliases and folders",
        "Command",
        Glyph::Settings,
        "Open",
        Effect::EditConfig,
        &["config", "configuration", "json", "edit config"],
    );
    push(
        "cmd:reload",
        "Reload",
        "Reload apps, scripts and search data",
        "Command",
        Glyph::Command,
        "Run",
        Effect::Reload,
        &["reload", "refresh", "rescan", "update", "restart launcher"],
    );
    push(
        "cmd:backup.export",
        "Export Settings…",
        "Save settings and history to a backup file",
        "Command",
        Glyph::Settings,
        "Run",
        Effect::ExportBackup,
        &["backup", "export", "settings"],
    );
    push(
        "cmd:backup.import",
        "Import Settings…",
        "Restore settings and history from a backup file",
        "Command",
        Glyph::Settings,
        "Run",
        Effect::ImportBackup,
        &["backup", "import", "restore", "settings"],
    );
    push(
        "cmd:reset-settings",
        "Reset Settings…",
        "Reset all settings to their defaults",
        "Command",
        Glyph::Settings,
        "Run",
        Effect::ResetSettings,
        &["reset", "defaults", "settings"],
    );
    push(
        "cmd:plugins-folder",
        "Open Plugins Folder",
        "Browse installed plugins",
        "Command",
        Glyph::Folder,
        "Open",
        Effect::OpenPluginsFolder,
        &["plugins", "extensions", "folder"],
    );
    push(
        "cmd:sync-now",
        "Sync Now",
        "Synchronize settings and history now",
        "Command",
        Glyph::Globe,
        "Run",
        Effect::SyncNow,
        &["sync", "synchronize", "now"],
    );
    push(
        "cmd:quit",
        "Quit SnapLauncher",
        "",
        "Command",
        Glyph::Quit,
        "Run",
        Effect::Quit,
        &["quit", "exit", "close", "quit snaplauncher"],
    );

    for &(title, suffix, keywords) in PAGES {
        let id = format!("cmd:settings.{suffix}");
        let mut all_keywords = keywords.to_vec();
        all_keywords.push("settings");
        push(
            &id,
            title,
            "",
            "Windows Setting",
            Glyph::Settings,
            "Open",
            Effect::Open(format!("ms-settings:{suffix}").into()),
            &all_keywords,
        );
    }
    items
}

const PLACEMENTS: [Placement; 15] = [
    Placement::LeftHalf,
    Placement::RightHalf,
    Placement::TopHalf,
    Placement::BottomHalf,
    Placement::TopLeft,
    Placement::TopRight,
    Placement::BottomLeft,
    Placement::BottomRight,
    Placement::LeftThird,
    Placement::CenterThird,
    Placement::RightThird,
    Placement::Maximize,
    Placement::Center,
    Placement::Restore,
    Placement::NextDisplay,
];

fn placement_title(placement: Placement) -> &'static str {
    match placement {
        Placement::LeftHalf => "Left Half",
        Placement::RightHalf => "Right Half",
        Placement::TopHalf => "Top Half",
        Placement::BottomHalf => "Bottom Half",
        Placement::TopLeft => "Top Left",
        Placement::TopRight => "Top Right",
        Placement::BottomLeft => "Bottom Left",
        Placement::BottomRight => "Bottom Right",
        Placement::LeftThird => "Left Third",
        Placement::CenterThird => "Center Third",
        Placement::RightThird => "Right Third",
        Placement::Maximize => "Maximize",
        Placement::Center => "Center",
        Placement::Restore => "Restore",
        Placement::NextDisplay => "Next Display",
    }
}

fn placement_keywords(placement: Placement) -> &'static [&'static str] {
    match placement {
        Placement::LeftHalf => &["window", "snap", "left", "half", "tile"],
        Placement::RightHalf => &["window", "snap", "right", "half", "tile"],
        Placement::TopHalf => &["window", "snap", "top", "half", "tile"],
        Placement::BottomHalf => &["window", "snap", "bottom", "half", "tile"],
        Placement::TopLeft => &["window", "snap", "top", "left", "corner", "tile"],
        Placement::TopRight => &["window", "snap", "top", "right", "corner", "tile"],
        Placement::BottomLeft => &["window", "snap", "bottom", "left", "corner", "tile"],
        Placement::BottomRight => &["window", "snap", "bottom", "right", "corner", "tile"],
        Placement::LeftThird => &["window", "snap", "left", "third", "tile"],
        Placement::CenterThird => &["window", "snap", "center", "third", "middle", "tile"],
        Placement::RightThird => &["window", "snap", "right", "third", "tile"],
        Placement::Maximize => &["window", "maximize", "full screen", "snap"],
        Placement::Center => &["window", "center", "middle", "snap"],
        Placement::Restore => &["window", "restore", "unmaximize", "snap"],
        Placement::NextDisplay => &["window", "monitor", "display", "screen", "move", "snap"],
    }
}

fn substitution_target(item: &Item) -> Option<(&str, bool)> {
    if item.kind != "Quicklink" {
        return None;
    }
    match &item.actions.first()?.effect {
        Effect::OpenUrl(target) => Some((target, true)),
        Effect::Open(target) => Some((target, false)),
        _ => None,
    }
}

fn quicklink_query<'a>(item: &Item, query: &'a str) -> Option<(&'a str, bool)> {
    let (target, is_url) = substitution_target(item)?;
    if !target.contains("{query}") {
        return None;
    }
    let prefix = query.get(..item.title.len())?;
    if !prefix.eq_ignore_ascii_case(&item.title) {
        return None;
    }
    let remainder = &query[item.title.len()..];
    if !remainder.is_empty() && !remainder.chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    Some((remainder.trim_start(), is_url))
}

fn match_score(query: &fuzzy::Query<'_>, item: &Item) -> Option<u32> {
    let mut best = query.score(&item.title);
    let translated = crate::i18n::tr(&item.title);
    if translated != item.title
        && let Some(score) = query.score(&translated)
    {
        best = Some(best.map_or(score, |current| current.max(score)));
    }
    // Even an exact keyword is discounted to 75% of its score.
    if best.is_some_and(|score| score >= fuzzy::EXACT * 3 / 4) {
        return best;
    }
    for keyword in &item.keywords {
        if let Some(score) = query.score(keyword) {
            let adjusted = score * 3 / 4;
            best = Some(best.map_or(adjusted, |current| current.max(adjusted)));
        }
    }
    best
}

fn alias_rank(title: &str, aliases: &[(usize, &str)], used: &mut [bool]) -> Option<usize> {
    for (slot, &(rank, alias_title)) in aliases.iter().enumerate() {
        if !used[slot] && title.eq_ignore_ascii_case(alias_title) {
            used[slot] = true;
            return Some(rank);
        }
    }
    None
}

fn is_url(target: &str) -> bool {
    ["http://", "https://", "ftp://", "file://", "mailto:"]
        .iter()
        .any(|prefix| {
            target
                .as_bytes()
                .get(..prefix.len())
                .is_some_and(|part| part.eq_ignore_ascii_case(prefix.as_bytes()))
        })
}

fn window_title<'a>(window: &'a OpenWindow, exe: &'a str) -> &'a str {
    if window.title.is_empty() {
        exe
    } else {
        &window.title
    }
}

fn window_item(window: &OpenWindow) -> Item {
    let exe = window.exe.to_string_lossy().into_owned();
    let mut actions = vec![
        Action {
            title: "Focus",
            effect: Effect::FocusWindow(window.hwnd),
        },
        Action {
            title: "Close",
            effect: Effect::CloseWindow(window.hwnd),
        },
        Action {
            title: "Minimize",
            effect: Effect::MinimizeWindow(window.hwnd),
        },
        Action {
            title: "Always on Top",
            effect: Effect::ToggleAlwaysOnTop(window.hwnd),
        },
        Action {
            title: "Full Screen",
            effect: Effect::ToggleFullScreen(window.hwnd),
        },
    ];
    let shared_process = window
        .exe
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name.eq_ignore_ascii_case("explorer.exe")
                || name.eq_ignore_ascii_case("ApplicationFrameHost.exe")
        });
    if !shared_process {
        actions.push(Action {
            title: "End Task",
            effect: Effect::EndTask(window.hwnd),
        });
    }
    Item {
        id: format!("win:{}", window.hwnd),
        title: window_title(window, &exe).to_owned(),
        subtitle: exe.clone(),
        kind: "Window",
        icon: Icon::Glyph(Glyph::Window),
        keywords: vec![exe],
        actions,
    }
}

fn window_match_score(query: &fuzzy::Query<'_>, window: &OpenWindow) -> Option<u32> {
    let title = if window.title.is_empty() {
        window.exe.to_string_lossy()
    } else {
        Cow::Borrowed(window.title.as_str())
    };
    match window.exe.to_str() {
        Some(exe) => score_window(query, &title, exe),
        None => query.score(&title),
    }
}

fn score_window(query: &fuzzy::Query<'_>, title: &str, exe: &str) -> Option<u32> {
    query
        .score(title)
        .max(query.score(exe).map(|score| score * 3 / 4))
}

fn update_item(release: &Release) -> Item {
    let version = format!(
        "{}.{}.{}",
        release.version[0], release.version[1], release.version[2]
    );
    let mut actions = vec![Action {
        title: "Open Download Page",
        effect: Effect::OpenUrl(release.url.clone()),
    }];
    if let Some(url) = &release.download_url
        && release.digest.is_some()
    {
        actions.push(Action {
            title: "Download and Install",
            effect: Effect::InstallUpdate {
                url: url.clone(),
                digest: release.digest.clone(),
            },
        });
    }
    let first_change = release
        .changelog
        .lines()
        .map(|line| line.trim().trim_start_matches(['-', '*', ' ']).trim())
        .find(|line| !line.is_empty());
    Item {
        id: format!("update:{version}"),
        title: format!("Update SnapLauncher to {version}"),
        subtitle: first_change
            .map(str::to_owned)
            .unwrap_or_else(|| release.url.clone()),
        kind: "Update",
        icon: Icon::Glyph(Glyph::Globe),
        keywords: Vec::new(),
        actions,
    }
}

fn answer_item(query: &str, answer: calc::Answer) -> Item {
    let text: Arc<str> = answer.copy.into();
    Item {
        id: format!("calc:{query}"),
        title: answer.display,
        subtitle: answer.expression,
        kind: "Calculator",
        icon: Icon::Glyph(Glyph::Calculator),
        keywords: Vec::new(),
        actions: vec![
            Action {
                title: "Copy",
                effect: Effect::Copy(text.clone()),
            },
            Action {
                title: "Paste",
                effect: Effect::Paste(text),
            },
        ],
    }
}

fn emoji_item(entry: &emoji::Entry) -> Item {
    let text: Arc<str> = Arc::from(entry.text);
    let subtitle = entry
        .shortcodes
        .iter()
        .map(|shortcode| format!(":{shortcode}:"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut actions = vec![
        Action {
            title: "Paste",
            effect: Effect::Paste(text.clone()),
        },
        Action {
            title: "Copy",
            effect: Effect::Copy(text),
        },
    ];
    for (label, tone) in &entry.tones {
        actions.push(Action {
            title: tone_action_title(label),
            effect: Effect::Paste(Arc::from(tone.as_str())),
        });
    }
    Item {
        id: entry.id.clone(),
        title: entry.name.to_owned(),
        subtitle,
        kind: "Emoji",
        icon: Icon::Text(Arc::from(entry.shown)),
        keywords: Vec::new(),
        actions,
    }
}

/// The label a skin-tone variant's action shows in the actions panel.
fn tone_action_title(label: &str) -> &'static str {
    match label {
        "Light" => "Paste Light",
        "Medium-Light" => "Paste Medium-Light",
        "Medium" => "Paste Medium",
        "Medium-Dark" => "Paste Medium-Dark",
        "Dark" => "Paste Dark",
        "Light and Medium-Light" => "Paste Light and Medium-Light",
        "Light and Medium" => "Paste Light and Medium",
        "Light and Medium-Dark" => "Paste Light and Medium-Dark",
        "Light and Dark" => "Paste Light and Dark",
        "Medium-Light and Light" => "Paste Medium-Light and Light",
        "Medium-Light and Medium" => "Paste Medium-Light and Medium",
        "Medium-Light and Medium-Dark" => "Paste Medium-Light and Medium-Dark",
        "Medium-Light and Dark" => "Paste Medium-Light and Dark",
        "Medium and Light" => "Paste Medium and Light",
        "Medium and Medium-Light" => "Paste Medium and Medium-Light",
        "Medium and Medium-Dark" => "Paste Medium and Medium-Dark",
        "Medium and Dark" => "Paste Medium and Dark",
        "Medium-Dark and Light" => "Paste Medium-Dark and Light",
        "Medium-Dark and Medium-Light" => "Paste Medium-Dark and Medium-Light",
        "Medium-Dark and Medium" => "Paste Medium-Dark and Medium",
        "Medium-Dark and Dark" => "Paste Medium-Dark and Dark",
        "Dark and Light" => "Paste Dark and Light",
        "Dark and Medium-Light" => "Paste Dark and Medium-Light",
        "Dark and Medium" => "Paste Dark and Medium",
        "Dark and Medium-Dark" => "Paste Dark and Medium-Dark",
        "Other" => "Paste Other",
        _ => "Paste",
    }
}

/// Format the age of a clipboard entry from two Unix timestamps in seconds.
pub fn relative_age(at: u64, now: u64) -> String {
    let seconds = now.saturating_sub(at);
    if seconds < 60 {
        "just now".to_owned()
    } else if seconds < 3600 {
        format!("{}m ago", seconds / 60)
    } else if seconds < 86_400 {
        format!("{}h ago", seconds / 3600)
    } else if seconds < 30 * 86_400 {
        format!("{}d ago", seconds / 86_400)
    } else if seconds < 365 * 86_400 {
        format!("{}mo ago", seconds / (30 * 86_400))
    } else {
        format!("{}y ago", seconds / (365 * 86_400))
    }
}

fn clip_item(clip: &Clip, now: u64) -> Item {
    let age = relative_age(clip.at, now);
    if let Some(image) = clip.image() {
        let file: Arc<str> = Arc::from(image.file.as_str());
        return Item {
            id: format!("clip:{}", clip.id),
            title: "Image".to_owned(),
            subtitle: format!("{age} · {} × {}", image.width, image.height),
            kind: "Clipboard",
            icon: Icon::Glyph(Glyph::Image),
            keywords: Vec::new(),
            actions: vec![
                Action {
                    title: "Paste",
                    effect: Effect::PasteImage(file.clone()),
                },
                Action {
                    title: "Copy",
                    effect: Effect::CopyImage(file),
                },
                Action {
                    title: if clip.pinned { "Unpin" } else { "Pin" },
                    effect: Effect::TogglePinClip(clip.id),
                },
                Action {
                    title: "Delete",
                    effect: Effect::DeleteClip(clip.id),
                },
                Action {
                    title: "Clear History",
                    effect: Effect::ClearClips,
                },
            ],
        };
    }
    if let Some(files) = clip.files() {
        let paths: Arc<[PathBuf]> = Arc::from(files.paths.clone());
        let count = files.paths.len();
        let title = if count == 1 {
            files.paths[0]
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "1 file".to_owned())
        } else {
            format!("{count} files")
        };
        let count_label = if count == 1 {
            "1 file".to_owned()
        } else {
            format!("{count} files")
        };
        let keywords = files
            .paths
            .iter()
            .filter_map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .collect();
        return Item {
            id: format!("clip:{}", clip.id),
            title,
            subtitle: format!("{age} · {count_label}"),
            kind: "Clipboard",
            icon: Icon::Glyph(Glyph::File),
            keywords,
            actions: vec![
                Action {
                    title: "Paste",
                    effect: Effect::PasteFiles(paths.clone()),
                },
                Action {
                    title: "Copy",
                    effect: Effect::CopyPaths(paths),
                },
                Action {
                    title: if clip.pinned { "Unpin" } else { "Pin" },
                    effect: Effect::TogglePinClip(clip.id),
                },
                Action {
                    title: "Delete",
                    effect: Effect::DeleteClip(clip.id),
                },
                Action {
                    title: "Clear History",
                    effect: Effect::ClearClips,
                },
            ],
        };
    }
    let title = clip.title().to_owned();
    let chars = clip.char_count();
    let unit = if chars == 1 { "char" } else { "chars" };
    let mut actions = vec![
        Action {
            title: "Paste",
            effect: Effect::Paste(clip.text().clone()),
        },
        Action {
            title: "Copy",
            effect: Effect::Copy(clip.text().clone()),
        },
        Action {
            title: "Edit",
            effect: Effect::EditClip(clip.id),
        },
        Action {
            title: if clip.pinned { "Unpin" } else { "Pin" },
            effect: Effect::TogglePinClip(clip.id),
        },
        Action {
            title: "Delete",
            effect: Effect::DeleteClip(clip.id),
        },
        Action {
            title: "Clear History",
            effect: Effect::ClearClips,
        },
    ];
    actions.extend(clip_transform_actions(clip.text()));
    Item {
        id: format!("clip:{}", clip.id),
        title,
        subtitle: format!("{age} · {chars} {unit}"),
        kind: "Clipboard",
        icon: Icon::Glyph(Glyph::Clipboard),
        keywords: Vec::new(),
        actions,
    }
}

/// Ready-made transformations offered on a clipboard text entry.
const CLIP_TRANSFORMS: [(&str, &str, Transform); 5] = [
    ("Copy Uppercase", "Paste Uppercase", Transform::Upper),
    ("Copy Lowercase", "Paste Lowercase", Transform::Lower),
    ("Copy Trimmed", "Paste Trimmed", Transform::Trim),
    ("Copy Base64", "Paste Base64", Transform::Base64Encode),
    ("Copy SHA-256", "Paste SHA-256", Transform::Sha256),
];

fn clip_transform_actions(text: &str) -> Vec<Action> {
    let mut actions = Vec::with_capacity(CLIP_TRANSFORMS.len() * 2);
    for (copy_title, paste_title, transform) in CLIP_TRANSFORMS {
        let Ok(transformed) = transforms::apply(transform, text) else {
            continue;
        };
        let transformed: Arc<str> = Arc::from(transformed.as_str());
        actions.push(Action {
            title: copy_title,
            effect: Effect::Copy(transformed.clone()),
        });
        actions.push(Action {
            title: paste_title,
            effect: Effect::Paste(transformed),
        });
    }
    actions
}

/// Builds the result row for one indexed path, with its stable ID and actions.
pub fn file_row(path: &Path) -> Item {
    file_item(path)
}

fn file_item(path: &Path) -> Item {
    let display = path.to_string_lossy();
    let trimmed = display.trim_end_matches(['/', '\\']);
    let (directory, name) = match trimmed.rfind(['/', '\\']) {
        Some(position) => (&trimmed[..position], &trimmed[position + 1..]),
        None => ("", trimmed),
    };
    let title = if name.is_empty() {
        trimmed.to_owned()
    } else {
        name.to_owned()
    };
    let subtitle = directory.trim_end_matches(['/', '\\']).to_owned();
    let display: Arc<str> = display.into();
    let paths: Arc<[PathBuf]> = Arc::from(vec![path.to_path_buf()]);
    Item {
        id: format!("file:{display}"),
        title,
        subtitle,
        kind: "File",
        icon: Icon::Shell(display.clone()),
        // File queries score the indexed path before building the row.
        keywords: Vec::new(),
        actions: vec![
            Action {
                title: "Open",
                effect: Effect::Open(display.clone()),
            },
            Action {
                title: "Reveal",
                effect: Effect::Reveal(path.to_path_buf()),
            },
            Action {
                title: "Copy Path",
                effect: Effect::Copy(display.clone()),
            },
            Action {
                title: "Run as Administrator",
                effect: Effect::OpenAsAdmin(display),
            },
            Action {
                title: "Open With",
                effect: Effect::OpenWith(path.to_path_buf()),
            },
            Action {
                title: "Copy to Folder…",
                effect: Effect::CopyPathsTo(paths.clone()),
            },
            Action {
                title: "Move to Folder…",
                effect: Effect::MovePathsTo(paths.clone()),
            },
            Action {
                title: "Compress to ZIP",
                effect: Effect::CompressPaths(paths),
            },
            Action {
                title: "Delete",
                effect: Effect::RecyclePath(path.to_path_buf()),
            },
        ],
    }
}

/// the last path component of `full`, without trailing separators.
fn path_name(full: &str) -> &str {
    let trimmed = full.trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(position) => &trimmed[position + 1..],
        None => trimmed,
    }
}

fn process_item(process: &ProcessEntry) -> Item {
    let pid = process.pid.to_string();
    let subtitle = if process.title.is_empty() {
        format!("{} MB", process.memory_mb)
    } else {
        format!("{} · {} MB", process.title, process.memory_mb)
    };
    let mut keywords = Vec::with_capacity(2);
    if !process.title.is_empty() {
        keywords.push(process.title.clone());
    }
    keywords.push(pid.clone());
    Item {
        id: format!("process:{}", process.pid),
        title: process.name.clone(),
        subtitle,
        kind: "Process",
        icon: Icon::Glyph(Glyph::Process),
        keywords,
        actions: vec![
            Action {
                title: "End Process",
                effect: Effect::EndProcess(process.pid),
            },
            Action {
                title: "Copy PID",
                effect: Effect::Copy(pid.into()),
            },
        ],
    }
}

fn calc_history_item(entry: &CalcEntry) -> Item {
    let copy: Arc<str> = Arc::from(entry.copy.as_str());
    Item {
        id: format!("calc-history:{}:{}", entry.at, entry.copy),
        title: entry.display.clone(),
        subtitle: entry.expression.clone(),
        kind: "Calculator",
        icon: Icon::Glyph(Glyph::History),
        keywords: Vec::new(),
        actions: vec![
            Action {
                title: "Copy",
                effect: Effect::Copy(copy.clone()),
            },
            Action {
                title: "Paste",
                effect: Effect::Paste(copy),
            },
        ],
    }
}

fn snippet_id(snippet: &crate::config::Snippet) -> String {
    format!("snippet:{}|{}", snippet.name, snippet.text)
}

fn snippet_item(snippet: &crate::config::Snippet) -> Item {
    let first_line = snippet
        .text
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    let subtitle: String = first_line.chars().take(100).collect();
    let text: Arc<str> = Arc::from(snippet.text.as_str());
    Item {
        id: snippet_id(snippet),
        title: snippet.name.clone(),
        subtitle,
        kind: "Snippet",
        icon: Icon::Glyph(Glyph::Snippet),
        keywords: Vec::new(),
        actions: vec![
            Action {
                title: "Paste",
                effect: Effect::Paste(text.clone()),
            },
            Action {
                title: "Copy",
                effect: Effect::Copy(text),
            },
        ],
    }
}

fn snippet_match_score(query: &fuzzy::Query<'_>, snippet: &crate::config::Snippet) -> Option<u32> {
    let mut best = query.score(&snippet.name);
    if best.is_none() && query.contains(&snippet.text) {
        best = Some(fuzzy::SUBSTRING / 4);
    }
    best
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Alias, Quicklink, Snippet};
    use std::time::Instant;

    fn app(name: &str, target: &str) -> App {
        App {
            name: name.to_owned(),
            target: target.to_owned(),
            path: None,
        }
    }

    fn section<'a>(sections: &'a [Section], title: &str) -> &'a Section {
        sections
            .iter()
            .find(|section| section.title == title)
            .unwrap_or_else(|| {
                panic!(
                    "missing section {title:?}; got {:?}",
                    sections.iter().map(|s| &s.title).collect::<Vec<_>>()
                )
            })
    }

    fn item<'a>(items: &'a [Arc<Item>], title: &str) -> &'a Item {
        items
            .iter()
            .find(|item| item.title == title)
            .unwrap_or_else(|| {
                panic!(
                    "missing item {title:?}; got {:?}",
                    items.iter().map(|i| &i.title).collect::<Vec<_>>()
                )
            })
    }

    #[test]
    fn root_sections_and_builtin_rows() {
        let mut sources = Sources {
            apps: vec![
                App {
                    name: "Editor".to_owned(),
                    target: "shell:AppsFolder\\Editor".to_owned(),
                    path: Some(PathBuf::from("C:\\Apps\\editor.exe")),
                },
                app("Packaged", "shell:AppsFolder\\Packaged"),
            ],
            scripts: vec![Script {
                path: PathBuf::from("C:\\Scripts\\hello.ps1"),
                title: "Hello Script".to_owned(),
                description: "Greets".to_owned(),
                ..Script::default()
            }],
            ..Sources::default()
        };
        sources.config.quicklinks = vec![Quicklink {
            name: "Docs".to_owned(),
            target: "https://example.com/?q={query}".to_owned(),
        }];
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "", 0);
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, "Commands");
        let items = &sections[0].items;
        let mut ids = HashSet::new();
        assert!(items.iter().all(|item| ids.insert(item.id.clone())));

        let editor = item(items, "Editor");
        assert_eq!(
            editor
                .actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec![
                "Open",
                "Run as Administrator",
                "Show in Explorer",
                "Copy Path"
            ]
        );
        assert_eq!(
            editor.actions[0].effect,
            Effect::Open("shell:AppsFolder\\Editor".into())
        );
        assert_eq!(
            editor.actions[1].effect,
            Effect::OpenAsAdmin("C:\\Apps\\editor.exe".into())
        );
        assert_eq!(
            editor.actions[2].effect,
            Effect::Reveal(PathBuf::from("C:\\Apps\\editor.exe"))
        );
        assert_eq!(
            editor.actions[3].effect,
            Effect::Copy("C:\\Apps\\editor.exe".into())
        );
        let packaged = item(items, "Packaged");
        assert_eq!(packaged.actions.len(), 1);
        assert_eq!(
            packaged.actions[0].effect,
            Effect::Open("shell:AppsFolder\\Packaged".into())
        );

        let script = item(items, "Hello Script");
        assert_eq!(
            script.actions[0].effect,
            Effect::RunScript(PathBuf::from("C:\\Scripts\\hello.ps1"))
        );
        assert_eq!(
            script.actions[1].effect,
            Effect::Reveal(PathBuf::from("C:\\Scripts\\hello.ps1"))
        );

        assert_eq!(
            item(items, "Clipboard History").actions[0].effect,
            Effect::Push(View::Clipboard)
        );
        assert_eq!(
            item(items, "Search Files").actions[0].effect,
            Effect::Push(View::Files)
        );
        assert_eq!(
            item(items, "Switch Windows").actions[0].effect,
            Effect::Push(View::Windows)
        );
        assert_eq!(
            item(items, "Search Snippets").actions[0].effect,
            Effect::Push(View::Snippets)
        );
        let restart = item(items, "Restart");
        assert!(restart.keywords.iter().any(|keyword| keyword == "reboot"));
        assert_eq!(
            restart.actions[0].effect,
            Effect::System(SystemCommand::Restart)
        );
        for command in [
            SystemCommand::Lock,
            SystemCommand::Sleep,
            SystemCommand::Restart,
            SystemCommand::ShutDown,
            SystemCommand::SignOut,
            SystemCommand::EmptyRecycleBin,
            SystemCommand::VolumeUp,
            SystemCommand::VolumeDown,
            SystemCommand::ToggleMute,
        ] {
            assert!(
                items
                    .iter()
                    .any(|item| item.actions[0].effect == Effect::System(command))
            );
        }
        assert_eq!(
            items.iter().filter(|item| item.kind == "Window").count(),
            15
        );
        let left = item(items, "Left Half");
        assert_eq!(left.kind, "Window");
        assert_eq!(left.actions[0].effect, Effect::Place(Placement::LeftHalf));
        assert_eq!(
            item(items, "Open Settings").actions[0].effect,
            Effect::OpenSettings
        );
        assert_eq!(
            item(items, "Edit Config File").actions[0].effect,
            Effect::EditConfig
        );
        assert_eq!(item(items, "Reload").actions[0].effect, Effect::Reload);
        assert_eq!(
            item(items, "Quit SnapLauncher").actions[0].effect,
            Effect::Quit
        );
    }

    #[test]
    fn alias_is_first_even_without_fuzzy_match() {
        let mut sources = Sources {
            apps: vec![app("Alpha", "alpha.exe"), app("Zzz", "zzz.exe")],
            ..Sources::default()
        };
        sources.config.aliases = vec![Alias {
            alias: "zz".to_owned(),
            title: "Alpha".to_owned(),
        }];
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "zz", 100);
        let results = section(&sections, "Results");
        assert_eq!(results.items[0].title, "Alpha");
        assert!(results.items.iter().any(|item| item.title == "Zzz"));
    }

    #[test]
    fn ties_at_both_cutoffs_keep_source_order_and_old_rows_survive_rebuild() {
        let mut sources = Sources {
            apps: (0..100)
                .map(|i| app("Design", &format!("tool{i}")))
                .collect(),
            ..Sources::default()
        };
        for i in 0..100 {
            sources.frecency.record(&format!("app:tool{i}"), 10);
        }
        let mut engine = Engine::new(sources);
        let empty = engine.search(View::Root, "", 10);
        let typed = engine.search(View::Root, "Design", 10);
        engine.sources.apps.clear();
        engine.rebuild();
        for (rows, heading, limit) in [
            (&empty, "Suggestions", MAX_SUGGESTIONS),
            (&typed, "Results", MAX_RESULTS),
        ] {
            let ids = section(rows, heading)
                .items
                .iter()
                .map(|item| item.id.as_str());
            assert!(ids.eq((0..limit).map(|i| format!("app:tool{i}"))));
        }
    }

    #[test]
    fn frecency_lifts_a_tie_and_fills_suggestions() {
        let mut sources = Sources {
            apps: vec![app("Tie", "tie-a.exe"), app("Tie", "tie-b.exe")],
            ..Sources::default()
        };
        let now = 1_000_000;
        sources.frecency.record("app:tie-b.exe", now);
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "tie", now);
        let results = section(&sections, "Results");
        let ids = results
            .items
            .iter()
            .filter(|item| item.title == "Tie")
            .map(|item| item.id.as_str());
        assert!(ids.eq(["app:tie-b.exe", "app:tie-a.exe"]));

        let sections = engine.search(View::Root, "", now);
        assert_eq!(sections[0].title, "Suggestions");
        assert_eq!(sections[0].items[0].id, "app:tie-b.exe");
        assert_eq!(sections[1].title, "Commands");
        assert!(
            sections[1]
                .items
                .iter()
                .all(|item| item.id != "app:tie-b.exe")
        );
    }

    #[test]
    fn window_rows_ignore_frecency() {
        let mut sources = Sources {
            windows: vec![
                OpenWindow {
                    hwnd: 1,
                    title: "Same".to_owned(),
                    exe: PathBuf::from("C:\\one.exe"),
                },
                OpenWindow {
                    hwnd: 2,
                    title: "Same".to_owned(),
                    exe: PathBuf::from("C:\\two.exe"),
                },
            ],
            ..Sources::default()
        };
        let now = 5_000;
        sources.frecency.record("win:2", now);
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "same", now);
        let results = section(&sections, "Results");
        assert_eq!(results.items[0].id, "win:1");
        assert_eq!(results.items[1].id, "win:2");
        let sections = engine.search(View::Windows, "same", now);
        assert_eq!(section(&sections, "Windows").items[0].id, "win:1");
    }

    #[test]
    fn quicklinks_substitute_url_and_path_queries() {
        let mut sources = Sources::default();
        sources.config.quicklinks = vec![
            Quicklink {
                name: "Docs".to_owned(),
                target: "https://example.com/?q={query}".to_owned(),
            },
            Quicklink {
                name: "Work".to_owned(),
                target: "C:\\Work\\{query}\\project".to_owned(),
            },
        ];
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "Docs rust lang", 0);
        let results = section(&sections, "Results");
        let docs = item(&results.items, "Docs");
        assert_eq!(
            docs.actions[0].effect,
            Effect::OpenUrl("https://example.com/?q=rust%20lang".to_owned())
        );

        let sections = engine.search(View::Root, "Work my folder", 0);
        let results = section(&sections, "Results");
        let work = item(&results.items, "Work");
        assert_eq!(
            work.actions[0].effect,
            Effect::Open("C:\\Work\\my folder\\project".into())
        );
    }

    #[test]
    fn typed_search_has_calculator_results_and_web_searches() {
        let engine = Engine::new(Sources::default());
        let sections = engine.search(View::Root, "2+2", 0);
        let calc = section(&sections, "Calculator");
        assert_eq!(calc.items[0].title, "4");
        assert_eq!(calc.items[0].actions[0].effect, Effect::Copy("4".into()));
        assert_eq!(calc.items[0].actions[1].effect, Effect::Paste("4".into()));

        let sections = engine.search(View::Root, "rust", 0);
        let use_with = section(&sections, "Use \"rust\" with");
        let google = item(&use_with.items, "Google");
        assert!(matches!(&google.actions[0].effect, Effect::OpenUrl(url) if url.contains("rust")));
        let files = item(&use_with.items, "Search Files");
        assert_eq!(files.actions[0].effect, Effect::Push(View::Files));
    }

    #[test]
    fn other_views_produce_rows_and_clipboard_actions() {
        let mut sources = Sources::default();
        assert!(sources.history.push("first line\nsecond line", 100, 200));
        let id = sources.history.iter().next().unwrap().id;
        sources.history.toggle_pin(id);
        sources.config.snippets = vec![Snippet {
            name: "Date".to_owned(),
            text: "Today {date}".to_owned(),
        }];
        sources.windows = vec![OpenWindow {
            hwnd: 42,
            title: "Terminal".to_owned(),
            exe: PathBuf::from("C:\\Windows\\Terminal.exe"),
        }];
        sources.files = (0..250)
            .map(|index| PathBuf::from(format!("C:\\files\\file_{index:03}.txt")))
            .collect();
        let engine = Engine::new(sources);

        let sections = engine.search(View::Clipboard, "", 160);
        let clip = &section(&sections, "Clipboard History").items[0];
        assert_eq!(clip.title, "first line");
        assert!(clip.subtitle.contains("1m ago"), "{}", clip.subtitle);
        assert!(clip.subtitle.contains("22 chars"), "{}", clip.subtitle);
        assert_eq!(
            clip.actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec![
                "Paste",
                "Copy",
                "Edit",
                "Unpin",
                "Delete",
                "Clear History",
                "Copy Uppercase",
                "Paste Uppercase",
                "Copy Lowercase",
                "Paste Lowercase",
                "Copy Trimmed",
                "Paste Trimmed",
                "Copy Base64",
                "Paste Base64",
                "Copy SHA-256",
                "Paste SHA-256",
            ]
        );
        assert_eq!(
            clip.actions[0].effect,
            Effect::Paste("first line\nsecond line".into())
        );
        assert_eq!(
            clip.actions[1].effect,
            Effect::Copy("first line\nsecond line".into())
        );
        assert_eq!(clip.actions[2].effect, Effect::EditClip(id));
        assert_eq!(clip.actions[3].effect, Effect::TogglePinClip(id));
        assert_eq!(clip.actions[4].effect, Effect::DeleteClip(id));
        assert_eq!(clip.actions[5].effect, Effect::ClearClips);
        assert_eq!(
            clip.actions[6].effect,
            Effect::Copy("FIRST LINE\nSECOND LINE".into())
        );
        assert_eq!(
            clip.actions[7].effect,
            Effect::Paste("FIRST LINE\nSECOND LINE".into())
        );

        let sections = engine.search(View::Snippets, "", 0);
        let snippet = &section(&sections, "Snippets").items[0];
        assert_eq!(
            snippet.actions[0].effect,
            Effect::Paste("Today {date}".into())
        );
        assert_eq!(
            snippet.actions[1].effect,
            Effect::Copy("Today {date}".into())
        );

        let sections = engine.search(View::Windows, "terminal", 0);
        let window = &section(&sections, "Windows").items[0];
        assert_eq!(window.id, "win:42");
        assert_eq!(window.actions[0].effect, Effect::FocusWindow(42));
        assert_eq!(window.actions[1].effect, Effect::CloseWindow(42));

        let sections = engine.search(View::Files, "", 0);
        let files = &section(&sections, "Files").items;
        assert_eq!(files.len(), 200);
        assert_eq!(files[0].title, "file_000.txt");
        assert_eq!(files[0].icon, Icon::Shell("C:\\files\\file_000.txt".into()));
        assert_eq!(
            files[0]
                .actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec![
                "Open",
                "Reveal",
                "Copy Path",
                "Run as Administrator",
                "Open With",
                "Copy to Folder…",
                "Move to Folder…",
                "Compress to ZIP",
                "Delete",
            ]
        );
        let sections = engine.search(View::Files, "file_249", 0);
        assert_eq!(section(&sections, "Files").items[0].title, "file_249.txt");
        assert!(
            engine
                .search(View::Files, "no-such-file-zzzz", 0)
                .is_empty()
        );
    }

    #[test]
    fn image_clip_shows_size_and_uses_image_effects() {
        let mut sources = Sources::default();
        assert!(sources.history.push_image(
            crate::clipboard::ClipImage {
                file: "0123456789abcdef.png".to_owned(),
                width: 1920,
                height: 1080,
                bytes: 42,
            },
            180,
            200,
        ));
        let id = sources.history.iter().next().unwrap().id;
        let engine = Engine::new(sources);
        let sections = engine.search(View::Clipboard, "", 300);
        let clip = &section(&sections, "Clipboard History").items[0];
        assert_eq!(clip.title, "Image");
        assert_eq!(clip.subtitle, "2m ago · 1920 × 1080");
        assert_eq!(clip.icon, Icon::Glyph(Glyph::Image));
        assert_eq!(
            clip.actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec!["Paste", "Copy", "Pin", "Delete", "Clear History"]
        );
        assert_eq!(
            clip.actions[0].effect,
            Effect::PasteImage("0123456789abcdef.png".into())
        );
        assert_eq!(
            clip.actions[1].effect,
            Effect::CopyImage("0123456789abcdef.png".into())
        );
        assert_eq!(clip.actions[2].effect, Effect::TogglePinClip(id));
        assert_eq!(clip.actions[3].effect, Effect::DeleteClip(id));
        assert_eq!(clip.actions[4].effect, Effect::ClearClips);
    }

    #[test]
    fn files_and_snippets_use_frecency() {
        let mut sources = Sources {
            files: vec![
                PathBuf::from("/a/report.txt"),
                PathBuf::from("/b/report.txt"),
            ],
            ..Sources::default()
        };
        sources.config.snippets = vec![
            Snippet {
                name: "Sig".to_owned(),
                text: "one".to_owned(),
            },
            Snippet {
                name: "Sig".to_owned(),
                text: "two".to_owned(),
            },
        ];
        let now = 10_000;
        sources.frecency.record("file:/b/report.txt", now);
        sources.frecency.record("snippet:Sig|two", now);
        let engine = Engine::new(sources);
        let sections = engine.search(View::Files, "report", now);
        let files = &section(&sections, "Files").items;
        assert_eq!(files[0].id, "file:/b/report.txt");
        let sections = engine.search(View::Snippets, "sig", now);
        let snippets = &section(&sections, "Snippets").items;
        assert_eq!(snippets[0].actions[0].effect, Effect::Paste("two".into()));
    }

    #[test]
    fn incremental_file_search_preserves_hidden_matches_and_recovers_after_cancellation() {
        let mut files: Vec<_> = (0..500)
            .map(|i| PathBuf::from(format!("/résumé/report_{i}.txt")))
            .collect();
        files.push("/other/receipt.txt".into());
        let engine = Engine::new(Sources {
            files: files.clone(),
            ..Sources::default()
        });
        let mut search = FileSearch::new(files);
        let usage = &engine.sources.frecency;
        for query in [
            "re",
            "report_499",
            "rep",
            "résumé",
            "résumé/re",
            "",
            "xyz",
            "xyz1",
            "re",
        ] {
            let actual = search.search(query, usage, 0, || false).unwrap();
            assert_eq!(actual, engine.search(View::Files, query, 0), "{query}");
        }
        let calls = std::cell::Cell::new(0);
        assert!(
            search
                .search("report", usage, 0, || {
                    calls.set(calls.get() + 1);
                    calls.get() > 2
                })
                .is_none()
        );
        let result = search.search("receipt", usage, 0, || false).unwrap();
        assert_eq!(section(&result, "Files").items[0].title, "receipt.txt");
    }

    #[test]
    fn file_index_gives_back_each_path_as_it_came() {
        let paths = [
            r"C:\Café\one.txt",
            r"C:\Café\two",
            r"C:\",
            "/",
            "",
            "plain",
            "demo/dir//",
            r"C:\Café\three",
        ]
        .map(PathBuf::from);
        let index = FileIndex::new(paths.to_vec());
        assert!((0..index.files.len()).map(|i| index.path(i)).eq(paths));
    }

    #[test]
    fn sibling_matches_preserve_separator_queries_and_prefer_filenames() {
        let mut search = FileSearch::new(
            [
                r"C:\Café\one",
                r"C:\Café\two",
                r"C:\Other\three",
                r"C:\Other\cafe.txt",
                "demo/dir/",
            ]
            .map(PathBuf::from)
            .into(),
        );
        for (query, expected) in [
            ("cafe", &["cafe.txt", "one", "two"][..]),
            (r"cafe\t", &["two"][..]),
            (r"other\th", &["three"][..]),
            ("dir/", &["dir"][..]),
        ] {
            let result = search
                .search(query, &Frecency::default(), 0, || false)
                .unwrap();
            let titles = section(&result, "Files")
                .items
                .iter()
                .map(|row| row.title.as_str());
            assert!(titles.eq(expected.iter().copied()), "{query}");
        }
    }

    #[test]
    fn visible_file_actions_follow_reranking_and_released_rows_can_be_rebuilt() {
        let mut search = FileSearch::new(vec!["one/report.txt".into(), "two/report.txt".into()]);
        let mut history = Frecency::default();
        let old = search.search("rep", &history, 0, || false).unwrap();
        history.record("file:two/report.txt", 1);
        let new = search.search("repo", &history, 1, || false).unwrap();
        assert_eq!(
            old[0].items[0].actions[0].effect,
            Effect::Open("one/report.txt".into())
        );
        assert_eq!(
            new[0].items[0].actions[0].effect,
            Effect::Open("two/report.txt".into())
        );
        drop((old, new));
        let again = search.search("report", &history, 2, || false).unwrap();
        assert_eq!(
            again[0].items[1].actions[0].effect,
            Effect::Open("one/report.txt".into())
        );
    }

    #[test]
    fn late_exact_file_match_displaces_only_the_last_tied_result() {
        let mut files: Vec<_> = (0..MAX_VIEW_ROWS)
            .map(|i| PathBuf::from(format!("/{i}/report.txt")))
            .collect();
        files.push(PathBuf::from("/best/report"));
        let engine = Engine::new(Sources {
            files,
            ..Sources::default()
        });

        let sections = engine.search(View::Files, "report", 0);
        let ids = section(&sections, "Files")
            .items
            .iter()
            .map(|item| item.id.as_str());
        let expected = std::iter::once("file:/best/report".to_owned())
            .chain((0..MAX_VIEW_ROWS - 1).map(|i| format!("file:/{i}/report.txt")));
        assert!(ids.eq(expected));
    }

    #[test]
    fn alias_matches_executable_when_a_window_has_no_caption() {
        let mut sources = Sources::default();
        sources.config.aliases.push(Alias {
            alias: "launch".into(),
            title: "editor.exe".into(),
        });
        sources.windows.push(OpenWindow {
            hwnd: 9,
            title: String::new(),
            exe: "Editor.exe".into(),
        });
        let sections = Engine::new(sources).search(View::Root, "launch", 0);
        assert_eq!(section(&sections, "Results").items[0].id, "win:9");
    }

    #[test]
    #[ignore = "timing a 100,000-file search"]
    fn hundred_thousand_file_search_timing() {
        let files = (0..100_000)
            .map(|index| {
                PathBuf::from(format!(
                    "C:\\Users\\Test\\Documents\\project_{index}\\report_{index}.txt"
                ))
            })
            .collect();
        let engine = Engine::new(Sources {
            files,
            ..Sources::default()
        });
        let started = Instant::now();
        let sections = engine.search(View::Files, "report_99999", 0);
        let elapsed = started.elapsed();
        eprintln!("100,000-file search: {elapsed:?}");
        let files = &section(&sections, "Files").items;
        assert!(!files.is_empty());
        assert!(files.len() <= 200);
        assert_eq!(files[0].title, "report_99999.txt");
    }

    #[test]
    fn windows_settings_pages_are_searchable_but_hidden_from_the_empty_root() {
        let engine = Engine::new(Sources::default());
        let sections = engine.search(View::Root, "bluetooth", 0);
        let results = section(&sections, "Results");
        let bluetooth = results
            .items
            .iter()
            .find(|item| item.id == "cmd:settings.bluetooth")
            .expect("bluetooth settings page");
        assert_eq!(bluetooth.title, "Bluetooth");
        assert_eq!(bluetooth.kind, "Windows Setting");
        assert_eq!(
            bluetooth.actions[0].effect,
            Effect::Open("ms-settings:bluetooth".into())
        );
        assert!(
            bluetooth
                .keywords
                .iter()
                .any(|keyword| keyword == "settings")
        );

        let empty = engine.search(View::Root, "", 0);
        assert!(
            empty
                .iter()
                .flat_map(|section| &section.items)
                .all(|item| item.kind != "Windows Setting")
        );
    }

    #[test]
    fn emoji_search_finds_party_popper_by_shortcode() {
        let engine = Engine::new(Sources::default());
        let sections = engine.search(View::Emoji, "tada", 0);
        assert_eq!(sections[0].title, "Emoji & Symbols");
        let first = &sections[0].items[0];
        assert_eq!(first.title, "party popper");
        assert_eq!(first.id, "emoji:🎉");
        assert_eq!(first.kind, "Emoji");
        assert_eq!(first.actions[0].effect, Effect::Paste("🎉".into()));
        assert_eq!(first.actions[1].effect, Effect::Copy("🎉".into()));
    }

    #[test]
    fn currency_answers_only_when_enabled_and_rates_are_known() {
        let rates =
            crate::currency::Rates::parse(br#"{"date":"2026-12-30","rates":{"INR":93.68}}"#, 10)
                .unwrap();
        let sources = Sources {
            rates: Some(rates.clone()),
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "50 usd to inr", 0);
        let answer = section(&sections, "Calculator");
        assert_eq!(answer.items[0].title, "4,684.00 INR");

        let mut off = Sources::default();
        off.config.online.currency = false;
        off.rates = Some(rates);
        let engine = Engine::new(off);
        let sections = engine.search(View::Root, "50 usd to inr", 0);
        assert!(sections.iter().all(|section| section.title != "Calculator"));

        let mut no_rates = Sources::default();
        no_rates.config.online.currency = true;
        let engine = Engine::new(no_rates);
        let sections = engine.search(View::Root, "50 usd to inr", 0);
        assert!(sections.iter().all(|section| section.title != "Calculator"));
    }

    #[test]
    fn update_row_follows_the_known_release_and_the_toggle() {
        let release = Release {
            version: [0, 4, 1],
            prerelease: None,
            url: "https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1".to_owned(),
            download_url: None,
            digest: None,
            size: 0,
            changelog: "- Faster openings\n- New installer".to_owned(),
        };
        let sources = Sources {
            update: Some(release),
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "", 0);
        let update = section(&sections, "Update");
        let row = &update.items[0];
        assert_eq!(row.id, "update:0.4.1");
        assert_eq!(row.title, "Update SnapLauncher to 0.4.1");
        assert_eq!(row.subtitle, "Faster openings");
        assert_eq!(row.actions[0].title, "Open Download Page");
        assert_eq!(
            row.actions[0].effect,
            Effect::OpenUrl("https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1".into())
        );

        let mut off = Sources::default();
        off.config.online.updates = false;
        off.update = Some(Release {
            version: [0, 4, 1],
            prerelease: None,
            url: "https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1".to_owned(),
            download_url: None,
            digest: None,
            size: 0,
            changelog: String::new(),
        });
        let engine = Engine::new(off);
        let sections = engine.search(View::Root, "", 0);
        assert!(sections.iter().all(|section| section.title != "Update"));
    }

    #[test]
    fn pinned_section_resolves_items_and_hides_them_elsewhere() {
        let mut sources = Sources {
            apps: vec![app("Pinned App", "pin.exe"), app("Other", "other.exe")],
            files: vec![PathBuf::from("C:\\Files\\note.txt")],
            ..Sources::default()
        };
        sources.config.snippets = vec![Snippet {
            name: "Sig".to_owned(),
            text: "hello".to_owned(),
        }];
        sources.config.pinned = vec![
            "app:pin.exe".to_owned(),
            "file:C:\\Files\\note.txt".to_owned(),
            "snippet:Sig|hello".to_owned(),
            "app:missing".to_owned(),
            "file:C:\\Files\\missing.txt".to_owned(),
            "snippet:Nope|missing".to_owned(),
            "app:pin.exe".to_owned(),
        ];
        let now = 100;
        sources.frecency.record("app:pin.exe", now);
        sources.frecency.record("app:other.exe", now);
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "", now);
        assert_eq!(sections[0].title, "Pinned");
        let ids: Vec<&str> = section(&sections, "Pinned")
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "app:pin.exe",
                "file:C:\\Files\\note.txt",
                "snippet:Sig|hello"
            ]
        );
        let suggestions = section(&sections, "Suggestions");
        assert_eq!(suggestions.items.len(), 1);
        assert_eq!(suggestions.items[0].id, "app:other.exe");
        let commands = section(&sections, "Commands");
        assert!(
            commands
                .items
                .iter()
                .all(|item| item.id != "app:pin.exe" && item.id != "app:other.exe")
        );
    }

    #[test]
    fn root_typed_lists_matching_files_after_results() {
        let sources = Sources {
            apps: vec![app("Report", "report.exe")],
            files: vec![
                PathBuf::from("C:\\Docs\\report_2026.txt"),
                PathBuf::from("C:\\Docs\\other.txt"),
                PathBuf::from("C:\\Archive\\report.txt"),
            ],
            ..Sources::default()
        };
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "2026", 0);
        let files = section(&sections, "Files");
        assert_eq!(files.items.len(), 1);
        assert_eq!(files.items[0].id, "file:C:\\Docs\\report_2026.txt");

        let sections = engine.search(View::Root, "report", 0);
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        let results_at = titles.iter().position(|title| *title == "Results").unwrap();
        let files_at = titles.iter().position(|title| *title == "Files").unwrap();
        assert!(results_at < files_at);
        let files = section(&sections, "Files");
        assert!(files.items.len() <= MAX_ROOT_FILES);
        assert!(
            files
                .items
                .iter()
                .any(|item| item.id == "file:C:\\Archive\\report.txt")
        );
        assert!(
            files
                .items
                .iter()
                .all(|item| item.id != "file:C:\\Docs\\other.txt")
        );

        let sections = engine.search(View::Root, "r", 0);
        assert!(sections.iter().all(|section| section.title != "Files"));
    }

    #[test]
    fn root_typed_answer_sources_follow_dates_currency_variables_and_programmer() {
        let today = Date::new(2026, 12, 31).expect("valid date");
        let rates = currency::Rates::parse(br#"{"date":"2026-12-30","rates":{"INR":93.68}}"#, 10)
            .expect("latest rates");
        let history = currency::Rates::parse(br#"{"date":"2026-12-01","rates":{"INR":80}}"#, 10)
            .expect("historical rates");
        let sources = Sources {
            today,
            rates: Some(rates),
            historical_rates: HashMap::from([("2026-12-01".to_owned(), history)]),
            variables: HashMap::from([("x".to_owned(), 10.0)]),
            ..Sources::default()
        };
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "days until 25 dec", 0);
        assert_eq!(section(&sections, "Calculator").items[0].title, "359 days");

        let sections = engine.search(View::Root, "50 usd to inr", 0);
        assert_eq!(
            section(&sections, "Calculator").items[0].title,
            "4,684.00 INR"
        );

        let sections = engine.search(View::Root, "50 usd to inr on 2026-12-01", 0);
        let historical = &section(&sections, "Calculator").items[0];
        assert_eq!(historical.title, "4,000.00 INR");
        assert!(historical.subtitle.contains("rate of 1 Dec 2026"));

        let sections = engine.search(View::Root, "x * 2", 0);
        let variable = &section(&sections, "Calculator").items[0];
        assert_eq!(variable.title, "20");
        assert_eq!(variable.actions[0].effect, Effect::Copy("20".into()));

        let sections = engine.search(View::Root, "y = x + 5", 0);
        let assignment = &section(&sections, "Calculator").items[0];
        assert_eq!(assignment.title, "y = 15");
        assert_eq!(assignment.actions[0].effect, Effect::Copy("15".into()));

        let sections = engine.search(View::Root, "0xFF & 0b1010", 0);
        let programmer = &section(&sections, "Calculator").items[0];
        assert_eq!(programmer.title, "10");
        assert_eq!(programmer.actions[0].effect, Effect::Copy("10".into()));
    }

    #[test]
    fn processes_view_filters_sorts_and_ends_processes() {
        let sources = Sources {
            processes: vec![
                ProcessEntry {
                    pid: 10,
                    name: "chrome.exe".to_owned(),
                    title: "Docs - Chrome".to_owned(),
                    memory_mb: 500,
                },
                ProcessEntry {
                    pid: 20,
                    name: "notepad.exe".to_owned(),
                    title: String::new(),
                    memory_mb: 900,
                },
                ProcessEntry {
                    pid: 30,
                    name: "chrome.exe".to_owned(),
                    title: "Mail - Chrome".to_owned(),
                    memory_mb: 500,
                },
            ],
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Processes, "", 0);
        let rows = &section(&sections, "Processes").items;
        let ids: Vec<&str> = rows.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["process:20", "process:10", "process:30"]);
        assert_eq!(rows[0].title, "notepad.exe");
        assert_eq!(rows[0].subtitle, "900 MB");
        assert_eq!(rows[1].subtitle, "Docs - Chrome · 500 MB");
        assert_eq!(rows[1].kind, "Process");
        assert_eq!(rows[1].icon, Icon::Glyph(Glyph::Process));
        assert_eq!(rows[1].actions[0].title, "End Process");
        assert_eq!(rows[1].actions[0].effect, Effect::EndProcess(10));
        assert_eq!(rows[1].actions[1].title, "Copy PID");
        assert_eq!(rows[1].actions[1].effect, Effect::Copy("10".into()));
        assert!(
            rows[1]
                .keywords
                .iter()
                .any(|keyword| keyword == "Docs - Chrome")
        );
        assert!(rows[1].keywords.iter().any(|keyword| keyword == "10"));

        let sections = engine.search(View::Processes, "chrome", 0);
        let ids: Vec<&str> = section(&sections, "Processes")
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(ids, ["process:10", "process:30"]);
        let sections = engine.search(View::Processes, "mail", 0);
        assert_eq!(section(&sections, "Processes").items[0].id, "process:30");
        let sections = engine.search(View::Processes, "20", 0);
        assert_eq!(section(&sections, "Processes").items[0].id, "process:20");
        assert!(engine.search(View::Processes, "zzz", 0).is_empty());
    }

    #[test]
    fn calculator_history_view_filters_entries_and_copies_results() {
        let mut history = CalcHistory::default();
        history.push("1 + 1".into(), "2".into(), "2".into(), 10, 50);
        history.push(
            "50 usd to inr".into(),
            "4,684.00 INR".into(),
            "4684.00".into(),
            20,
            50,
        );
        let sources = Sources {
            calc_history: history,
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::CalcHistory, "", 0);
        let rows = &section(&sections, "Calculator History").items;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "calc-history:20:4684.00");
        assert_eq!(rows[0].title, "4,684.00 INR");
        assert_eq!(rows[0].subtitle, "50 usd to inr");
        assert_eq!(rows[0].kind, "Calculator");
        assert_eq!(rows[0].icon, Icon::Glyph(Glyph::History));
        assert_eq!(rows[0].actions[0].title, "Copy");
        assert_eq!(rows[0].actions[0].effect, Effect::Copy("4684.00".into()));
        assert_eq!(rows[0].actions[1].title, "Paste");
        assert_eq!(rows[0].actions[1].effect, Effect::Paste("4684.00".into()));

        let sections = engine.search(View::CalcHistory, "inr", 0);
        assert_eq!(section(&sections, "Calculator History").items.len(), 1);
        let sections = engine.search(View::CalcHistory, "4684", 0);
        assert_eq!(section(&sections, "Calculator History").items.len(), 1);
        assert!(engine.search(View::CalcHistory, "zzz", 0).is_empty());
        assert!(engine.search(View::Prompt, "", 0).is_empty());
    }

    #[test]
    fn emoji_rows_append_skin_tone_actions_after_paste_and_copy() {
        let engine = Engine::new(Sources::default());
        let sections = engine.search(View::Emoji, "raising hands", 0);
        let rows = &section(&sections, "Emoji & Symbols").items;
        let raised = rows
            .iter()
            .find(|item| item.id == "emoji:🙌")
            .expect("raised hands emoji");
        assert_eq!(raised.actions.len(), 7);
        assert_eq!(raised.actions[0].title, "Paste");
        assert_eq!(raised.actions[0].effect, Effect::Paste("🙌".into()));
        assert_eq!(raised.actions[1].title, "Copy");
        assert_eq!(raised.actions[1].effect, Effect::Copy("🙌".into()));
        assert_eq!(raised.actions[2].title, "Paste Light");
        assert_eq!(raised.actions[2].effect, Effect::Paste("🙌🏻".into()));
        assert_eq!(raised.actions[6].title, "Paste Dark");
        assert_eq!(raised.actions[6].effect, Effect::Paste("🙌🏿".into()));
    }

    #[test]
    fn file_clips_show_counts_and_paste_or_copy_paths() {
        let paths: Arc<[PathBuf]> = Arc::from(vec![
            PathBuf::from("C:\\a\\one.txt"),
            PathBuf::from("C:\\b\\two.txt"),
        ]);
        let mut sources = Sources::default();
        assert!(sources.history.push_files(&paths, 180, 200));
        let id = sources.history.iter().next().expect("clip").id;
        let engine = Engine::new(sources);
        let sections = engine.search(View::Clipboard, "", 300);
        let clip = &section(&sections, "Clipboard History").items[0];
        assert_eq!(clip.title, "2 files");
        assert_eq!(clip.subtitle, "2m ago · 2 files");
        assert_eq!(clip.kind, "Clipboard");
        assert_eq!(clip.icon, Icon::Glyph(Glyph::File));
        assert!(clip.keywords.iter().any(|keyword| keyword == "one.txt"));
        assert!(clip.keywords.iter().any(|keyword| keyword == "two.txt"));
        assert_eq!(
            clip.actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec!["Paste", "Copy", "Pin", "Delete", "Clear History"]
        );
        assert_eq!(clip.actions[0].effect, Effect::PasteFiles(paths.clone()));
        assert_eq!(clip.actions[1].effect, Effect::CopyPaths(paths));
        assert_eq!(clip.actions[2].effect, Effect::TogglePinClip(id));
        assert_eq!(clip.actions[3].effect, Effect::DeleteClip(id));
        assert_eq!(clip.actions[4].effect, Effect::ClearClips);

        let mut single = Sources::default();
        assert!(
            single
                .history
                .push_files(&[PathBuf::from("C:\\a\\one.txt")], 180, 200)
        );
        let engine = Engine::new(single);
        let sections = engine.search(View::Clipboard, "", 300);
        let clip = &section(&sections, "Clipboard History").items[0];
        assert_eq!(clip.title, "one.txt");
        assert_eq!(clip.subtitle, "2m ago · 1 file");
    }

    #[test]
    fn window_rows_offer_minimize_always_on_top_and_full_screen() {
        let sources = Sources {
            windows: vec![
                OpenWindow {
                    hwnd: 7,
                    title: "Term".to_owned(),
                    exe: PathBuf::from("C:\\Apps\\tool.exe"),
                },
                OpenWindow {
                    hwnd: 8,
                    title: "Desktop".to_owned(),
                    exe: PathBuf::from("C:\\Windows\\explorer.exe"),
                },
            ],
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Windows, "", 0);
        let rows = &section(&sections, "Windows").items;
        assert_eq!(
            rows[0]
                .actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec![
                "Focus",
                "Close",
                "Minimize",
                "Always on Top",
                "Full Screen",
                "End Task"
            ]
        );
        assert_eq!(rows[0].actions[2].effect, Effect::MinimizeWindow(7));
        assert_eq!(rows[0].actions[3].effect, Effect::ToggleAlwaysOnTop(7));
        assert_eq!(rows[0].actions[4].effect, Effect::ToggleFullScreen(7));
        assert_eq!(rows[0].actions[5].effect, Effect::EndTask(7));
        assert_eq!(
            rows[1]
                .actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec!["Focus", "Close", "Minimize", "Always on Top", "Full Screen"]
        );
    }

    #[test]
    fn update_row_offers_install_only_with_a_verified_download() {
        let download = "https://github.com/Cog-Works/snaplauncher/releases/download/v0.4.1/SnapLauncher-Setup-0.4.1.exe".to_owned();
        let digest = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned();
        let sources = Sources {
            update: Some(Release {
                version: [0, 4, 1],
                prerelease: None,
                url: "https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1".to_owned(),
                download_url: Some(download.clone()),
                digest: Some(digest.clone()),
                size: 100,
                changelog: String::new(),
            }),
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "", 0);
        let row = &section(&sections, "Update").items[0];
        assert_eq!(row.actions.len(), 2);
        assert_eq!(row.actions[1].title, "Download and Install");
        assert_eq!(
            row.actions[1].effect,
            Effect::InstallUpdate {
                url: download,
                digest: Some(digest),
            }
        );

        let no_digest = Sources {
            update: Some(Release {
                version: [0, 4, 1],
                prerelease: None,
                url: "https://github.com/Cog-Works/snaplauncher/releases/tag/v0.4.1".to_owned(),
                download_url: Some(
                    "https://github.com/Cog-Works/snaplauncher/releases/download/v0.4.1/Setup.exe"
                        .to_owned(),
                ),
                digest: None,
                size: 100,
                changelog: String::new(),
            }),
            ..Sources::default()
        };
        let engine = Engine::new(no_digest);
        let sections = engine.search(View::Root, "", 0);
        assert_eq!(section(&sections, "Update").items[0].actions.len(), 1);
    }

    #[test]
    fn new_builtin_commands_are_registered() {
        let engine = Engine::new(Sources::default());
        let sections = engine.search(View::Root, "", 0);
        let commands = &section(&sections, "Commands").items;

        let processes = item(commands, "Processes");
        assert_eq!(processes.id, "cmd:view.processes");
        assert_eq!(processes.subtitle, "Running apps and background processes");
        assert_eq!(processes.kind, "Command");
        assert_eq!(processes.actions[0].title, "Open");
        assert_eq!(processes.actions[0].effect, Effect::Push(View::Processes));
        assert!(processes.keywords.iter().any(|keyword| keyword == "kill"));

        let history = item(commands, "Calculator History");
        assert_eq!(history.id, "cmd:view.calchistory");
        assert_eq!(history.actions[0].effect, Effect::Push(View::CalcHistory));

        let restore = item(commands, "Restore Deleted Clips");
        assert_eq!(restore.id, "cmd:clip.restore");
        assert_eq!(restore.actions[0].effect, Effect::RestoreClips);
        assert!(restore.keywords.iter().any(|keyword| keyword == "undo"));

        for (title, command, subtitle) in [
            (
                "Display Off",
                SystemCommand::DisplayOff,
                "Turn the display off",
            ),
            (
                "Brightness Up",
                SystemCommand::BrightnessUp,
                "Brighten the display",
            ),
            (
                "Brightness Down",
                SystemCommand::BrightnessDown,
                "Dim the display",
            ),
            (
                "Toggle Wi-Fi",
                SystemCommand::ToggleWifi,
                "Turn Wi-Fi on or off",
            ),
            (
                "Toggle Bluetooth",
                SystemCommand::ToggleBluetooth,
                "Turn Bluetooth on or off",
            ),
            (
                "Toggle Night Light",
                SystemCommand::ToggleNightLight,
                "Turn night light on or off",
            ),
        ] {
            let row = item(commands, title);
            assert_eq!(row.actions[0].effect, Effect::System(command));
            assert_eq!(row.subtitle, subtitle);
        }
        assert!(
            item(commands, "Display Off")
                .keywords
                .iter()
                .any(|keyword| keyword == "screen off")
        );

        for (title, effect) in [
            ("Export Settings…", Effect::ExportBackup),
            ("Import Settings…", Effect::ImportBackup),
            ("Reset Settings…", Effect::ResetSettings),
            ("Open Plugins Folder", Effect::OpenPluginsFolder),
            ("Sync Now", Effect::SyncNow),
        ] {
            assert_eq!(item(commands, title).actions[0].effect, effect);
        }
    }

    #[test]
    fn script_rows_use_icons_plugins_keywords_and_skip_duplicates() {
        let sources = Sources {
            scripts: vec![
                Script {
                    path: PathBuf::from("C:\\Scripts\\a.ps1"),
                    title: "Alpha".to_owned(),
                    icon: Some("🔥".to_owned()),
                    plugin: Some("Tools".to_owned()),
                    keywords: vec!["extra".to_owned()],
                    ..Script::default()
                },
                Script {
                    path: PathBuf::from("C:\\Scripts\\a.ps1"),
                    title: "Duplicate".to_owned(),
                    ..Script::default()
                },
                Script {
                    path: PathBuf::new(),
                    title: "No Path".to_owned(),
                    ..Script::default()
                },
                Script {
                    path: PathBuf::from("C:\\Scripts\\b.ps1"),
                    title: "Beta".to_owned(),
                    icon: Some("C:\\Icons\\b.png".to_owned()),
                    ..Script::default()
                },
            ],
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "", 0);
        let commands = &section(&sections, "Commands").items;
        let alpha = item(commands, "Alpha");
        assert_eq!(alpha.kind, "Plugin");
        assert_eq!(alpha.icon, Icon::Text("🔥".into()));
        for keyword in ["extra", "Tools", "Alpha", "C:\\Scripts\\a.ps1"] {
            assert!(
                alpha.keywords.iter().any(|candidate| candidate == keyword),
                "missing keyword {keyword:?}"
            );
        }
        let beta = item(commands, "Beta");
        assert_eq!(beta.kind, "Script");
        assert_eq!(beta.icon, Icon::Shell("C:\\Icons\\b.png".into()));
        assert!(commands.iter().all(|item| item.title != "Duplicate"));
        assert!(commands.iter().all(|item| item.title != "No Path"));
    }

    #[test]
    fn new_tool_and_media_builtins_are_registered() {
        let engine = Engine::new(Sources::default());
        let sections = engine.search(View::Root, "", 0);
        let commands = &section(&sections, "Commands").items;

        for (title, effect) in [
            ("Quick Notes", Effect::Push(View::Notes)),
            ("Add Quick Note", Effect::AddNote),
            ("Timers", Effect::Push(View::Timers)),
            ("Color Picker", Effect::PickColor),
            (
                "Screenshot Region",
                Effect::Screenshot(ScreenshotKind::Region),
            ),
            (
                "Screenshot Window",
                Effect::Screenshot(ScreenshotKind::Window),
            ),
            (
                "Screenshot Full Screen",
                Effect::Screenshot(ScreenshotKind::FullScreen),
            ),
            ("OCR Clipboard Image", Effect::OcrClipboard),
            ("Annotate Clipboard Image", Effect::AnnotateClipboard),
            ("Generate Password", Effect::GeneratePassword(20)),
            ("Save Window Layout", Effect::SaveWindowLayout),
            ("Install Plugin", Effect::InstallPlugin),
            ("Update Plugins", Effect::UpdatePlugins),
            ("Roll Back Previous Version", Effect::Rollback),
            (
                "Next Audio Output",
                Effect::System(SystemCommand::NextAudioOutput),
            ),
            (
                "Mute Microphone",
                Effect::System(SystemCommand::ToggleMicMute),
            ),
            ("Play/Pause", Effect::System(SystemCommand::MediaPlayPause)),
            ("Next Track", Effect::System(SystemCommand::MediaNext)),
            (
                "Previous Track",
                Effect::System(SystemCommand::MediaPrevious),
            ),
            ("Stop Media", Effect::System(SystemCommand::MediaStop)),
            (
                "Power Saver",
                Effect::System(SystemCommand::PowerMode(PowerMode::PowerSaver)),
            ),
            (
                "Balanced",
                Effect::System(SystemCommand::PowerMode(PowerMode::Balanced)),
            ),
            (
                "High Performance",
                Effect::System(SystemCommand::PowerMode(PowerMode::HighPerformance)),
            ),
            (
                "Virtual Desktop Left",
                Effect::System(SystemCommand::Desktop(DesktopAction::Left)),
            ),
            (
                "Virtual Desktop Right",
                Effect::System(SystemCommand::Desktop(DesktopAction::Right)),
            ),
            (
                "New Virtual Desktop",
                Effect::System(SystemCommand::Desktop(DesktopAction::New)),
            ),
            (
                "Close Virtual Desktop",
                Effect::System(SystemCommand::Desktop(DesktopAction::Close)),
            ),
            (
                "Next Wi-Fi Network",
                Effect::System(SystemCommand::NextWifiProfile),
            ),
            (
                "Open Wi-Fi Settings",
                Effect::OpenUrl("ms-settings:network-wifi".to_owned()),
            ),
            (
                "Bluetooth Settings",
                Effect::OpenUrl("ms-settings:bluetooth".to_owned()),
            ),
        ] {
            assert_eq!(
                item(commands, title).actions[0].effect,
                effect,
                "wrong effect for {title}"
            );
        }
    }

    #[test]
    fn transform_prefixes_and_inline_tools_build_tool_rows() {
        let engine = Engine::new(Sources::default());

        let sections = engine.search(View::Root, "upper:hello", 0);
        let tool = &section(&sections, "Tools").items[0];
        assert_eq!(tool.title, "HELLO");
        assert_eq!(tool.kind, "Transform");
        assert_eq!(
            tool.actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec!["Copy", "Paste"]
        );
        assert_eq!(tool.actions[0].effect, Effect::Copy("HELLO".into()));
        assert!(tool.keywords.iter().any(|keyword| keyword == "Uppercase"));

        let sections = engine.search(View::Root, "b64enc:hi", 0);
        assert_eq!(section(&sections, "Tools").items[0].title, "aGk=");

        let sections = engine.search(View::Root, "json:{", 0);
        assert!(
            section(&sections, "Tools").items[0]
                .title
                .starts_with("Invalid JSON")
        );

        let sections = engine.search(View::Root, "timer 5m tea", 0);
        let timer = &section(&sections, "Tools").items[0];
        assert_eq!(timer.title, "Start Timer");
        assert_eq!(timer.actions[0].title, "Start Timer");
        assert_eq!(
            timer.actions[0].effect,
            Effect::StartTimer {
                seconds: 300,
                label: "tea".to_owned(),
                reminder: false,
            }
        );

        let sections = engine.search(View::Root, "remind 90s", 0);
        let reminder = &section(&sections, "Tools").items[0];
        assert_eq!(reminder.title, "Start Reminder");
        assert_eq!(
            reminder.actions[0].effect,
            Effect::StartTimer {
                seconds: 90,
                label: "Reminder".to_owned(),
                reminder: true,
            }
        );

        let sections = engine.search(View::Root, "timer nope", 0);
        assert!(sections.iter().all(|section| section.title != "Tools"));

        for (query, effect) in [
            ("volume 40", Effect::System(SystemCommand::SetVolume(40))),
            (
                "brightness 75%",
                Effect::System(SystemCommand::SetBrightness(75)),
            ),
            ("pw", Effect::GeneratePassword(20)),
            ("password 4", Effect::GeneratePassword(8)),
            ("pw 999", Effect::GeneratePassword(128)),
            ("wifi:Home", Effect::ConnectWifi("Home".to_owned())),
        ] {
            let sections = engine.search(View::Root, query, 0);
            assert_eq!(
                section(&sections, "Tools").items[0].actions[0].effect,
                effect,
                "wrong tool effect for {query:?}"
            );
        }
        for query in ["volume 150", "brightness -1", "pw abc", "wifi:"] {
            let sections = engine.search(View::Root, query, 0);
            assert!(
                sections.iter().all(|section| section.title != "Tools"),
                "{query:?} should not produce a tool"
            );
        }
        // Normal calculation is unaffected.
        let sections = engine.search(View::Root, "2+2", 0);
        assert_eq!(section(&sections, "Calculator").items[0].title, "4");
    }

    #[test]
    fn layouts_macros_notes_and_timers_become_rows() {
        let mut sources = Sources {
            notes: vec![Note {
                id: 3,
                text: "remember the milk\nsecond line".to_owned(),
                created_at: 50,
            }],
            timers: vec![Timer {
                id: 7,
                label: "tea".to_owned(),
                due_at: 160,
                reminder: false,
            }],
            ..Sources::default()
        };
        sources.config.window_presets = vec![crate::config::WindowPreset {
            name: "Work".to_owned(),
            windows: Vec::new(),
        }];
        sources.config.macros = vec![crate::config::Macro {
            name: "Morning".to_owned(),
            keywords: vec!["start".to_owned()],
            steps: vec![crate::config::MacroStep {
                action: crate::config::MacroAction::Open,
                value: "C:\\Apps\\mail.exe".to_owned(),
                wait_ms: 0,
            }],
        }];
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "", 100);
        let commands = &section(&sections, "Commands").items;
        let layout = item(commands, "Work");
        assert_eq!(layout.id, "layout:Work");
        assert_eq!(layout.kind, "Window Layout");
        assert_eq!(
            layout.actions[0].effect,
            Effect::RestoreWindowLayout("Work".to_owned())
        );
        assert_eq!(
            layout.actions[1].effect,
            Effect::DeleteWindowLayout("Work".to_owned())
        );
        let macro_row = item(commands, "Morning");
        assert_eq!(macro_row.id, "macro:Morning");
        assert_eq!(
            macro_row.actions[0].effect,
            Effect::RunMacro("Morning".to_owned())
        );
        assert!(commands.iter().all(|row| row.kind != "Note"));
        assert!(commands.iter().all(|row| row.kind != "Timer"));

        let note = &section(&sections, "Notes").items[0];
        assert_eq!(note.id, "note:3");
        assert_eq!(note.title, "remember the milk");
        assert_eq!(
            note.actions
                .iter()
                .map(|action| action.title)
                .collect::<Vec<_>>(),
            vec!["Copy", "Paste", "Delete"]
        );
        assert_eq!(note.actions[2].effect, Effect::DeleteNote(3));

        let timer = &section(&sections, "Timers").items[0];
        assert_eq!(timer.id, "timer:7");
        assert_eq!(timer.title, "tea");
        assert!(timer.subtitle.contains("1m 00s"), "{}", timer.subtitle);
        assert_eq!(timer.actions[0].effect, Effect::CancelTimer(7));

        let sections = engine.search(View::Timers, "tea", 130);
        let timer = &section(&sections, "Timers").items[0];
        assert!(timer.subtitle.contains("30s"), "{}", timer.subtitle);
        assert!(engine.search(View::Timers, "coffee", 130).is_empty());

        let sections = engine.search(View::Notes, "milk", 0);
        assert_eq!(section(&sections, "Notes").items.len(), 1);
        assert!(engine.search(View::Notes, "bread", 0).is_empty());

        let sections = engine.search(View::Root, "Morning", 0);
        let results = &section(&sections, "Results").items;
        assert!(results.iter().any(|row| row.id == "macro:Morning"));
        let sections = engine.search(View::Root, "Work", 0);
        let results = &section(&sections, "Results").items;
        assert!(results.iter().any(|row| row.id == "layout:Work"));
        let sections = engine.search(View::Root, "milk", 0);
        let results = &section(&sections, "Results").items;
        assert!(results.iter().any(|row| row.id == "note:3"));
    }

    #[test]
    fn browser_entries_recent_documents_and_color_picker_rows() {
        let sources = Sources {
            browser_entries: vec![
                BrowserEntry {
                    title: "Rust Book".to_owned(),
                    url: "https://doc.rust-lang.org/book/".to_owned(),
                    source: "Bookmark".to_owned(),
                },
                BrowserEntry {
                    title: "Other".to_owned(),
                    url: "https://example.com/".to_owned(),
                    source: "History".to_owned(),
                },
            ],
            recent_documents: vec![PathBuf::from("C:\\Docs\\budget.xlsx")],
            color: Some((255, 128, 0)),
            ..Sources::default()
        };
        let engine = Engine::new(sources);

        let sections = engine.search(View::Root, "rust", 0);
        let results = &section(&sections, "Results").items;
        let browser = results
            .iter()
            .find(|row| row.id.starts_with("browser:"))
            .unwrap();
        assert_eq!(browser.id, "browser:https://doc.rust-lang.org/book/");
        assert_eq!(browser.kind, "Browser");
        assert_eq!(browser.title, "Rust Book");
        assert_eq!(browser.subtitle, "https://doc.rust-lang.org/book/");
        assert_eq!(
            browser.actions[0].effect,
            Effect::OpenUrl("https://doc.rust-lang.org/book/".to_owned())
        );
        for keyword in ["Rust Book", "https://doc.rust-lang.org/book/", "Bookmark"] {
            assert!(browser.keywords.iter().any(|k| k == keyword));
        }

        let sections = engine.search(View::Root, "bookmark", 0);
        let results = &section(&sections, "Results").items;
        assert!(results.iter().any(|row| row.id.starts_with("browser:")));

        let sections = engine.search(View::Root, "budget", 0);
        let files = &section(&sections, "Files").items;
        assert!(
            files
                .iter()
                .any(|row| row.id == "file:C:\\Docs\\budget.xlsx")
        );
        assert_eq!(files[0].title, "budget.xlsx");
        assert_eq!(
            files[0].actions[0].effect,
            Effect::Open("C:\\Docs\\budget.xlsx".into())
        );

        let sections = engine.search(View::ColorPicker, "", 0);
        let color = &section(&sections, "Color").items[0];
        assert_eq!(color.title, "#ff8000");
        assert_eq!(color.subtitle, "rgb(255, 128, 0)");
        assert_eq!(color.actions[0].effect, Effect::Copy("#ff8000".into()));
        assert_eq!(
            color.actions[1].effect,
            Effect::Copy("rgb(255, 128, 0)".into())
        );
        let empty = Engine::new(Sources::default());
        assert!(empty.search(View::ColorPicker, "", 0).is_empty());
    }

    #[test]
    fn browser_results_are_capped_at_twenty() {
        let sources = Sources {
            browser_entries: (0..30)
                .map(|index| BrowserEntry {
                    title: format!("Rust page {index}"),
                    url: format!("https://example.com/{index}"),
                    source: "History".to_owned(),
                })
                .collect(),
            ..Sources::default()
        };
        let engine = Engine::new(sources);
        let sections = engine.search(View::Root, "rust", 0);
        let results = &section(&sections, "Results").items;
        assert_eq!(
            results.iter().filter(|row| row.kind == "Browser").count(),
            20
        );
    }
}

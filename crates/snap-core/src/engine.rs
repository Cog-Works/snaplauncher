//! Turns what was typed, and where, into sections of rows.
use crate::{
    calc,
    clipboard::{Clip, History},
    config::{Config, Quicklink, percent_encode},
    frecency::Frecency,
    fuzzy,
    model::{
        Action, App, Effect, Glyph, Icon, Item, OpenWindow, Placement, Section, SystemCommand, View,
    },
    script::Script,
};
use std::{
    borrow::Cow,
    cmp::Ordering,
    collections::{BinaryHeap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_VIEW_ROWS: usize = 200;
const MAX_RESULTS: usize = 50;
const MAX_SUGGESTIONS: usize = 8;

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
}

/// Ranks search results without performing I/O.
pub struct Engine {
    /// Call [`Self::rebuild`] after changing cached sources.
    pub sources: Sources,
    /// Root rows built from apps, scripts, quicklinks and commands: rebuilt
    /// by `rebuild`, not per keystroke.
    root: Vec<Item>,
}
impl Engine {
    /// Build the root index from the initial sources.
    pub fn new(sources: Sources) -> Self {
        let mut engine = Self {
            sources,
            root: Vec::new(),
        };
        engine.rebuild();
        engine
    }
    /// Call after changing `sources.config`, `apps` or `scripts`.
    pub fn rebuild(&mut self) {
        let mut root = Vec::new();
        let mut seen = HashSet::new();

        for app in &self.sources.apps {
            let path = app.path.as_ref();
            let path_text = path.map(|path| path.to_string_lossy().into_owned());
            let mut actions = vec![Action {
                title: "Open".to_owned(),
                effect: Effect::Open(app.target.clone()),
            }];
            let mut keywords = vec![app.target.clone()];
            if let (Some(path), Some(path_text)) = (path, path_text.as_ref()) {
                actions.push(Action {
                    title: "Run as Administrator".to_owned(),
                    effect: Effect::OpenAsAdmin(path_text.clone()),
                });
                actions.push(Action {
                    title: "Show in Explorer".to_owned(),
                    effect: Effect::Reveal(path.clone()),
                });
                actions.push(Action {
                    title: "Copy Path".to_owned(),
                    effect: Effect::Copy(Arc::from(path_text.as_str())),
                });
                keywords.push(path_text.clone());
            }
            push_unique(
                &mut root,
                &mut seen,
                Item {
                    id: format!("app:{}", app.target),
                    title: app.name.clone(),
                    subtitle: path_text.unwrap_or_else(|| app.target.clone()),
                    kind: "Application",
                    icon: Icon::Shell(app.target.clone()),
                    keywords,
                    actions,
                },
            );
        }

        for script in &self.sources.scripts {
            let path_text = script.path.to_string_lossy().into_owned();
            let mut keywords = vec![path_text.clone()];
            if !script.description.is_empty() {
                keywords.push(script.description.clone());
            }
            push_unique(
                &mut root,
                &mut seen,
                Item {
                    id: format!("script:{path_text}"),
                    title: script.title.clone(),
                    subtitle: script.description.clone(),
                    kind: "Script",
                    icon: Icon::Glyph(Glyph::Terminal),
                    keywords,
                    actions: vec![
                        Action {
                            title: "Run".to_owned(),
                            effect: Effect::RunScript(script.path.clone()),
                        },
                        Action {
                            title: "Reveal".to_owned(),
                            effect: Effect::Reveal(script.path.clone()),
                        },
                    ],
                },
            );
        }

        for link in &self.sources.config.quicklinks {
            push_unique(&mut root, &mut seen, quicklink_item(link));
        }

        for item in builtin_items() {
            push_unique(&mut root, &mut seen, item);
        }
        self.root = root;
    }
    /// Never returns empty sections. `now`: Unix seconds.
    ///
    /// Root, nothing typed: "Suggestions" (8 by frecency), then "Commands".
    /// Root, typed: "Calculator" (when it is one), "Results" (best 50 of the
    /// root rows and open windows, fuzzy score blended with frecency, an exact alias
    /// first), "Use \"…\" with" (web searches, and Search Files).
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
        }
    }

    fn root_empty(&self, now: u64) -> Vec<Section> {
        let mut scored: Vec<(usize, f64)> = self
            .root
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let score = self.sources.frecency.score(&item.id, now);
                (score > 0.0).then_some((index, score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut sections = Vec::new();
        // Root IDs are already unique. At most eight indices need excluding.
        scored.truncate(MAX_SUGGESTIONS);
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
        let commands: Vec<Item> = self
            .root
            .iter()
            .enumerate()
            .filter(|(index, _)| !scored.iter().any(|(suggested, _)| suggested == index))
            .map(|(_, item)| item.clone())
            .collect();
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
        if let Some(answer) = calc::evaluate(query) {
            let text: Arc<str> = answer.copy.into();
            let item = Item {
                id: format!("calc:{query}"),
                title: answer.display,
                subtitle: answer.expression,
                kind: "Calculator",
                icon: Icon::Glyph(Glyph::Calculator),
                keywords: Vec::new(),
                actions: vec![
                    Action {
                        title: "Copy".to_owned(),
                        effect: Effect::Copy(text.clone()),
                    },
                    Action {
                        title: "Paste".to_owned(),
                        effect: Effect::Paste(text),
                    },
                ],
            };
            sections.push(Section {
                title: "Calculator".to_owned(),
                items: vec![item],
            });
        }

        let results = self.root_results(query, now);
        if !results.is_empty() {
            sections.push(Section {
                title: "Results".to_owned(),
                items: results,
            });
        }

        let mut use_items = Vec::new();
        let mut used = HashSet::new();
        let encoded = percent_encode(query);
        for link in &self.sources.config.web_searches {
            let id = format!("web:{}|{}", link.name, link.target);
            if !used.insert(id.clone()) {
                continue;
            }
            let target = link.target.replace("{query}", &encoded);
            use_items.push(Item {
                id,
                title: link.name.clone(),
                subtitle: target.clone(),
                kind: "Web Search",
                icon: Icon::Glyph(Glyph::Globe),
                keywords: vec![link.target.clone()],
                actions: vec![Action {
                    title: "Search".to_owned(),
                    effect: Effect::OpenUrl(target),
                }],
            });
        }
        use_items.push(Item {
            id: "web:search-files".to_owned(),
            title: "Search Files".to_owned(),
            subtitle: format!("Find files matching \"{query}\""),
            kind: "Command",
            icon: Icon::Glyph(Glyph::Search),
            keywords: vec!["files".to_owned(), "find".to_owned(), "folders".to_owned()],
            actions: vec![Action {
                title: "Search".to_owned(),
                effect: Effect::Push(View::Files),
            }],
        });
        sections.push(Section {
            title: format!("Use \"{query}\" with"),
            items: use_items,
        });
        sections
    }

    fn root_results(&self, query: &str, now: u64) -> Vec<Item> {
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
        for root in &self.root {
            let (source, fuzzy) = match quicklink_query(root, query) {
                Some((rest, is_url)) => (
                    Match::Quicklink { root, rest, is_url },
                    Some(fuzzy::score(&root.title, &root.title).unwrap_or(10_000)),
                ),
                None => (Match::Root(root), match_score(&prepared, root)),
            };
            let alias_rank = alias_rank(&root.title, &alias_matches, &mut alias_used);
            if fuzzy.is_none() && alias_rank.is_none() {
                continue;
            }
            let frecency = self.sources.frecency.score(&root.id, now);
            let rank = f64::from(fuzzy.unwrap_or(0)) * (1.0 + 0.1 * frecency.ln_1p());
            candidates.push(Candidate {
                alias_rank,
                rank,
                source,
            });
        }
        for window in &self.sources.windows {
            let exe = window.exe.to_string_lossy();
            let title = window_title(window, &exe);
            let fuzzy = score_window(&prepared, title, &exe);
            let alias_rank = alias_rank(title, &alias_matches, &mut alias_used);
            if fuzzy.is_some() || alias_rank.is_some() {
                candidates.push(Candidate {
                    alias_rank,
                    rank: f64::from(fuzzy.unwrap_or(0)),
                    source: Match::Window(window),
                });
            }
        }

        // Stable sort keeps source order for tied scores.
        candidates.sort_by(|a, b| {
            a.alias_rank
                .unwrap_or(usize::MAX)
                .cmp(&b.alias_rank.unwrap_or(usize::MAX))
                .then_with(|| b.rank.total_cmp(&a.rank))
        });
        candidates
            .into_iter()
            .take(MAX_RESULTS)
            .map(|candidate| candidate.source.into_item())
            .collect()
    }

    fn clipboard(&self, query: &str, now: u64) -> Vec<Section> {
        let prepared = fuzzy::Query::new(query);
        let items: Vec<Item> = self
            .sources
            .history
            .iter()
            .filter(|clip| query.is_empty() || prepared.contains(&clip.text))
            .take(MAX_VIEW_ROWS)
            .map(|clip| clip_item(clip, now))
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
        file_results(
            &self.sources.files,
            query,
            &self.sources.frecency,
            now,
            None,
            || false,
        )
        .unwrap_or_default()
    }

    fn windows(&self, query: &str) -> Vec<Section> {
        let items: Vec<Item> = if query.is_empty() {
            self.sources
                .windows
                .iter()
                .take(MAX_VIEW_ROWS)
                .map(window_item)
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
            matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            matches
                .into_iter()
                .take(MAX_VIEW_ROWS)
                .map(|(_, _, window)| window_item(window))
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
        let items: Vec<Item> = if query.is_empty() {
            snippets
                .iter()
                .take(MAX_VIEW_ROWS)
                .map(snippet_item)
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
            matches.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            matches
                .into_iter()
                .take(MAX_VIEW_ROWS)
                .map(|(_, index)| snippet_item(&snippets[index]))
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
}

struct Candidate<'a> {
    alias_rank: Option<usize>,
    rank: f64,
    source: Match<'a>,
}

// Rank borrowed data; build the actions and expand templates only for visible results.
enum Match<'a> {
    Root(&'a Item),
    Window(&'a OpenWindow),
    Quicklink {
        root: &'a Item,
        rest: &'a str,
        is_url: bool,
    },
}

impl Match<'_> {
    fn into_item(self) -> Item {
        match self {
            Self::Root(item) => item.clone(),
            Self::Window(window) => window_item(window),
            Self::Quicklink { root, rest, is_url } => {
                let query = if is_url {
                    Cow::Owned(percent_encode(rest))
                } else {
                    Cow::Borrowed(rest)
                };
                let target = root.subtitle.replace("{query}", &query);
                Item {
                    id: root.id.clone(),
                    title: root.title.clone(),
                    kind: root.kind,
                    icon: root.icon.clone(),
                    keywords: root.keywords.clone(),
                    actions: vec![quicklink_action(target.clone(), is_url)],
                    subtitle: target,
                }
            }
        }
    }
}

/// A worker-owned file index. Replacing the index also discards cached matches.
#[derive(Default)]
pub struct FileSearch {
    files: Vec<PathBuf>,
    cache: MatchCache,
}

#[derive(Default)]
struct MatchCache {
    query: String,
    indices: Vec<usize>,
}

impl FileSearch {
    /// Take ownership of the paths in discovery order.
    pub fn new(files: Vec<PathBuf>) -> Self {
        Self {
            files,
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
        file_results(
            &self.files,
            query.trim(),
            frecency,
            now,
            Some(&mut self.cache),
            cancelled,
        )
    }
}

fn file_results(
    files: &[PathBuf],
    query: &str,
    frecency: &Frecency,
    now: u64,
    cache: Option<&mut MatchCache>,
    cancelled: impl Fn() -> bool,
) -> Option<Vec<Section>> {
    if cancelled() {
        return None;
    }
    let items: Vec<Item> = if query.is_empty() {
        files
            .iter()
            .take(MAX_VIEW_ROWS)
            .map(|path| file_item(path))
            .collect()
    } else {
        let prepared = fuzzy::Query::new(query);
        // Both filename subsequences and path substrings can only narrow on append.
        // Retain every match, not just the visible 200: a later exact match can jump to first.
        let previous = cache
            .as_ref()
            .filter(|c| !c.query.is_empty() && query.starts_with(&c.query))
            .map(|c| c.indices.as_slice());
        let count = previous.map_or(files.len(), <[usize]>::len);
        let mut matches = Vec::new();
        let mut heap = BinaryHeap::with_capacity(MAX_VIEW_ROWS.min(count));
        for i in 0..count {
            if i % 128 == 0 && cancelled() {
                return None;
            }
            let index = previous.map_or(i, |indices| indices[i]);
            let path = &files[index];
            let Some(full) = path.to_str() else { continue };
            let Some(score) = file_score(&prepared, full) else {
                continue;
            };
            if cache.is_some() {
                matches.push(index);
            }
            let usage = frecency.score_file(full, now);
            let score = f64::from(score) * (1.0 + 0.1 * usage.ln_1p());
            let candidate = FileCandidate { score, index, path };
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
        if let Some(cache) = cache {
            query.clone_into(&mut cache.query);
            cache.indices = matches;
        }
        heap.into_sorted_vec()
            .into_iter()
            .map(|candidate| file_item(candidate.path))
            .collect()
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

struct FileCandidate<'a> {
    score: f64,
    index: usize,
    path: &'a Path,
}
impl Ord for FileCandidate<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        // The max-heap evicts the lowest score, breaking ties by latest index.
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.index.cmp(&other.index))
    }
}
impl PartialOrd for FileCandidate<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for FileCandidate<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for FileCandidate<'_> {}

fn push_unique(root: &mut Vec<Item>, seen: &mut HashSet<String>, item: Item) {
    if seen.insert(item.id.clone()) {
        root.push(item);
    }
}

fn quicklink_action(target: String, is_url: bool) -> Action {
    let effect = if is_url {
        Effect::OpenUrl(target)
    } else {
        Effect::Open(target)
    };
    Action {
        title: "Open".to_owned(),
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

fn builtin_items() -> Vec<Item> {
    let mut items = Vec::new();
    let mut push = |id: &str,
                    title: &str,
                    subtitle: &str,
                    kind: &'static str,
                    icon: Glyph,
                    title_action: &str,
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
                title: title_action.to_owned(),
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
        "cmd:quit",
        "Quit SnapLauncher",
        "",
        "Command",
        Glyph::Quit,
        "Run",
        Effect::Quit,
        &["quit", "exit", "close", "quit snaplauncher"],
    );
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
    let lower = target.to_ascii_lowercase();
    ["http://", "https://", "ftp://", "file://", "mailto:"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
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
    Item {
        id: format!("win:{}", window.hwnd),
        title: window_title(window, &exe).to_owned(),
        subtitle: exe.clone(),
        kind: "Window",
        icon: Icon::Glyph(Glyph::Window),
        keywords: vec![exe],
        actions: vec![
            Action {
                title: "Focus".to_owned(),
                effect: Effect::FocusWindow(window.hwnd),
            },
            Action {
                title: "Close".to_owned(),
                effect: Effect::CloseWindow(window.hwnd),
            },
        ],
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
    let first_line = clip
        .text
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(str::trim)
        .unwrap_or("");
    let title: String = first_line.chars().take(100).collect();
    let chars = clip.text.chars().count();
    let unit = if chars == 1 { "char" } else { "chars" };
    Item {
        id: format!("clip:{}", clip.id),
        title,
        subtitle: format!("{} · {chars} {unit}", relative_age(clip.at, now)),
        kind: "Clipboard",
        icon: Icon::Glyph(Glyph::Clipboard),
        keywords: Vec::new(),
        actions: vec![
            Action {
                title: "Paste".to_owned(),
                effect: Effect::Paste(clip.text.clone()),
            },
            Action {
                title: "Copy".to_owned(),
                effect: Effect::Copy(clip.text.clone()),
            },
            Action {
                title: if clip.pinned { "Unpin" } else { "Pin" }.to_owned(),
                effect: Effect::TogglePinClip(clip.id),
            },
            Action {
                title: "Delete".to_owned(),
                effect: Effect::DeleteClip(clip.id),
            },
            Action {
                title: "Clear History".to_owned(),
                effect: Effect::ClearClips,
            },
        ],
    }
}

fn file_item(path: &Path) -> Item {
    let display = path.to_string_lossy().into_owned();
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
    Item {
        id: format!("file:{display}"),
        title,
        subtitle,
        kind: "File",
        icon: Icon::Shell(display.clone()),
        keywords: vec![display.clone()],
        actions: vec![
            Action {
                title: "Open".to_owned(),
                effect: Effect::Open(display.clone()),
            },
            Action {
                title: "Reveal".to_owned(),
                effect: Effect::Reveal(path.to_path_buf()),
            },
            Action {
                title: "Copy Path".to_owned(),
                effect: Effect::Copy(display.into()),
            },
        ],
    }
}

fn file_score(query: &fuzzy::Query<'_>, full: &str) -> Option<u32> {
    let trimmed = full.trim_end_matches(['/', '\\']);
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    query
        .score(name)
        .or_else(|| query.contains(full).then_some(fuzzy::SUBSTRING / 4))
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
                title: "Paste".to_owned(),
                effect: Effect::Paste(text.clone()),
            },
            Action {
                title: "Copy".to_owned(),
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

    fn item<'a>(items: &'a [Item], title: &str) -> &'a Item {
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
                .map(|action| action.title.as_str())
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
            Effect::Open("shell:AppsFolder\\Editor".to_owned())
        );
        assert_eq!(
            editor.actions[1].effect,
            Effect::OpenAsAdmin("C:\\Apps\\editor.exe".to_owned())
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
            Effect::Open("shell:AppsFolder\\Packaged".to_owned())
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
        let title_items: Vec<&Item> = results
            .items
            .iter()
            .filter(|item| item.title == "Tie")
            .collect();
        assert_eq!(title_items[0].id, "app:tie-b.exe");
        assert_eq!(title_items[1].id, "app:tie-a.exe");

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
            Effect::Open("C:\\Work\\my folder\\project".to_owned())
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
                .map(|action| action.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Paste", "Copy", "Unpin", "Delete", "Clear History"]
        );
        assert_eq!(
            clip.actions[0].effect,
            Effect::Paste("first line\nsecond line".into())
        );
        assert_eq!(
            clip.actions[1].effect,
            Effect::Copy("first line\nsecond line".into())
        );
        assert_eq!(clip.actions[2].effect, Effect::TogglePinClip(id));
        assert_eq!(clip.actions[3].effect, Effect::DeleteClip(id));
        assert_eq!(clip.actions[4].effect, Effect::ClearClips);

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
        assert_eq!(
            files[0].icon,
            Icon::Shell("C:\\files\\file_000.txt".to_owned())
        );
        assert_eq!(
            files[0]
                .actions
                .iter()
                .map(|action| action.title.as_str())
                .collect::<Vec<_>>(),
            vec!["Open", "Reveal", "Copy Path"]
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
}

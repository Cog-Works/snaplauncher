use std::rc::Rc;

use snap_core::{
    engine::relative_age,
    model::{Action, Effect, Glyph, Icon, Item, SystemCommand, View as ModelView},
};
use zgx::{
    compose::{
        NodeHandle, ScrollbarStyle, VariableHeights, View, button, column, component, div,
        image_signal, row, scroll, svg, switch, text, text_input, text_signal,
        variable_virtual_list,
    },
    input::{EventPhase, InputEvent, PointerButton},
    reactive::Signal,
    scene::{Color, Insets},
    semantics::{Live, Role},
    style::{Styled, Styles},
    theme::tok,
};

use crate::{
    app::{
        ANSWER_HEIGHT, App, BAR_HEIGHT, GAP, HEADER_HEIGHT, ITEM_HEIGHT, PANEL_HEIGHT, RADIUS,
        RowKind, WIDTH, now_secs, view_name,
    },
    icons::{self, Mark},
    theme::{self, Tone},
};

pub const CLEAR: Color = Color(0, 0, 0, 0);
const ACTION_HEIGHT: f32 = 36.;
const PREVIEW_WIDTH: f32 = 436.;

pub fn root(app: Rc<App>) -> View {
    let pointer_app = app.clone();
    column()
        .w_full()
        .h_full()
        .gap(GAP)
        .text_color(tok::TEXT_PRIMARY)
        .text_size(14.)
        .on_event(move |cx| {
            if cx.phase != EventPhase::Capture {
                return;
            }
            if let InputEvent::PointerMove { x, y } = cx.event {
                pointer_app.on_pointer_move(x, y);
            }
        })
        .child(panel(app.clone()))
        .child(action_bar(app))
}

fn glass(view: View) -> View {
    view.w_full()
        .shrink_0()
        .rounded(RADIUS)
        .border(1.)
        .border_color(theme::edge())
        .bg(theme::glass())
        .overflow_hidden()
}

fn panel(app: Rc<App>) -> View {
    let open_app = app.clone();
    let width = WIDTH - 2.;
    glass(column())
        .relative()
        .h(PANEL_HEIGHT)
        .child(
            icons::ember_svg(width)
                .map_or_else(div, |source| svg("", source))
                .absolute()
                .left(0.)
                .bottom(0.)
                .size(width, icons::EMBER_HEIGHT)
                .text_color(theme::ember())
                .pointer_events(false)
                .accessible_hidden(),
        )
        .child(header(app.clone()))
        .child(rule())
        .child(
            row()
                .w_full()
                .grow()
                .min_h(0.)
                .child(results(app.clone()))
                .child(preview(app.clone())),
        )
        .child_when(
            move || open_app.panel_open.get().then_some(()),
            move |(), _| actions_menu(app.clone()),
        )
}

pub fn rule() -> View {
    div().w_full().h(1.).shrink_0().bg(tok::BORDER_SUBTLE)
}

pub fn mark(mark: Mark, size: f32) -> View {
    icons::mark_svg(mark)
        .map_or_else(div, |source| svg("", source))
        .size(size, size)
        .shrink_0()
        .pointer_events(false)
        .accessible_hidden()
}

fn caption(title: View) -> View {
    title
        .text_size(11.)
        .font_weight(600)
        .letter_spacing(1.2)
        .text_color(tok::TEXT_SECONDARY)
}

fn caption_line(inset: f32) -> View {
    row()
        .w_full()
        .h(HEADER_HEIGHT)
        .px(inset)
        .pb(7.)
        .items_end()
        .shrink_0()
        .heading(3)
}

fn caption_row(title: &str, inset: f32) -> View {
    caption_line(inset).child(caption(text(title.to_uppercase())))
}

fn header(app: Rc<App>) -> View {
    row()
        .w_full()
        .h(56.)
        .px(16.)
        .gap(12.)
        .items_center()
        .shrink_0()
        .child(view_title(app.clone()))
        .child(mark(Mark::Search, 18.).text_color(tok::TEXT_SECONDARY))
        .child(search_field(app))
}

/// The view's name and the way back from it; nothing at the root.
fn view_title(app: Rc<App>) -> View {
    let style_app = app.clone();
    let title_app = app.clone();
    row()
        .gap(12.)
        .items_center()
        .shrink_0()
        .reactive_style(move || {
            if style_app.view.get() == ModelView::Root {
                Styles::new().hidden()
            } else {
                Styles::new()
            }
        })
        .child(
            button()
                .accessible_label("Back")
                .size(32., 32.)
                .p(0.)
                .items_center()
                .justify_center()
                .border(0.)
                .rounded(9.)
                .bg(theme::wash())
                .hover(|style| style.bg(tok::BORDER_SUBTLE))
                .on_click(move || app.leave_view())
                .child(mark(Mark::Back, 16.)),
        )
        .child(
            text_signal(move || view_name(title_app.view.get()).to_owned())
                .text_size(17.)
                .font_weight(600)
                .letter_spacing(-0.3),
        )
        .child(div().size(1., 20.).bg(tok::BORDER_SUBTLE))
}

/// A bare field on the glass, its caret in the accent.
fn field(label: &'static str, value: Signal<String>, size: f32) -> View {
    component(move |cx| {
        let theme = cx.theme();
        text_input(label, value)
            .grow()
            .min_w(0.)
            .px(0.)
            .text_size(size)
            .bg(CLEAR)
            .border(0.)
            .rounded(0.)
            .hover(|style| style.bg(CLEAR).border(0.))
            .focus(|style| style.bg(CLEAR).border(0.).outline(0., CLEAR))
            .caret_color_when(move || Some(theme.color(tok::ACCENT)))
    })
}

fn search_field(app: Rc<App>) -> View {
    let placeholder_app = app.clone();
    let key_app = app.clone();
    let mount_app = app.clone();
    field("Search", app.query.clone(), 16.)
        .placeholder_when(move || {
            match placeholder_app.view.get() {
                ModelView::Root => "Search for apps and commands…",
                ModelView::Clipboard => "Search clipboard history…",
                ModelView::Files => "Search files…",
                ModelView::Windows => "Search windows…",
                ModelView::Snippets => "Search snippets…",
            }
            .into()
        })
        .on_event(move |cx| key_app.on_key(cx))
        .on_mount(move |handle: NodeHandle| {
            *mount_app.field.borrow_mut() = Some(handle.clone());
            handle.focus();
        })
}

fn results(app: Rc<App>) -> View {
    let select_app = app.clone();
    div()
        .relative()
        .grow()
        .min_w(0.)
        .child(
            switch(
                move || select_app.rows.with(Vec::is_empty),
                move |empty, _| {
                    if empty {
                        no_results(app.clone())
                    } else {
                        result_list(app.clone())
                    }
                },
            )
            .w_full()
            .h_full(),
        )
        .child(veil())
}

fn no_results(app: Rc<App>) -> View {
    let title_app = app.clone();
    column()
        .w_full()
        .h_full()
        .gap(4.)
        .items_center()
        .justify_center()
        .child(tile(Tone::Neutral, mark(Mark::Search, 16.)))
        .child(
            text_signal(move || {
                if title_app.query.with(|query| query.trim().is_empty()) {
                    "Nothing here yet"
                } else {
                    "No results"
                }
                .to_owned()
            })
            .mt(8.)
            .text_size(16.)
            .font_weight(600)
            .letter_spacing(-0.4),
        )
        .child(
            text_signal(move || {
                let (what, empty) = match app.view.get() {
                    ModelView::Root => ("results", "Type to search."),
                    ModelView::Clipboard => ("clips", "Text you copy shows up here."),
                    ModelView::Files => ("files", "Type to search your files."),
                    ModelView::Windows => ("windows", "No other windows are open."),
                    ModelView::Snippets => ("snippets", "Add snippets in Settings."),
                };
                app.query.with(|query| match query.trim() {
                    "" => empty.to_owned(),
                    query => format!("No {what} match “{query}”."),
                })
            })
            .max_w(420.)
            .truncate()
            .text_size(13.)
            .text_color(tok::TEXT_SECONDARY),
        )
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Slot {
    Header,
    Item,
    Answer,
}

fn result_list(app: Rc<App>) -> View {
    let offset = app.list_offset.clone();
    let heights: VariableHeights = app.heights.clone();
    let key_app = app.clone();
    let mount_app = app.clone();
    variable_virtual_list(
        offset,
        heights,
        2,
        move |index| {
            let kind = key_app.rows.with_untracked(|rows| {
                rows.get(index).map(|row| match row.kind {
                    RowKind::Header(_) => Slot::Header,
                    RowKind::Item => Slot::Item,
                    RowKind::Answer => Slot::Answer,
                })
            });
            (index, kind.unwrap_or(Slot::Item))
        },
        move |index, (_, slot), _| match slot {
            Slot::Header => section_row(app.clone(), index),
            Slot::Item => item_row(app.clone(), index),
            Slot::Answer => answer_row(app.clone(), index),
        },
    )
    .role(Role::ListBox)
    .w_full()
    .h_full()
    .min_h(0.)
    .scrollbar_style(rail())
    .list_ahead(0.)
    .on_mount(move |handle: NodeHandle| {
        *mount_app.main_list.borrow_mut() = Some(handle);
    })
}

/// Goes over every scrolling view, in a `relative` box with it. Where nothing
/// lies over one on a plain colour, zgx scrolls by copying its pixels, and its
/// Direct3D 11 leaves strips of the old place behind.
pub fn veil() -> View {
    div()
        .absolute()
        .left(0.)
        .top(0.)
        .right(0.)
        .bottom(0.)
        .bg(Color(0, 0, 0, 1))
        .pointer_events(false)
        .accessible_hidden()
}

/// A thin thumb floating at the edge, without a track.
pub fn rail() -> ScrollbarStyle {
    ScrollbarStyle {
        platform: Some(false),
        thickness: Some(4.),
        active_thickness: Some(6.),
        strip: Some(10.),
        ends: Some(8.),
        track_fill: Some(false),
        ..Default::default()
    }
}

fn section_row(app: Rc<App>, index: Signal<usize>) -> View {
    caption_line(16.).child(caption(text_signal(move || {
        let row_index = index.get();
        app.rows
            .with(|rows| match rows.get(row_index).map(|row| &row.kind) {
                Some(RowKind::Header(title)) => title.to_uppercase(),
                _ => String::new(),
            })
    })))
}

/// `read` of the row's item, following it; `None` for a row without one.
fn item_at<R>(app: &App, index: &Signal<usize>, read: impl FnOnce(&Item) -> R) -> Option<R> {
    let row_index = index.get();
    let item_index = app
        .rows
        .with(|rows| rows.get(row_index).and_then(|row| row.item_index))?;
    app.items.with(|items| items.get(item_index).map(read))
}

fn item_index_at(app: &App, index: &Signal<usize>) -> Option<usize> {
    let row_index = index.with_untracked(|i| *i);
    app.rows
        .with_untracked(|rows| rows.get(row_index).and_then(|row| row.item_index))
}

fn is_selected(app: &App, index: &Signal<usize>) -> bool {
    let row_index = index.get();
    app.rows
        .with(|rows| rows.get(row_index).and_then(|row| row.item_index))
        .is_some_and(|item| app.selection.get() == item)
}

/// What every result shares: its selected look, and the pointer picking it.
fn option_row(app: Rc<App>, index: Signal<usize>) -> View {
    let (a11y_app, a11y_index) = (app.clone(), index.clone());
    let (style_app, style_index) = (app.clone(), index.clone());
    let (edge_app, edge_index) = (app.clone(), index.clone());
    row()
        .role(Role::ListBoxOption)
        .selected_when(move || is_selected(&a11y_app, &a11y_index))
        .relative()
        .w_full()
        .items_center()
        .reactive_style(move || {
            if !is_selected(&style_app, &style_index) {
                Styles::new().font_weight(500)
            } else if style_app.panel_open.get() {
                Styles::new().font_weight(500).bg(theme::wash())
            } else {
                Styles::new().font_weight(600).bg(tok::SELECTION_ITEM)
            }
        })
        .on_event(move |cx| {
            if cx.phase == EventPhase::Capture {
                return;
            }
            match &cx.event {
                InputEvent::PointerMove { .. } => {
                    if app.pointer_moved()
                        && let Some(item_index) = item_index_at(&app, &index)
                    {
                        app.select_hover(item_index);
                    }
                }
                InputEvent::PointerDown {
                    button: PointerButton::Primary,
                    ..
                } => {
                    if let Some(item_index) = item_index_at(&app, &index) {
                        app.click_item(item_index);
                    }
                    cx.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
        })
        .child(
            div()
                .absolute()
                .left(0.)
                .top(0.)
                .bottom(0.)
                .w(3.)
                .bg(tok::ACCENT)
                .pointer_events(false)
                .reactive_style(move || {
                    if is_selected(&edge_app, &edge_index) && !edge_app.panel_open.get() {
                        Styles::new()
                    } else {
                        Styles::new().hidden()
                    }
                }),
        )
}

fn item_row(app: Rc<App>, index: Signal<usize>) -> View {
    let (icon_app, icon_index) = (app.clone(), index.clone());
    let build_app = app.clone();
    let icon_view = switch(
        move || {
            item_at(&icon_app, &icon_index, |item| {
                (item.icon.clone(), item.kind)
            })
        },
        move |icon, _| match icon {
            Some((icon, kind)) => item_icon(&build_app, icon, kind),
            None => div(),
        },
    )
    .size(28., 28.)
    .shrink_0();
    let (title_app, title_index) = (app.clone(), index.clone());
    let (label_app, label_index) = (app.clone(), index.clone());
    let (pin_app, pin_index) = (app.clone(), index.clone());
    option_row(app, index)
        .h(ITEM_HEIGHT)
        .px(16.)
        .gap(12.)
        .child(icon_view)
        .child(
            text_signal(move || {
                item_at(&title_app, &title_index, |item| item.title.clone()).unwrap_or_default()
            })
            .grow()
            .flex_basis(0.)
            .min_w(0.)
            .truncate(),
        )
        .child(
            text_signal(move || {
                let view = label_app.view.get();
                item_at(&label_app, &label_index, |item| row_label(view, item)).unwrap_or_default()
            })
            .max_w(300.)
            .shrink_0()
            .truncate()
            .text_size(12.)
            .font_weight(400)
            .text_color(tok::TEXT_SECONDARY),
        )
        .child_when(
            move || {
                item_at(&pin_app, &pin_index, |item| {
                    pin_app.with_clip(item, |clip| clip.pinned)
                })
                .flatten()
                .unwrap_or(false)
                .then_some(())
            },
            |(), _| mark(Mark::Pin, 14.).text_color(tok::ACCENT),
        )
}

/// What tells a row from its neighbours: its kind among mixed results, else
/// where it is. Clips and snippets have their preview for that.
fn row_label(view: ModelView, item: &Item) -> String {
    match view {
        ModelView::Root => item.kind.to_owned(),
        ModelView::Files => item.subtitle.clone(),
        ModelView::Windows => {
            let name = item.subtitle.rsplit(['\\', '/']).next();
            name.unwrap_or_default().to_owned()
        }
        ModelView::Clipboard | ModelView::Snippets => String::new(),
    }
}

fn answer_row(app: Rc<App>, index: Signal<usize>) -> View {
    let half = |value: fn(&Item) -> String, label: &'static str| {
        let (app, index) = (app.clone(), index.clone());
        column()
            .grow()
            .flex_basis(0.)
            .min_w(0.)
            .px(16.)
            .gap(6.)
            .items_center()
            .justify_center()
            .child(
                text_signal(move || item_at(&app, &index, value).unwrap_or_default())
                    .max_w_percent(100.)
                    .truncate()
                    .text_size(26.)
                    .font_weight(600)
                    .letter_spacing(-0.6),
            )
            .child(
                text(label)
                    .text_size(12.)
                    .font_weight(400)
                    .text_color(tok::TEXT_SECONDARY),
            )
    };
    let expression = half(|item| item.subtitle.clone(), "Expression");
    let result = half(|item| item.title.clone(), "Result");
    option_row(app, index)
        .h(ANSWER_HEIGHT)
        .child(expression)
        .child(
            div()
                .size(1., ANSWER_HEIGHT)
                .shrink_0()
                .bg(tok::BORDER_SUBTLE),
        )
        .child(result)
}

fn tile(tone: Tone, icon: View) -> View {
    div()
        .size(28., 28.)
        .shrink_0()
        .rounded(8.)
        .items_center()
        .justify_center()
        .bg(tone.fill())
        .text_color(tone.ink())
        .child(icon)
}

pub fn glyph_tile(glyph: Glyph) -> View {
    let icon = match icons::glyph_svg(glyph) {
        Some(source) => svg("", source).size(16., 16.).accessible_hidden(),
        None => div(),
    };
    tile(icons::glyph_tone(glyph), icon)
}

fn item_icon(app: &Rc<App>, icon: Icon, kind: &str) -> View {
    match icon {
        Icon::Glyph(glyph) => glyph_tile(glyph),
        Icon::Shell(name) => {
            if let Err(e) = app.icons.request(&name) {
                app.add_startup_error(format!("Icons: {e}"));
            }
            shell_icon(app.clone(), name, fallback_glyph(kind))
        }
    }
}

fn shell_icon(app: Rc<App>, name: String, fallback: Glyph) -> View {
    let select_app = app.clone();
    let select_name = name.clone();
    switch(
        move || select_app.icons.get(&select_name).is_some(),
        move |loaded, _| {
            if loaded && let Some(source) = app.icons.get(&name) {
                let cache = app.icons.clone();
                let load_name = name.clone();
                image_signal("", move || {
                    cache.get(&load_name).unwrap_or_else(|| source.clone())
                })
                .size(28., 28.)
                .shrink_0()
            } else {
                glyph_tile(fallback)
            }
        },
    )
    .size(28., 28.)
    .shrink_0()
}

fn fallback_glyph(kind: &str) -> Glyph {
    match kind {
        "File" => Glyph::File,
        "Folder" => Glyph::Folder,
        "Command" => Glyph::Command,
        "Quicklink" => Glyph::Link,
        "Web Search" | "Web search" => Glyph::Globe,
        "Script" => Glyph::Terminal,
        "Snippet" => Glyph::Snippet,
        "Clipboard" => Glyph::Clipboard,
        "Window" => Glyph::Window,
        "Calculator" => Glyph::Calculator,
        "Application" => Glyph::Window,
        _ => Glyph::Command,
    }
}

/// The selected clip or snippet in full, beside their lists.
fn preview(app: Rc<App>) -> View {
    let select_app = app.clone();
    switch(
        move || {
            let view = select_app.view.get();
            let shows = matches!(view, ModelView::Clipboard | ModelView::Snippets)
                && !select_app.rows.with(Vec::is_empty);
            shows.then_some(view)
        },
        move |view, _| match view {
            Some(ModelView::Clipboard) => {
                preview_panel(app.clone(), "Clipboard", true).child(clip_details(app.clone()))
            }
            Some(_) => preview_panel(app.clone(), "Snippet", false),
            None => div().w(0.),
        },
    )
}

fn preview_panel(app: Rc<App>, title: &str, mono: bool) -> View {
    let text_app = app.clone();
    let body = text_signal(move || text_app.preview_text())
        .w_full()
        .text_wrap(true)
        .selectable(true)
        .line_height(21.);
    let body = if mono {
        body.font_family(tok::FONT_MONO).text_size(13.)
    } else {
        body.text_size(14.)
    };
    column()
        .w(PREVIEW_WIDTH)
        .h_full()
        .shrink_0()
        .border_edges(Insets {
            top: 0.,
            right: 0.,
            bottom: 0.,
            left: 1.,
        })
        .border_color(tok::BORDER_SUBTLE)
        .child(caption_row(title, 16.))
        .child(
            div()
                .relative()
                .w_full()
                .grow()
                .min_h(0.)
                .child(
                    scroll(app.preview_offset.clone())
                        .w_full()
                        .h_full()
                        .px(16.)
                        .pt(2.)
                        .pb(12.)
                        .scrollbar_style(rail())
                        .child(body),
                )
                .child(veil()),
        )
}

fn clip_details(app: Rc<App>) -> View {
    let detail = |label: &'static str, value: fn(&snap_core::clipboard::Clip) -> String| {
        let app = app.clone();
        column().w_full().shrink_0().child(rule()).child(
            row()
                .w_full()
                .h(33.)
                .items_center()
                .justify_between()
                .text_size(13.)
                .child(text(label).text_color(tok::TEXT_SECONDARY))
                .child(
                    text_signal(move || {
                        app.with_selected(|item| app.with_clip(item, value))
                            .flatten()
                            .unwrap_or_default()
                    })
                    .font_weight(600),
                ),
        )
    };
    column()
        .w_full()
        .px(16.)
        .pb(6.)
        .shrink_0()
        .child(detail("Copied", |clip| relative_age(clip.at, now_secs())))
        .child(detail("Characters", |clip| {
            clip.text.chars().count().to_string()
        }))
        .child(detail("Pinned", |clip| {
            if clip.pinned { "Yes" } else { "No" }.to_owned()
        }))
}

/// The selected item's actions over the panel; a press beside them closes it.
fn actions_menu(app: Rc<App>) -> View {
    let close_app = app.clone();
    let select_app = app.clone();
    let query_app = app.clone();
    let key_app = app.clone();
    let mount_app = app.clone();
    let panel_query = app.panel_query.clone();
    div()
        .absolute()
        .left(0.)
        .top(0.)
        .right(0.)
        .bottom(0.)
        .on_event(move |cx| {
            if cx.phase != EventPhase::Capture
                && let InputEvent::PointerDown { .. } = cx.event
            {
                close_app.close_panel();
                cx.prevent_default();
                cx.stop_propagation();
            }
        })
        .child(
            column()
                .absolute()
                .right(8.)
                .bottom(8.)
                .w(288.)
                .rounded(12.)
                .border(1.)
                .border_color(tok::BORDER_SUBTLE)
                .bg(tok::SURFACE_RAISED)
                .shadow(tok::SHADOW_LG)
                .on_event(|cx| {
                    if cx.phase != EventPhase::Capture
                        && let InputEvent::PointerDown { .. } = cx.event
                    {
                        cx.stop_propagation();
                    }
                })
                .child(caption_row("Actions", 16.))
                .child(switch(
                    move || {
                        (
                            select_app.panel_actions.get(),
                            query_app.panel_query.with(|query| query.trim().is_empty()),
                        )
                    },
                    move |(actions, whole), _| action_list(app.clone(), actions, whole),
                ))
                .child(rule().mt(6.))
                .child(
                    row().w_full().h(40.).px(16.).items_center().child(
                        field("Search actions", panel_query, 13.)
                            .placeholder("Search actions…")
                            .on_event(move |cx| key_app.on_key(cx))
                            .on_mount(move |handle: NodeHandle| {
                                *mount_app.panel_field.borrow_mut() = Some(handle.clone());
                                handle.focus();
                            }),
                    ),
                ),
        )
}

/// Whether running it loses something the launcher can't bring back.
fn destroys(effect: &Effect) -> bool {
    matches!(
        effect,
        Effect::DeleteClip(_) | Effect::ClearClips | Effect::System(SystemCommand::EmptyRecycleBin)
    )
}

fn action_list(app: Rc<App>, actions: Rc<[Action]>, whole: bool) -> View {
    if actions.is_empty() {
        return row()
            .w_full()
            .h(ACTION_HEIGHT)
            .px(16.)
            .items_center()
            .child(
                text("No results")
                    .text_size(13.)
                    .text_color(tok::TEXT_SECONDARY),
            );
    }
    // Only the whole list has them last; a search orders by how well they match.
    let split = whole
        .then(|| actions.iter().position(|action| destroys(&action.effect)))
        .flatten()
        .filter(|index| *index > 0);
    let mut list = column().role(Role::ListBox).w_full().px(6.);
    for (index, action) in actions.iter().enumerate() {
        if split == Some(index) {
            list = list.child(rule().my(6.));
        }
        list = list.child(action_row(app.clone(), index, action));
    }
    list
}

fn action_row(app: Rc<App>, index: usize, action: &Action) -> View {
    let selected = {
        let app = app.clone();
        move || app.panel_selection.get() == index
    };
    let (a11y_selected, key_selected) = (selected.clone(), selected.clone());
    row()
        .role(Role::ListBoxOption)
        .selected_when(a11y_selected)
        .w_full()
        .h(ACTION_HEIGHT)
        .px(10.)
        .gap(10.)
        .items_center()
        .rounded(8.)
        .text_size(13.)
        .text_color(if destroys(&action.effect) {
            tok::DANGER
        } else {
            tok::TEXT_PRIMARY
        })
        .reactive_style(move || {
            if selected() {
                Styles::new().font_weight(600).bg(tok::SELECTION_ITEM)
            } else {
                Styles::new().font_weight(500)
            }
        })
        .on_event(move |cx| {
            if cx.phase == EventPhase::Capture {
                return;
            }
            match &cx.event {
                InputEvent::PointerMove { .. } => {
                    if app.pointer_moved() {
                        app.select_panel_hover(index);
                    }
                }
                InputEvent::PointerDown {
                    button: PointerButton::Primary,
                    ..
                } => {
                    app.click_panel_action(index);
                    cx.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
        })
        .child(mark(icons::effect_mark(&action.effect, &action.title), 16.))
        .child(
            text(action.title.clone())
                .grow()
                .flex_basis(0.)
                .min_w(0.)
                .truncate(),
        )
        .child_when(
            move || key_selected().then_some(()),
            |(), _| key_cap(mark(Mark::Enter, 12.)),
        )
}

pub fn key_cap(content: View) -> View {
    row()
        .h(20.)
        .min_w(20.)
        .px(4.)
        .shrink_0()
        .items_center()
        .justify_center()
        .rounded(5.)
        .border(1.)
        .border_color(tok::BORDER_SUBTLE)
        .text_size(11.)
        .font_weight(500)
        .text_color(tok::TEXT_SECONDARY)
        .child(content)
}

fn action_bar(app: Rc<App>) -> View {
    let select_app = app.clone();
    let button_app = app.clone();
    glass(row())
        .h(BAR_HEIGHT)
        .pl(14.)
        .pr(8.)
        .gap(12.)
        .items_center()
        .child(bar_icon(app.clone()))
        .child(bar_text(app))
        .child(switch(
            move || select_app.with_selected(|_| ()).is_some(),
            move |any, _| {
                if any {
                    bar_actions(button_app.clone())
                } else {
                    escape_hint(button_app.clone())
                }
            },
        ))
}

#[derive(Clone, PartialEq)]
enum BarIcon {
    Error,
    Item(Icon, &'static str),
    View(ModelView),
}

fn bar_icon(app: Rc<App>) -> View {
    let select_app = app.clone();
    switch(
        move || {
            if select_app.status.with(Option::is_some) {
                BarIcon::Error
            } else if let Some((icon, kind)) =
                select_app.with_selected(|item| (item.icon.clone(), item.kind))
            {
                BarIcon::Item(icon, kind)
            } else {
                BarIcon::View(select_app.view.get())
            }
        },
        move |icon, _| match icon {
            BarIcon::Error => tile(Tone::Neutral, mark(Mark::Alert, 16.)).text_color(tok::DANGER),
            BarIcon::Item(icon, kind) => item_icon(&app, icon, kind),
            BarIcon::View(view) => glyph_tile(match view {
                ModelView::Root | ModelView::Files => Glyph::Search,
                ModelView::Clipboard => Glyph::Clipboard,
                ModelView::Windows => Glyph::Window,
                ModelView::Snippets => Glyph::Snippet,
            }),
        },
    )
}

/// What the bar says: a failure and its reason, else the selected item.
fn bar_lines(app: &App) -> (String, String) {
    if let Some(status) = app.status.get() {
        return match status.split_once(": ") {
            Some((what, why)) => (what.to_owned(), why.to_owned()),
            None => (status, String::new()),
        };
    }
    let selected = app.with_selected(|item| {
        // A Store app has a shell name in place of a path: nothing to read.
        let path = !item.subtitle.is_empty() && !item.subtitle.starts_with("shell:");
        let detail = if path { &item.subtitle } else { item.kind };
        (item.title.clone(), detail.to_owned())
    });
    match selected {
        Some(lines) => lines,
        None => {
            let name = match app.view.get() {
                ModelView::Root => "Search",
                view => view_name(view),
            };
            (name.to_owned(), "0 results".to_owned())
        }
    }
}

fn bar_text(app: Rc<App>) -> View {
    let title_app = app.clone();
    let style_app = app.clone();
    column()
        .role(Role::Status)
        .live(Live::Polite)
        .grow()
        .flex_basis(0.)
        .min_w(0.)
        .child(
            text_signal(move || bar_lines(&title_app).0)
                .w_full()
                .truncate()
                .text_size(13.)
                .line_height(18.)
                .font_weight(600)
                .reactive_style(move || {
                    if style_app.status.with(Option::is_some) {
                        Styles::new().text_color(tok::DANGER)
                    } else {
                        Styles::new()
                    }
                }),
        )
        .child(
            text_signal(move || bar_lines(&app).1)
                .w_full()
                .truncate()
                .text_size(12.)
                .line_height(16.)
                .text_color(tok::TEXT_SECONDARY),
        )
}

fn bar_button(app: Rc<App>, run: fn(&App)) -> View {
    button()
        .flex_row()
        .h(38.)
        .py(0.)
        .items_center()
        .shrink_0()
        .border(0.)
        .rounded(10.)
        .text_size(13.)
        .font_weight(600)
        .on_click(move || run(&app))
}

fn bar_actions(app: Rc<App>) -> View {
    let title_app = app.clone();
    let style_app = app.clone();
    row()
        .shrink_0()
        .gap(6.)
        .items_center()
        .child(
            bar_button(app.clone(), App::toggle_panel)
                .px(8.)
                .gap(6.)
                .bg(CLEAR)
                .hover(|style| style.bg(theme::wash()))
                .text_color(tok::TEXT_PRIMARY)
                .child(text("Actions"))
                .child(key_cap(text("Ctrl")))
                .child(key_cap(text("K"))),
        )
        .child(
            bar_button(app, App::run_enter)
                .pl(14.)
                .pr(10.)
                .gap(10.)
                .bg(tok::ACCENT)
                .hover(|style| style.bg(tok::ACCENT_HOVER))
                .text_color(tok::ACCENT_TEXT)
                .reactive_style(move || {
                    // An actions search nothing matches.
                    if style_app.enter_title().is_some() {
                        Styles::new()
                    } else {
                        Styles::new().hidden()
                    }
                })
                .child(text_signal(move || {
                    title_app.enter_title().unwrap_or_default()
                }))
                .child(
                    key_cap(mark(Mark::Enter, 12.))
                        .text_color(tok::ACCENT_TEXT)
                        .border_color(tok::ACCENT_TEXT),
                ),
        )
}

/// With nothing to run, what Escape does.
fn escape_hint(app: Rc<App>) -> View {
    let label_app = app.clone();
    bar_button(app, App::escape)
        .px(8.)
        .gap(6.)
        .bg(CLEAR)
        .hover(|style| style.bg(theme::wash()))
        .text_color(tok::TEXT_SECONDARY)
        .child(text_signal(move || {
            if !label_app.query.with(String::is_empty) {
                "Clear"
            } else if label_app.view.get() == ModelView::Root {
                "Close"
            } else {
                "Back"
            }
            .to_owned()
        }))
        .child(key_cap(text("Esc")))
}

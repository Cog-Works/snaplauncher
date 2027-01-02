use std::{rc::Rc, sync::Arc};

use snap_core::{
    engine::relative_age,
    model::{Action, Effect, Glyph, Icon, Item, SystemCommand, View as ModelView},
};
use zgx::{
    canvas::Canvas,
    compose::{
        NodeHandle, ScrollbarStyle, VariableHeights, View, button, canvas, column, component, div,
        image_signal, row, scroll, svg, switch, switch_or_none, text, text_area, text_input,
        text_signal, variable_virtual_list,
    },
    image::ImageData,
    input::{EventPhase, InputEvent, PointerButton},
    reactive::Signal,
    scene::{Color, Insets, Rect},
    semantics::{Live, Role},
    style::{ObjectFit, Styled, Styles},
    svg::SvgData,
    theme::tok,
};

use crate::{
    app::{
        ANSWER_HEIGHT, App, BAR_HEIGHT, GAP, HEADER_HEIGHT, ITEM_HEIGHT, RADIUS, Row, ScriptPhase,
        ScriptRun, now_secs, view_name,
    },
    i18n::{t, t_args},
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
        .text_size(theme::text_size(14.))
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

/// Grain over the glass: what tells frosted glass from a plain blur.
pub fn grain() -> View {
    canvas(|(width, height)| {
        let mut drawing = Canvas::new();
        if let Some(image) = icons::grain_image() {
            let tile = icons::GRAIN_SIZE as f32;
            drawing.image_pattern(
                image,
                Rect::new(0., 0., tile, tile),
                (true, true),
                Rect::new(0., 0., width, height),
                1.,
            );
        }
        drawing
    })
    .absolute()
    .left(0.)
    .top(0.)
    .right(0.)
    .bottom(0.)
    .opacity(theme::grain())
    .pointer_events(false)
    .accessible_hidden()
}

/// The glow and the dots in a panel's bottom corners, for a panel `width` across.
pub fn corners(width: f32) -> View {
    let layer = |source: Option<Arc<SvgData>>, color| {
        source
            .map_or_else(div, |source| svg("", source))
            .absolute()
            .left(0.)
            .bottom(0.)
            .size(width, icons::CORNERS_HEIGHT * width / width.max(1.))
            .text_color(color)
    };
    div()
        .absolute()
        .left(0.)
        .top(0.)
        .right(0.)
        .bottom(0.)
        .child(layer(icons::glow_svg(width), theme::glow()))
        .child(layer(icons::dots_svg(width), theme::dots()))
        .pointer_events(false)
        .accessible_hidden()
}

fn glass(view: View) -> View {
    view.w_full()
        .shrink_0()
        .rounded(RADIUS)
        .relative()
        .border(1.)
        .border_color(theme::edge())
        .bg(theme::glass())
        .overflow_hidden()
        .child(grain())
}

fn panel(app: Rc<App>) -> View {
    let open_app = app.clone();
    let panel_height = (app.window_height - GAP - BAR_HEIGHT).max(0.);
    glass(column())
        .h(panel_height)
        .child(corners(app.window_width - 2.))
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
        .text_size(theme::text_size(11.))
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
    caption_line(inset).child(caption(text(t(title).to_uppercase())))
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
                .accessible_label(t("Back"))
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
            text_signal(move || t(view_name(title_app.view.get())))
                .text_size(theme::text_size(17.))
                .font_weight(600)
                .letter_spacing(-0.3),
        )
        .child(div().size(1., 20.).bg(tok::BORDER_SUBTLE))
}

/// A bare field on the glass, its caret in the accent.
fn field(label: impl Into<String>, value: Signal<String>, size: f32) -> View {
    let label = label.into();
    component(move |cx| {
        let theme = cx.theme();
        text_input(label, value)
            .grow()
            .min_w(0.)
            .px(0.)
            .text_size(theme::text_size(size))
            .bg(CLEAR)
            .border(0.)
            .rounded(0.)
            .hover(|style| style.bg(CLEAR).border(0.))
            .focus(|style| style.bg(CLEAR).border(0.).outline(0., CLEAR))
            .caret_color_when(move || Some(theme.color(tok::ACCENT)))
    })
}

/// What the search field is called to assistive technology for the active view.
fn search_field_label(app: &App) -> String {
    match app.view.get() {
        ModelView::Script => app
            .script
            .with(|run| {
                run.as_deref().and_then(|run| match &run.phase {
                    ScriptPhase::Asking => {
                        run.script.arguments.get(run.values.len()).map(|argument| {
                            t_args(
                                "Argument {n}: {placeholder}",
                                &[
                                    ("n", &(run.values.len() + 1).to_string()),
                                    ("placeholder", &argument.placeholder),
                                ],
                            )
                        })
                    }
                    _ => None,
                })
            })
            .unwrap_or_else(|| t("Script output")),
        ModelView::Prompt => {
            let placeholder = app.prompt_placeholder();
            if placeholder.trim().is_empty() {
                t("Prompt")
            } else {
                placeholder
            }
        }
        _ => t("Search"),
    }
}

fn search_field(app: Rc<App>) -> View {
    let placeholder_app = app.clone();
    let key_app = app.clone();
    let mount_app = app.clone();
    let hidden_app = app.clone();
    let label_app = app.clone();
    field(t("Search"), app.query.clone(), 16.)
        .accessible_label_when(move || search_field_label(&label_app))
        .placeholder_when(move || {
            let view = placeholder_app.view.get();
            if view == ModelView::Script {
                return placeholder_app.script.with(|run| {
                    run.as_deref()
                        .and_then(|run| match &run.phase {
                            ScriptPhase::Asking => run.script.arguments.get(run.values.len()),
                            _ => None,
                        })
                        .map(|argument| argument.placeholder.clone())
                        .unwrap_or_default()
                });
            }
            t(match view {
                ModelView::Root => "Search for apps and commands…",
                ModelView::Clipboard => "Search clipboard history…",
                ModelView::Files => "Search files…",
                ModelView::Windows => "Search windows…",
                ModelView::Snippets => "Search snippets…",
                ModelView::Emoji => "Search emoji and symbols…",
                ModelView::Prompt => return placeholder_app.prompt_placeholder(),
                ModelView::Script => "",
                ModelView::Processes => "Search processes…",
                ModelView::CalcHistory => "Search calculator history…",
                ModelView::Timers => "Filter timers…",
                ModelView::Notes => "Search notes…",
                ModelView::ColorPicker => "Move the pointer to pick a color",
            })
        })
        .on_event(move |cx| key_app.on_key(cx))
        .on_mount(move |handle: NodeHandle| {
            *mount_app.field.borrow_mut() = Some(handle.clone());
            handle.focus();
        })
        .reactive_style(move || {
            let multiline =
                hidden_app.view.get() == ModelView::Prompt && hidden_app.prompt_multiline();
            if multiline {
                Styles::new().hidden()
            } else {
                Styles::new()
            }
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResultsKind {
    Script,
    Prompt,
    Empty,
    List,
}

fn results(app: Rc<App>) -> View {
    let select_app = app.clone();
    div()
        .relative()
        .grow()
        .min_w(0.)
        .child(
            switch(
                move || {
                    let view = select_app.view.get();
                    if view == ModelView::Script {
                        ResultsKind::Script
                    } else if view == ModelView::Prompt {
                        ResultsKind::Prompt
                    } else if select_app.rows.with(Vec::is_empty) {
                        ResultsKind::Empty
                    } else {
                        ResultsKind::List
                    }
                },
                move |kind, _| match kind {
                    ResultsKind::Script => script_results(app.clone()),
                    ResultsKind::Prompt => prompt_results(app.clone()),
                    ResultsKind::Empty => no_results(app.clone()),
                    ResultsKind::List => result_list(app.clone()),
                },
            )
            .w_full()
            .h_full(),
        )
        .child(veil())
}

fn empty_title(app: &App) -> String {
    if app.query.with(|query| query.trim().is_empty()) {
        t("Nothing here yet")
    } else {
        t("No results")
    }
}

fn empty_detail(app: &App) -> String {
    let (what, empty) = match app.view.get() {
        ModelView::Root => ("results", "Type to search."),
        ModelView::Clipboard => ("clips", "Text you copy shows up here."),
        ModelView::Files => ("files", "Type to search your files."),
        ModelView::Windows => ("windows", "No other windows are open."),
        ModelView::Snippets => ("snippets", "Add snippets in Settings."),
        ModelView::Emoji => ("symbols", "No emoji found."),
        ModelView::Script => ("outputs", "Script output appears here."),
        ModelView::Prompt => ("inputs", "Enter a value."),
        ModelView::Processes => ("processes", "No processes found."),
        ModelView::CalcHistory => ("calculations", "Your calculator history appears here."),
        ModelView::Timers => ("timers", "No active timers"),
        ModelView::Notes => ("notes", "No quick notes yet"),
        ModelView::ColorPicker => ("colors", "Move the pointer to pick a color"),
    };
    app.query.with(|query| match query.trim() {
        "" => t(empty),
        query => t_args(
            "No {what} match “{query}”.",
            &[("what", &t(what)), ("query", query)],
        ),
    })
}

fn no_results(app: Rc<App>) -> View {
    let title_app = app.clone();
    let detail_app = app.clone();
    let a11y_app = app;
    column()
        .w_full()
        .h_full()
        .gap(4.)
        .items_center()
        .justify_center()
        .accessible_label_when(move || {
            let title = empty_title(&a11y_app);
            let detail = empty_detail(&a11y_app);
            t_args(
                "{title}. {detail}",
                &[("title", &title), ("detail", &detail)],
            )
        })
        .child(tile(Tone::Neutral, mark(Mark::Search, 16.)))
        .child(
            text_signal(move || empty_title(&title_app))
                .mt(8.)
                .text_size(theme::text_size(16.))
                .font_weight(600)
                .letter_spacing(-0.4),
        )
        .child(
            text_signal(move || empty_detail(&detail_app))
                .max_w(420.)
                .truncate()
                .text_size(theme::text_size(13.))
                .text_color(tok::TEXT_SECONDARY),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptStage {
    Asking,
    Running,
    Done,
}

fn script_stage(app: &App) -> ScriptStage {
    app.script
        .with(|run| match run.as_deref().map(|run| &run.phase) {
            Some(ScriptPhase::Asking) | None => ScriptStage::Asking,
            Some(ScriptPhase::Running { .. }) => ScriptStage::Running,
            Some(ScriptPhase::Done { .. }) => ScriptStage::Done,
        })
}

fn script_output(app: &App) -> String {
    app.script.with(|run| match run.as_deref() {
        Some(ScriptRun {
            phase: ScriptPhase::Done { text, .. },
            ..
        }) => text.clone(),
        _ => String::new(),
    })
}

fn script_detail(app: &App) -> String {
    app.script.with(|run| {
        let Some(run) = run.as_deref() else {
            return String::new();
        };
        match &run.phase {
            ScriptPhase::Asking => t_args(
                "Argument {n} of {m}",
                &[
                    ("n", &(run.values.len() + 1).to_string()),
                    ("m", &run.script.arguments.len().to_string()),
                ],
            ),
            ScriptPhase::Running { .. } => t("Running…"),
            ScriptPhase::Done { code, .. } => match code {
                None | Some(0) => t("Finished"),
                Some(code) => t_args("Exit code {code}", &[("code", &code.to_string())]),
            },
        }
    })
}

fn script_button_label(app: &App) -> &'static str {
    app.script.with(|run| {
        let Some(run) = run.as_deref() else {
            return "";
        };
        match &run.phase {
            ScriptPhase::Asking => {
                if run.values.len() + 1 >= run.script.arguments.len() {
                    "Run"
                } else {
                    "Next"
                }
            }
            ScriptPhase::Done { .. } => "Copy Output",
            ScriptPhase::Running { .. } => "",
        }
    })
}

fn script_live_text(app: &App) -> String {
    app.script.with(|run| match run.as_deref() {
        Some(ScriptRun {
            phase: ScriptPhase::Running { text },
            ..
        }) => text.clone(),
        _ => String::new(),
    })
}

fn prompt_results(app: Rc<App>) -> View {
    let title_app = app.clone();
    let hint_app = app.clone();
    let hint_style_app = app.clone();
    let values_select_app = app.clone();
    let values_build_app = app.clone();
    let text_app = app.clone();
    let area_app = app.clone();
    column()
        .w_full()
        .h_full()
        .px(16.)
        .pt(12.)
        .pb(8.)
        .gap(10.)
        .child(
            text_signal(move || t(&title_app.prompt_title()))
                .shrink_0()
                .text_size(theme::text_size(16.))
                .font_weight(600),
        )
        .child(
            text_signal(move || t(&hint_app.prompt_hint()))
                .shrink_0()
                .text_wrap(true)
                .text_size(theme::text_size(13.))
                .text_color(tok::TEXT_SECONDARY)
                .reactive_style(move || {
                    if hint_style_app.prompt_hint().is_empty() {
                        Styles::new().hidden()
                    } else {
                        Styles::new()
                    }
                }),
        )
        .child(
            switch_or_none(
                move || values_select_app.prompt_answers().len(),
                move |count, _| {
                    if count == 0 {
                        return None;
                    }
                    let values = values_build_app.prompt_answers();
                    let mut list = column().w_full().shrink_0().gap(4.);
                    for (label, value) in values.into_iter().take(count) {
                        list = list.child(
                            row()
                                .w_full()
                                .gap(8.)
                                .items_center()
                                .child(
                                    text(label)
                                        .shrink_0()
                                        .text_size(theme::text_size(12.))
                                        .font_weight(500)
                                        .text_color(tok::TEXT_SECONDARY),
                                )
                                .child(
                                    text(value)
                                        .grow()
                                        .flex_basis(0.)
                                        .min_w(0.)
                                        .truncate()
                                        .text_size(theme::text_size(14.)),
                                ),
                        );
                    }
                    Some(list)
                },
            )
            .w_full()
            .shrink_0(),
        )
        .child(
            switch(
                move || text_app.prompt_multiline(),
                move |multiline, _| {
                    if multiline {
                        let mount = app.clone();
                        let label_app = app.clone();
                        let placeholder = label_app.prompt_placeholder();
                        let label = if placeholder.trim().is_empty() {
                            t("Prompt text")
                        } else {
                            placeholder
                        };
                        div().w_full().h_full().child(
                            text_area(label, area_app.prompt_text.clone())
                                .accessible_label_when(move || {
                                    let placeholder = label_app.prompt_placeholder();
                                    if placeholder.trim().is_empty() {
                                        t("Prompt text")
                                    } else {
                                        placeholder
                                    }
                                })
                                .placeholder(area_app.prompt_placeholder())
                                .w_full()
                                .h_full()
                                .px(10.)
                                .py(8.)
                                .rounded(10.)
                                .text_size(theme::text_size(14.))
                                .line_height(21.)
                                .bg(CLEAR)
                                .border(1.)
                                .border_color(tok::BORDER_STRONG)
                                .on_mount(move |handle: NodeHandle| {
                                    *mount.prompt_field.borrow_mut() = Some(handle.clone());
                                    handle.focus();
                                }),
                        )
                    } else {
                        div().w_full().h_full()
                    }
                },
            )
            .w_full()
            .grow()
            .min_h(0.),
        )
}

fn script_results(app: Rc<App>) -> View {
    let values_select_app = app.clone();
    let values_build_app = app.clone();
    let stage_select_app = app.clone();
    let stage_build_app = app;
    column()
        .w_full()
        .h_full()
        .px(16.)
        .pt(12.)
        .pb(8.)
        .gap(10.)
        .child(
            switch_or_none(
                move || {
                    values_select_app
                        .script
                        .with(|run| run.as_ref().map_or(0, |run| run.values.len()))
                },
                move |count, _| {
                    if count == 0 {
                        return None;
                    }
                    let values = values_build_app.script.with_untracked(|run| {
                        let Some(run) = run.as_deref() else {
                            return Vec::new();
                        };
                        run.script
                            .arguments
                            .iter()
                            .zip(&run.values)
                            .take(count)
                            .map(|(argument, value)| (argument.placeholder.clone(), value.clone()))
                            .collect::<Vec<_>>()
                    });
                    let mut list = column().w_full().shrink_0().gap(4.);
                    for (placeholder, value) in values {
                        list = list.child(
                            row()
                                .w_full()
                                .gap(8.)
                                .items_center()
                                .child(
                                    text(placeholder)
                                        .shrink_0()
                                        .text_size(theme::text_size(12.))
                                        .font_weight(500)
                                        .text_color(tok::TEXT_SECONDARY),
                                )
                                .child(
                                    text(value)
                                        .grow()
                                        .flex_basis(0.)
                                        .min_w(0.)
                                        .truncate()
                                        .text_size(theme::text_size(14.)),
                                ),
                        );
                    }
                    Some(list)
                },
            )
            .w_full()
            .shrink_0(),
        )
        .child(
            switch(
                move || script_stage(&stage_select_app),
                move |stage, _| match stage {
                    ScriptStage::Asking => div().w_full().h_full(),
                    ScriptStage::Running => {
                        let live_app = stage_build_app.clone();
                        column()
                            .w_full()
                            .h_full()
                            .gap(6.)
                            .child(
                                text(t("Running…"))
                                    .shrink_0()
                                    .text_size(theme::text_size(13.))
                                    .text_color(tok::TEXT_SECONDARY),
                            )
                            .child(
                                div()
                                    .relative()
                                    .w_full()
                                    .grow()
                                    .min_h(0.)
                                    .child(
                                        scroll(stage_build_app.preview_offset.clone())
                                            .accessible_label(t("Script output"))
                                            .w_full()
                                            .h_full()
                                            .scrollbar_style(rail())
                                            .child(
                                                text_signal(move || script_live_text(&live_app))
                                                    .w_full()
                                                    .text_wrap(true)
                                                    .selectable(true)
                                                    .line_height(21.)
                                                    .text_size(theme::text_size(14.)),
                                            ),
                                    )
                                    .child(veil()),
                            )
                    }
                    ScriptStage::Done => {
                        let output_app = stage_build_app.clone();
                        div()
                            .relative()
                            .w_full()
                            .h_full()
                            .child(
                                scroll(stage_build_app.preview_offset.clone())
                                    .accessible_label(t("Script output"))
                                    .w_full()
                                    .h_full()
                                    .scrollbar_style(rail())
                                    .child(
                                        text_signal(move || script_output(&output_app))
                                            .w_full()
                                            .text_wrap(true)
                                            .selectable(true)
                                            .line_height(21.)
                                            .text_size(theme::text_size(14.)),
                                    ),
                            )
                            .child(veil())
                    }
                },
            )
            .w_full()
            .grow()
            .min_h(0.),
        )
}

// Key by result position so a header moving above a row doesn't change
// its keyboard, pointer or accessibility index.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Slot {
    Header(usize),
    Item(usize),
    Answer(usize),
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
            key_app.rows.with_untracked(|rows| match rows[index] {
                Row::Header(_) => Slot::Header(index),
                Row::Item(item) => Slot::Item(item),
                Row::Answer(item) => Slot::Answer(item),
            })
        },
        move |_, slot, _| match slot {
            Slot::Header(index) => section_row(app.clone(), index),
            Slot::Item(index) => item_row(app.clone(), index),
            Slot::Answer(index) => answer_row(app.clone(), index),
        },
    )
    .role(Role::ListBox)
    .accessible_label(t("Results"))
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

fn section_row(app: Rc<App>, index: usize) -> View {
    caption_line(16.).child(caption(text_signal(move || {
        app.rows.with(|rows| match rows.get(index) {
            Some(Row::Header(title)) => t(title).to_uppercase(),
            _ => String::new(),
        })
    })))
}

fn item_at<R>(app: &App, index: usize, read: impl FnOnce(&Item) -> R) -> Option<R> {
    app.items
        .with(|items| items.get(index).map(Arc::as_ref).map(read))
}

/// What every result shares: its selected look, and the pointer picking it.
fn option_row(app: Rc<App>, index: usize) -> View {
    let selection = app.selection.clone();
    let style_app = app.clone();
    let edge_app = app.clone();
    row()
        .role(Role::ListBoxOption)
        .selected_when(move || selection.get() == index)
        .relative()
        .w_full()
        .items_center()
        .reactive_style(move || {
            if style_app.selection.get() != index {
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
                    if app.pointer_moved() {
                        app.select_hover(index);
                    }
                }
                InputEvent::PointerDown {
                    button: PointerButton::Primary,
                    ..
                } => {
                    app.click_item(index);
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
                    if edge_app.selection.get() == index && !edge_app.panel_open.get() {
                        Styles::new()
                    } else {
                        Styles::new().hidden()
                    }
                }),
        )
}

fn item_row(app: Rc<App>, index: usize) -> View {
    let icon_app = app.clone();
    let icon_view = result_icon(move |slot| {
        item_at(&icon_app, index, |item| slot.resolve(&icon_app, item))
            .unwrap_or(IconContent::Empty)
    })
    .size(28., 28.)
    .shrink_0();
    let title_app = app.clone();
    let label_app = app.clone();
    let pin_app = app.clone();
    let a11y_app = app.clone();
    option_row(app, index)
        .accessible_label_when(move || {
            let view = a11y_app.view.get();
            let (title, detail) = item_at(&a11y_app, index, |item| {
                (t(&item.title), t(&row_label(view, item)))
            })
            .unwrap_or_default();
            if detail.is_empty() || detail == title {
                title
            } else {
                t_args(
                    "{title}, {detail}",
                    &[("title", &title), ("detail", &detail)],
                )
            }
        })
        .h(ITEM_HEIGHT)
        .px(16.)
        .gap(12.)
        .child(icon_view)
        .child(
            text_signal(move || {
                item_at(&title_app, index, |item| t(&item.title)).unwrap_or_default()
            })
            .grow()
            .flex_basis(0.)
            .min_w(0.)
            .truncate(),
        )
        .child(
            text_signal(move || {
                let view = label_app.view.get();
                item_at(&label_app, index, |item| t(&row_label(view, item))).unwrap_or_default()
            })
            .max_w(300.)
            .shrink_0()
            .truncate()
            .text_size(theme::text_size(12.))
            .font_weight(400)
            .text_color(tok::TEXT_SECONDARY),
        )
        .child_when(
            move || {
                if pin_app.view.get() != ModelView::Clipboard {
                    return None;
                }
                item_at(&pin_app, index, |item| {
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
        ModelView::Emoji => item.subtitle.clone(),
        ModelView::Processes => item.subtitle.clone(),
        ModelView::CalcHistory | ModelView::Timers | ModelView::Notes | ModelView::ColorPicker => {
            item.subtitle.clone()
        }
        ModelView::Clipboard | ModelView::Snippets | ModelView::Script | ModelView::Prompt => {
            String::new()
        }
    }
}

fn answer_row(app: Rc<App>, index: usize) -> View {
    let half = |value: fn(&Item) -> String, label: String| {
        let app = app.clone();
        let sized = app.clone();
        column()
            .grow()
            .flex_basis(0.)
            .min_w(0.)
            .px(16.)
            .gap(6.)
            .items_center()
            .justify_center()
            .child(
                text_signal(move || item_at(&app, index, value).unwrap_or_default())
                    .max_w_percent(100.)
                    .truncate()
                    // "50 USD · rate of 30 Dec 2026" only fits when smaller.
                    .reactive_style(move || {
                        let long = item_at(&sized, index, value)
                            .is_some_and(|text| text.chars().count() > 22);
                        Styles::new().text_size(theme::text_size(if long { 20. } else { 26. }))
                    })
                    .font_weight(600)
                    .letter_spacing(-0.6),
            )
            .child(
                text(label)
                    .text_size(theme::text_size(12.))
                    .font_weight(400)
                    .text_color(tok::TEXT_SECONDARY),
            )
    };
    let expression = half(|item| item.subtitle.clone(), t("Expression"));
    let result = half(|item| item.title.clone(), t("Result"));
    let a11y_app = app.clone();
    option_row(app, index)
        .accessible_label_when(move || {
            let (expression, result) = item_at(&a11y_app, index, |item| {
                (item.subtitle.clone(), item.title.clone())
            })
            .unwrap_or_default();
            t_args(
                "{expression} = {result}",
                &[("expression", &expression), ("result", &result)],
            )
        })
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

// A virtual row belongs to a position, not an app. Keep its image node
// mounted when typing swaps one decoded shell icon for another.
#[derive(Default)]
struct IconSlot {
    pixels: Option<Signal<Arc<ImageData>>>,
}

impl IconSlot {
    fn resolve(&mut self, app: &App, item: &Item) -> IconContent {
        let name = match &item.icon {
            Icon::Glyph(glyph) => return IconContent::Glyph(*glyph),
            Icon::Text(value) => return IconContent::Text(value.clone()),
            Icon::Shell(name) => name,
        };
        let image = match app.icons.request(name.clone()) {
            Ok(signal) => signal.get(),
            Err(e) => {
                app.add_startup_error(format!("Icons: {e}"));
                None
            }
        };
        let Some(image) = image else {
            return IconContent::Glyph(fallback_glyph(item.kind));
        };
        let pixels = if let Some(pixels) = &self.pixels {
            pixels.mutate(|old| {
                if Arc::ptr_eq(old, &image) {
                    return false;
                }
                *old = image;
                true
            });
            pixels.clone()
        } else {
            let pixels = app.runtime.signal(image);
            self.pixels = Some(pixels.clone());
            pixels
        };
        IconContent::Image(ImageBinding(pixels))
    }
}

#[derive(Clone)]
struct ImageBinding(Signal<Arc<ImageData>>);

impl PartialEq for ImageBinding {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

#[derive(Clone, PartialEq)]
enum IconContent {
    Empty,
    Error,
    Glyph(Glyph),
    Text(Arc<str>),
    Image(ImageBinding),
}

fn result_icon(mut select: impl FnMut(&mut IconSlot) -> IconContent + 'static) -> View {
    let mut slot = IconSlot::default();
    switch(
        move || select(&mut slot),
        move |content, _| match content {
            IconContent::Empty => div(),
            IconContent::Error => {
                tile(Tone::Neutral, mark(Mark::Alert, 16.)).text_color(tok::DANGER)
            }
            IconContent::Glyph(glyph) => glyph_tile(glyph),
            IconContent::Text(value) => row()
                .size(28., 28.)
                .shrink_0()
                .items_center()
                .justify_center()
                .child(
                    text(value.as_ref())
                        .text_size(theme::text_size(20.))
                        .line_height(24.)
                        .font_family("Segoe UI Emoji"),
                ),
            IconContent::Image(ImageBinding(pixels)) => image_signal("", move || pixels.get())
                .size(28., 28.)
                .shrink_0(),
        },
    )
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
        "Emoji" => Glyph::Emoji,
        "Process" => Glyph::Process,
        "Windows Setting" => Glyph::Settings,
        "Update" => Glyph::Globe,
        "Application" => Glyph::Window,
        "Timer" => Glyph::History,
        "Note" => Glyph::Snippet,
        "Color" => Glyph::Image,
        "Window Layout" => Glyph::Window,
        "Macro" => Glyph::Terminal,
        "Browser" => Glyph::Globe,
        _ => Glyph::Command,
    }
}

/// What the side panel shows beside the list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreviewKind {
    None,
    Clipboard,
    Snippet,
    Update,
    File,
    Color,
}

/// The selected clip, snippet, update, file or colour in full, beside the list.
fn preview(app: Rc<App>) -> View {
    let select_app = app.clone();
    switch(
        move || {
            let view = select_app.view.get();
            match view {
                ModelView::Clipboard if !select_app.rows.with(Vec::is_empty) => {
                    PreviewKind::Clipboard
                }
                ModelView::Snippets if !select_app.rows.with(Vec::is_empty) => PreviewKind::Snippet,
                // A selected update takes priority over a file preview.
                _ if select_app.selected_changelog().is_some() => PreviewKind::Update,
                ModelView::Root | ModelView::Files
                    if select_app.file_preview.with(Option::is_some) =>
                {
                    PreviewKind::File
                }
                ModelView::ColorPicker => {
                    // A picked colour reaches the engine as new result rows.
                    select_app.items.with(Vec::is_empty);
                    if select_app.current_color().is_some() {
                        PreviewKind::Color
                    } else {
                        PreviewKind::None
                    }
                }
                _ => PreviewKind::None,
            }
        },
        move |kind, _| match kind {
            PreviewKind::Clipboard => {
                preview_panel(app.clone(), "Clipboard").child(clip_details(app.clone()))
            }
            PreviewKind::Snippet => preview_panel(app.clone(), "Snippet"),
            PreviewKind::Update => update_preview(app.clone()),
            PreviewKind::File => file_preview(app.clone()),
            PreviewKind::Color => color_preview(app.clone()),
            PreviewKind::None => div().w(0.),
        },
    )
}

/// The frame every side panel shares: a caption and a scrolling body.
fn preview_column(app: &App, title: &str, body: View) -> View {
    let width = (app.window_width * 0.5).min(PREVIEW_WIDTH);
    column()
        .accessible_label(t(title))
        .w(width)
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
                .child(body)
                .child(veil()),
        )
}

/// The selected update's release notes, beside the list.
fn update_preview(app: Rc<App>) -> View {
    let text_app = app.clone();
    let body = text_signal(move || {
        text_app
            .selected_changelog()
            .map(|(version, changelog)| format!("SnapLauncher {version}\n\n{changelog}"))
            .unwrap_or_default()
    })
    .w_full()
    .text_wrap(true)
    .selectable(true)
    .line_height(21.)
    .text_size(theme::text_size(14.));
    preview_column(
        &app,
        "What's new",
        scroll(app.preview_offset.clone())
            .w_full()
            .h_full()
            .px(16.)
            .pt(2.)
            .pb(12.)
            .scrollbar_style(rail())
            .child(body),
    )
}

/// The selected file's path, details and leading text.
fn file_preview(app: Rc<App>) -> View {
    let text_app = app.clone();
    let body = text_signal(move || text_app.file_preview.get().unwrap_or_default())
        .w_full()
        .text_wrap(true)
        .selectable(true)
        .line_height(20.)
        .font_family("Consolas")
        .text_size(theme::text_size(13.));
    preview_column(
        &app,
        "Preview",
        scroll(app.preview_offset.clone())
            .accessible_label(t("File preview"))
            .w_full()
            .h_full()
            .px(16.)
            .pt(2.)
            .pb(12.)
            .scrollbar_style(rail())
            .child(body),
    )
}

/// The picked colour's swatch and values.
fn color_preview(app: Rc<App>) -> View {
    let select_app = app.clone();
    let body = switch(
        move || {
            // A picked colour reaches the engine as new result rows.
            select_app.items.with(Vec::is_empty);
            select_app.current_color()
        },
        move |color, _| match color {
            Some((r, g, b)) => {
                let hex = format!("#{r:02X}{g:02X}{b:02X}");
                column()
                    .w_full()
                    .h_full()
                    .gap(10.)
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .accessible_label(t_args("Color {hex}", &[("hex", &hex)]))
                            .w(220.)
                            .h(160.)
                            .rounded(12.)
                            .border(1.)
                            .border_color(tok::BORDER_STRONG)
                            .bg(Color(r, g, b, 255)),
                    )
                    .child(
                        text(hex.clone())
                            .text_size(theme::text_size(18.))
                            .font_weight(600),
                    )
                    .child(
                        text(format!("rgb({r}, {g}, {b})"))
                            .text_size(theme::text_size(13.))
                            .text_color(tok::TEXT_SECONDARY),
                    )
            }
            None => div().w_full().h_full(),
        },
    );
    preview_column(&app, "Color", body)
}

fn preview_panel(app: Rc<App>, title: &str) -> View {
    let select_app = app.clone();
    let build_app = app.clone();
    let body = switch(
        move || select_app.selected_image_file(),
        move |image_file, _| match image_file {
            Some(_) => clip_image_preview(build_app.clone()),
            None => clip_text_preview(build_app.clone()),
        },
    );
    preview_column(&app, title, body)
}

fn clip_text_preview(app: Rc<App>) -> View {
    let text_app = app.clone();
    let body = text_signal(move || text_app.preview_text())
        .w_full()
        .text_wrap(true)
        .selectable(true)
        .line_height(21.)
        .text_size(theme::text_size(14.));
    scroll(app.preview_offset.clone())
        .w_full()
        .h_full()
        .px(16.)
        .pt(2.)
        .pb(12.)
        .scrollbar_style(rail())
        .child(body)
}

fn clip_image_preview(app: Rc<App>) -> View {
    let select_app = app.clone();
    let build_app = app;
    switch(
        move || {
            select_app
                .preview_image
                .get()
                .map(|(file, image)| (file, image.is_some()))
        },
        move |state, _| match state {
            None => div().w_full().h_full(),
            Some((file, true)) => {
                let image = build_app.preview_image.with_untracked(|state| {
                    state
                        .as_ref()
                        .and_then(|(name, image)| (name == &file).then(|| image.clone()).flatten())
                });
                match image {
                    Some(image) => image_signal("Clipboard image", move || image.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ObjectFit::Contain),
                    None => div().w_full().h_full(),
                }
            }
            Some((_, false)) => div()
                .w_full()
                .h_full()
                .items_center()
                .justify_center()
                .child(
                    text(t("Image file is missing"))
                        .text_size(theme::text_size(13.))
                        .text_color(tok::TEXT_SECONDARY),
                ),
        },
    )
}

fn clip_details(app: Rc<App>) -> View {
    let detail = |label: fn(&snap_core::clipboard::Clip) -> &'static str,
                  value: fn(&snap_core::clipboard::Clip) -> String| {
        let label_app = app.clone();
        let value_app = app.clone();
        column().w_full().shrink_0().child(rule()).child(
            row()
                .w_full()
                .h(33.)
                .items_center()
                .justify_between()
                .text_size(theme::text_size(13.))
                .child(
                    text_signal(move || {
                        label_app
                            .with_selected(|item| label_app.with_clip(item, label))
                            .flatten()
                            .map_or_else(String::new, t)
                    })
                    .text_color(tok::TEXT_SECONDARY),
                )
                .child(
                    text_signal(move || {
                        value_app
                            .with_selected(|item| value_app.with_clip(item, value))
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
        .child(detail(
            |_| "Copied",
            |clip| relative_age(clip.at, now_secs()),
        ))
        .child(detail(
            |clip| {
                if clip.image().is_some() {
                    "Size"
                } else {
                    "Characters"
                }
            },
            |clip| match clip.image() {
                Some(image) => format!("{} × {}", image.width, image.height),
                None => clip.char_count().to_string(),
            },
        ))
        .child(detail(
            |_| "Pinned",
            |clip| t(if clip.pinned { "Yes" } else { "No" }),
        ))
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
                        field(t("Search actions"), panel_query, 13.)
                            .accessible_label(t("Search actions"))
                            .placeholder(t("Search actions…"))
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
        Effect::DeleteClip(_)
            | Effect::ClearClips
            | Effect::System(SystemCommand::EmptyRecycleBin)
            | Effect::EndTask(_)
            | Effect::EndProcess(_)
            | Effect::RecyclePath(_)
            | Effect::MovePathsTo(_)
            | Effect::RestoreClips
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
                text(t("No results"))
                    .text_size(theme::text_size(13.))
                    .text_color(tok::TEXT_SECONDARY),
            );
    }
    // Only the whole list has them last; a search orders by how well they match.
    let split = whole
        .then(|| actions.iter().position(|action| destroys(&action.effect)))
        .flatten()
        .filter(|index| *index > 0);
    let mut list = column()
        .role(Role::ListBox)
        .accessible_label(t("Actions"))
        .w_full()
        .px(6.);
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
    let title = action.title;
    row()
        .role(Role::ListBoxOption)
        .selected_when(a11y_selected)
        .accessible_label_when(move || t(title))
        .w_full()
        .h(ACTION_HEIGHT)
        .px(10.)
        .gap(10.)
        .items_center()
        .rounded(8.)
        .text_size(theme::text_size(13.))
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
        .child(mark(icons::effect_mark(&action.effect, action.title), 16.))
        .child(
            text(t(action.title))
                .grow()
                .flex_basis(0.)
                .min_w(0.)
                .truncate(),
        )
        .child_when(
            move || key_selected().then_some(()),
            |(), _| key_cap(mark(Mark::Enter, 12.)).accessible_label(t("Enter")),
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
        .text_size(theme::text_size(11.))
        .font_weight(500)
        .text_color(tok::TEXT_SECONDARY)
        .child(content)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BarAction {
    Menu,
    Escape,
    ScriptNext,
    ScriptRun,
    ScriptCopy,
    Prompt,
    None,
}

fn bar_action(app: &App) -> BarAction {
    if app.view.with(|view| *view) == ModelView::Prompt {
        return BarAction::Prompt;
    }
    if app.view.with(|view| *view) == ModelView::Script {
        return app.script.with(|run| {
            let Some(run) = run.as_deref() else {
                return BarAction::None;
            };
            match &run.phase {
                ScriptPhase::Asking => {
                    if run.values.len() + 1 >= run.script.arguments.len() {
                        BarAction::ScriptRun
                    } else {
                        BarAction::ScriptNext
                    }
                }
                ScriptPhase::Done { .. } => BarAction::ScriptCopy,
                ScriptPhase::Running { .. } => BarAction::None,
            }
        });
    }
    if app.with_selected(|_| ()).is_some() {
        BarAction::Menu
    } else {
        BarAction::Escape
    }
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
            move || bar_action(&select_app),
            move |action, _| match action {
                BarAction::Menu => bar_actions(button_app.clone()),
                BarAction::Escape => escape_hint(button_app.clone()),
                BarAction::ScriptNext | BarAction::ScriptRun | BarAction::ScriptCopy => {
                    script_action_button(button_app.clone())
                }
                BarAction::Prompt => prompt_action_button(button_app.clone()),
                BarAction::None => div(),
            },
        ))
}

fn bar_icon(app: Rc<App>) -> View {
    result_icon(move |slot| {
        if app.status.with(Option::is_some) {
            return IconContent::Error;
        }
        app.with_selected(|item| slot.resolve(&app, item))
            .unwrap_or_else(|| {
                IconContent::Glyph(match app.view.get() {
                    ModelView::Root | ModelView::Files => Glyph::Search,
                    ModelView::Clipboard => Glyph::Clipboard,
                    ModelView::Windows => Glyph::Window,
                    ModelView::Snippets => Glyph::Snippet,
                    ModelView::Emoji => Glyph::Emoji,
                    ModelView::Script => Glyph::Terminal,
                    ModelView::Prompt => Glyph::Command,
                    ModelView::Processes => Glyph::Process,
                    ModelView::CalcHistory | ModelView::Timers => Glyph::History,
                    ModelView::Notes => Glyph::Snippet,
                    ModelView::ColorPicker => Glyph::Image,
                })
            })
    })
    // The bar's title and detail say what it shows; the icon is decoration.
    .accessible_hidden()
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
            text_signal(move || {
                if let Some(title) = title_app.status.with(|status| {
                    status
                        .as_deref()
                        .map(|s| s.split_once(": ").map_or(s, |(title, _)| title).to_owned())
                }) {
                    return title;
                }
                if title_app.view.get() == ModelView::Script {
                    return title_app.script.with(|run| {
                        run.as_ref()
                            .map(|run| run.script.title.clone())
                            .unwrap_or_default()
                    });
                }
                if title_app.view.get() == ModelView::Prompt {
                    return t(&title_app.prompt_title());
                }
                title_app
                    .with_selected(|item| t(&item.title))
                    .unwrap_or_else(|| {
                        t(match title_app.view.get() {
                            ModelView::Root => "Search",
                            view => view_name(view),
                        })
                    })
            })
            .w_full()
            .truncate()
            .text_size(theme::text_size(13.))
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
            text_signal(move || {
                if let Some(detail) = app.status.with(|status| {
                    status.as_deref().map(|s| {
                        s.split_once(": ")
                            .map_or("", |(_, detail)| detail)
                            .to_owned()
                    })
                }) {
                    return detail;
                }
                if app.view.get() == ModelView::Script {
                    return script_detail(&app);
                }
                if app.view.get() == ModelView::Prompt {
                    return app.prompt_detail();
                }
                app.with_selected(|item| {
                    // Store app shell identifiers aren't readable paths.
                    if item.subtitle.is_empty() || item.subtitle.starts_with("shell:") {
                        t(item.kind)
                    } else {
                        item.subtitle.clone()
                    }
                })
                .unwrap_or_else(|| t("0 results"))
            })
            .w_full()
            .truncate()
            .text_size(theme::text_size(12.))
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
        .text_size(theme::text_size(13.))
        .font_weight(600)
        .on_click(move || run(&app))
}

fn script_action_button(app: Rc<App>) -> View {
    let label_app = app.clone();
    let a11y_app = app.clone();
    bar_button(app, App::script_enter)
        .accessible_label_when(move || t(script_button_label(&a11y_app)))
        .pl(14.)
        .pr(10.)
        .gap(10.)
        .bg(tok::ACCENT)
        .hover(|style| style.bg(tok::ACCENT_HOVER))
        .text_color(tok::ACCENT_TEXT)
        .child(text_signal(move || t(script_button_label(&label_app))))
        .child(
            key_cap(mark(Mark::Enter, 12.))
                .accessible_label(t("Enter"))
                .text_color(tok::ACCENT_TEXT)
                .border_color(tok::ACCENT_TEXT),
        )
}

fn prompt_action_button(app: Rc<App>) -> View {
    let label_app = app.clone();
    let a11y_app = app.clone();
    bar_button(app, App::prompt_accept)
        .accessible_label_when(move || t(a11y_app.prompt_button_label()))
        .pl(14.)
        .pr(10.)
        .gap(10.)
        .bg(tok::ACCENT)
        .hover(|style| style.bg(tok::ACCENT_HOVER))
        .text_color(tok::ACCENT_TEXT)
        .child(text_signal(move || t(label_app.prompt_button_label())))
        .child(
            key_cap(mark(Mark::Enter, 12.))
                .accessible_label(t("Enter"))
                .text_color(tok::ACCENT_TEXT)
                .border_color(tok::ACCENT_TEXT),
        )
}

fn bar_actions(app: Rc<App>) -> View {
    let title_app = app.clone();
    let style_app = app.clone();
    let enter_app = app.clone();
    row()
        .shrink_0()
        .gap(6.)
        .items_center()
        .child(
            bar_button(app.clone(), App::toggle_panel)
                .accessible_label_when(move || {
                    t_args(
                        "{action} ({shortcut})",
                        &[("action", &t("Actions")), ("shortcut", "Ctrl+K")],
                    )
                })
                .px(8.)
                .gap(6.)
                .bg(CLEAR)
                .hover(|style| style.bg(theme::wash()))
                .text_color(tok::TEXT_PRIMARY)
                .child(text(t("Actions")))
                .child(key_cap(text("Ctrl")).accessible_label(t("Ctrl")))
                .child(key_cap(text("K")).accessible_label(t("K"))),
        )
        .child(
            bar_button(app, App::run_enter)
                .accessible_label_when(move || t(enter_app.enter_title().unwrap_or_default()))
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
                    t(title_app.enter_title().unwrap_or_default())
                }))
                .child(
                    key_cap(mark(Mark::Enter, 12.))
                        .accessible_label(t("Enter"))
                        .text_color(tok::ACCENT_TEXT)
                        .border_color(tok::ACCENT_TEXT),
                ),
        )
}

/// What Escape does for the current query and view.
fn escape_label(app: &App) -> String {
    if !app.query.with(String::is_empty) {
        t("Clear")
    } else if app.view.get() == ModelView::Root {
        t("Close")
    } else {
        t("Back")
    }
}

/// With nothing to run, what Escape does.
fn escape_hint(app: Rc<App>) -> View {
    let label_app = app.clone();
    let a11y_app = app.clone();
    bar_button(app, App::escape)
        .accessible_label_when(move || escape_label(&a11y_app))
        .px(8.)
        .gap(6.)
        .bg(CLEAR)
        .hover(|style| style.bg(theme::wash()))
        .text_color(tok::TEXT_SECONDARY)
        .child(text_signal(move || escape_label(&label_app)))
        .child(key_cap(text("Esc")).accessible_label(t("Esc")))
}

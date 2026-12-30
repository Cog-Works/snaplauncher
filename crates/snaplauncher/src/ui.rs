use std::rc::Rc;

use snap_core::model::{Glyph, Icon, Item, View as ModelView};
use zgx::{
    compose::{
        NodeHandle, VariableHeights, View, button, column, div, image_signal, row,
        scroll, switch, svg_signal, text, text_input, text_signal, variable_virtual_list,
        virtual_list,
    },
    input::{EventPhase, InputEvent, PointerButton},
    reactive::Signal,
    scene::Insets,
    semantics::{Live, Role},
    style::{Styled, Styles},
    theme::tok,
};

use crate::{
    app::{
        ACTION_HEIGHT, App, HEADER_HEIGHT, ITEM_HEIGHT, RowKey, view_name,
    },
    icons,
};

pub fn root(app: Rc<App>) -> View {
    let pointer_app = app.clone();
    column()
        .w_full()
        .h_full()
        .bg(tok::BACKGROUND)
        .text_color(tok::TEXT_PRIMARY)
        .text_size(tok::FONT_SIZE_MD)
        .on_event(move |cx| {
            if cx.phase != EventPhase::Capture {
                return;
            }
            if let InputEvent::PointerMove { x, y } = cx.event {
                pointer_app.on_pointer_move(x, y);
            }
        })
        .child(top_bar(app.clone()))
        .child(separator())
        .child(body(app.clone()))
        .child(separator())
        .child(footer(app))
}

fn separator() -> View {
    div().w_full().h(1.).shrink_0().bg(tok::BORDER_SUBTLE)
}

fn top_bar(app: Rc<App>) -> View {
    row()
        .w_full()
        .px(14.)
        .pt(12.)
        .pb(10.)
        .gap(10.)
        .items_center()
        .shrink_0()
        .child(back_chip(app.clone()))
        .child(search_field(app))
}

fn back_chip(app: Rc<App>) -> View {
    let style_app = app.clone();
    let label_app = app.clone();
    let click_app = app;
    button()
        .px(10.)
        .py(6.)
        .gap(4.)
        .items_center()
        .rounded(tok::RADIUS_MD)
        .reactive_style(move || {
            if style_app.view.get() == ModelView::Root {
                Styles::new().hidden()
            } else {
                Styles::new()
            }
        })
        .on_click(move || click_app.leave_view())
        .child(
            text("←")
                .text_size(tok::FONT_SIZE_MD)
                .text_color(tok::TEXT_SECONDARY),
        )
        .child(
            text_signal(move || view_name(label_app.view.get()).to_owned())
                .text_size(tok::FONT_SIZE_MD)
                .text_color(tok::TEXT_PRIMARY),
        )
}

fn search_field(app: Rc<App>) -> View {
    let placeholder_app = app.clone();
    let key_app = app.clone();
    let mount_app = app.clone();
    text_input("Search", app.query.clone())
        .h(46.)
        .grow()
        .min_w(0.)
        .text_size(20.)
        .bg(tok::BACKGROUND)
        .border(0.)
        .rounded(0.)
        .focus(|style| style.bg(tok::BACKGROUND).border(0.))
        .placeholder_when(move || {
            if placeholder_app.panel_open.get() {
                "Search actions…".into()
            } else {
                match placeholder_app.view.get() {
                    ModelView::Root => "Search for apps and commands…",
                    ModelView::Clipboard => "Search clipboard history…",
                    ModelView::Files => "Search files…",
                    ModelView::Windows => "Search windows…",
                    ModelView::Snippets => "Search snippets…",
                }
                .into()
            }
        })
        .on_event(move |cx| key_app.on_key(cx))
        .on_mount(move |handle: NodeHandle| {
            *mount_app.field.borrow_mut() = Some(handle.clone());
            handle.focus();
        })
}

fn body(app: Rc<App>) -> View {
    row()
        .w_full()
        .grow()
        .min_h(0.)
        .child(main_area(app.clone()))
        .child(side_panel(app))
}

fn main_area(app: Rc<App>) -> View {
    let select_app = app.clone();
    let build_app = app;
    div()
        .grow()
        .min_w(0.)
        .child(
            switch(
                move || select_app.rows.with(Vec::is_empty),
                move |empty, _| {
                    if empty {
                        empty_results()
                    } else {
                        main_list(build_app.clone())
                    }
                },
            )
            .w_full()
            .h_full(),
        )
}

fn empty_results() -> View {
    row()
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .child(
            text("No results")
                .text_size(tok::FONT_SIZE_MD)
                .text_color(tok::TEXT_SECONDARY),
        )
}

fn main_list(app: Rc<App>) -> View {
    let offset = app.list_offset.clone();
    let heights: VariableHeights = app.heights.clone();
    let key_app = app.clone();
    let build_app = app.clone();
    let mount_app = app;
    variable_virtual_list(
        offset,
        heights,
        2,
        move |index| {
            key_app
                .rows
                .with_untracked(|rows| rows.get(index).map(|row| row.key.clone()))
                .unwrap_or(RowKey::Missing)
        },
        move |index, key, _| match key {
            RowKey::Header { title, .. } => header_row(title),
            RowKey::Item { icon, kind, .. } => {
                item_row(build_app.clone(), index, icon, kind)
            }
            RowKey::Missing => div().h(ITEM_HEIGHT),
        },
    )
    .role(Role::ListBox)
    .w_full()
    .h_full()
    .min_h(0.)
    .scrollbar(true)
    .list_ahead(0.)
    .on_mount(move |handle: NodeHandle| {
        *mount_app.main_list.borrow_mut() = Some(handle);
    })
}

fn header_row(title: String) -> View {
    row()
        .w_full()
        .h(HEADER_HEIGHT)
        .px(18.)
        .pb(4.)
        .items_end()
        .shrink_0()
        .heading(3)
        .child(
            text(title)
                .text_size(tok::FONT_SIZE_XS)
                .text_color(tok::TEXT_TERTIARY)
                .font_weight(tok::FONT_WEIGHT_SEMIBOLD),
        )
}

fn item_at(app: &App, index: &Signal<usize>) -> Option<Item> {
    let row_index = index.get();
    let item_index = app
        .rows
        .with(|rows| rows.get(row_index).and_then(|row| row.item_index))?;
    app.items.with(|items| items.get(item_index).cloned())
}

fn item_index_at(app: &App, index: &Signal<usize>) -> Option<usize> {
    let row_index = index.with_untracked(|i| *i);
    app.rows
        .with_untracked(|rows| rows.get(row_index).and_then(|row| row.item_index))
}

fn item_row(app: Rc<App>, index: Signal<usize>, icon: Icon, kind: &'static str) -> View {
    let icon_view = match icon {
        Icon::Glyph(glyph) => glyph_tile(glyph),
        Icon::Shell(name) => {
            if let Err(e) = app.icons.request(&name) {
                app.add_startup_error(format!("Icons: {e}"));
            }
            shell_icon(app.clone(), name, fallback_glyph(kind))
        }
    };
    let title_app = app.clone();
    let title_index = index.clone();
    let subtitle_app = app.clone();
    let subtitle_index = index.clone();
    let (gap_app, gap_index) = (app.clone(), index.clone());
    let kind_app = app.clone();
    let kind_index = index.clone();
    let selected_a11y_app = app.clone();
    let selected_a11y_index = index.clone();
    let style_app = app.clone();
    let style_index = index.clone();
    let event_app = app;
    let event_index = index;
    row()
        .role(Role::ListBoxOption)
        .selected_when(move || {
            let row_index = selected_a11y_index.get();
            let item_index = selected_a11y_app
                .rows
                .with(|rows| rows.get(row_index).and_then(|row| row.item_index));
            item_index.is_some_and(|i| selected_a11y_app.selection.get() == i)
        })
        .h(ITEM_HEIGHT)
        .px(14.)
        .gap(12.)
        .items_center()
        .rounded(8.)
        .reactive_style(move || {
            let row_index = style_index.get();
            let item_index = style_app
                .rows
                .with(|rows| rows.get(row_index).and_then(|row| row.item_index));
            if item_index.is_some_and(|i| style_app.selection.get() == i) {
                Styles::new().bg(tok::SELECTION_ITEM)
            } else {
                Styles::new()
            }
        })
        .on_event(move |cx| {
            if cx.phase == EventPhase::Capture {
                return;
            }
            match &cx.event {
                InputEvent::PointerMove { .. } => {
                    if event_app.pointer_moved()
                        && let Some(item_index) = item_index_at(&event_app, &event_index)
                    {
                        event_app.select_hover(item_index);
                    }
                }
                InputEvent::PointerDown {
                    button: PointerButton::Primary,
                    ..
                } => {
                    if let Some(item_index) = item_index_at(&event_app, &event_index) {
                        event_app.click_item(item_index);
                    }
                    cx.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
        })
        .child(icon_view)
        .child(
            column()
                .grow()
                .min_w(0.)
                .gap(1.)
                .justify_center()
                .child(
                    text_signal(move || {
                        item_at(&title_app, &title_index)
                            .map(|item| item.title)
                            .unwrap_or_default()
                    })
                    .h(20.)
                    .truncate()
                    .text_size(15.)
                    .text_color(tok::TEXT_PRIMARY),
                )
                .child(
                    text_signal(move || {
                        item_at(&subtitle_app, &subtitle_index)
                            .map(|item| item.subtitle)
                            .unwrap_or_default()
                    })
                    // No space kept for one that is empty: the title centres.
                    .reactive_style(move || {
                        let empty = item_at(&gap_app, &gap_index).is_none_or(|i| i.subtitle.is_empty());
                        Styles::new().h(if empty { 0. } else { 16. })
                    })
                    .truncate()
                    .text_size(tok::FONT_SIZE_SM)
                    .text_color(tok::TEXT_SECONDARY),
                ),
        )
        .child(
            text_signal(move || {
                item_at(&kind_app, &kind_index)
                    .map(|item| item.kind.to_owned())
                    .unwrap_or_default()
            })
            .shrink_0()
            .text_size(tok::FONT_SIZE_SM)
            .text_color(tok::TEXT_TERTIARY),
        )
}

fn glyph_tile(glyph: Glyph) -> View {
    let color = icons::glyph_color(glyph);
    let mut tile = div()
        .size(30., 30.)
        .shrink_0()
        .rounded(7.)
        .items_center()
        .justify_center()
        .bg(color);
    if let Some(source) = icons::glyph_svg(glyph) {
        tile = tile.child(svg_signal("", move || source.clone()).size(18., 18.));
    }
    tile
}

fn shell_icon(app: Rc<App>, name: String, fallback: Glyph) -> View {
    let select_app = app.clone();
    let select_name = name.clone();
    switch(
        move || select_app.icons.get(&select_name).is_some(),
        move |loaded, _| {
            if loaded {
                if let Some(source) = app.icons.get(&name) {
                    let cache = app.icons.clone();
                    let load_name = name.clone();
                    image_signal("Icon", move || {
                        cache.get(&load_name).unwrap_or_else(|| source.clone())
                    })
                    .size(30., 30.)
                    .shrink_0()
                } else {
                    glyph_tile(fallback)
                }
            } else {
                glyph_tile(fallback)
            }
        },
    )
    .size(30., 30.)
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidePanel {
    None,
    Preview,
    Actions,
}

fn side_panel(app: Rc<App>) -> View {
    let select_app = app.clone();
    switch(
        move || {
            if select_app.panel_open.get() {
                SidePanel::Actions
            } else {
                match select_app.view.get() {
                    ModelView::Clipboard | ModelView::Snippets => SidePanel::Preview,
                    _ => SidePanel::None,
                }
            }
        },
        move |side, _| match side {
            SidePanel::None => div().w(0.),
            SidePanel::Preview => preview_panel(app.clone()),
            SidePanel::Actions => actions_panel(app.clone()),
        },
    )
}

fn preview_panel(app: Rc<App>) -> View {
    let title_app = app.clone();
    let text_app = app.clone();
    column()
        .w(290.)
        .shrink_0()
        .p(16.)
        .gap(8.)
        .bg(tok::SURFACE_BASE)
        .border_edges(Insets {
            top: 0.,
            right: 0.,
            bottom: 0.,
            left: 1.,
        })
        .border_color(tok::BORDER_SUBTLE)
        .child(
            text_signal(move || {
                match title_app.view.get() {
                    ModelView::Clipboard => "Clipboard",
                    ModelView::Snippets => "Snippet",
                    _ => "",
                }
                .to_owned()
            })
            .text_size(tok::FONT_SIZE_XS)
            .text_color(tok::TEXT_TERTIARY)
            .font_weight(tok::FONT_WEIGHT_SEMIBOLD),
        )
        .child(
            scroll(app.preview_offset.clone())
                .w_full()
                .grow()
                .min_h(0.)
                .child(
                    text_signal(move || text_app.preview_text())
                        .w_full()
                        .text_wrap(true)
                        .selectable(true)
                        .text_size(tok::FONT_SIZE_MD)
                        .text_color(tok::TEXT_PRIMARY),
                ),
        )
}

fn actions_panel(app: Rc<App>) -> View {
    let select_app = app.clone();
    let list_app = app;
    column()
        .w(300.)
        .shrink_0()
        .p(10.)
        .gap(6.)
        .bg(tok::SURFACE_BASE)
        .border_edges(Insets {
            top: 0.,
            right: 0.,
            bottom: 0.,
            left: 1.,
        })
        .border_color(tok::BORDER_SUBTLE)
        .child(
            row()
                .w_full()
                .px(8.)
                .items_center()
                .justify_between()
                .child(
                    text("Actions")
                        .text_size(tok::FONT_SIZE_XS)
                        .text_color(tok::TEXT_TERTIARY)
                        .font_weight(tok::FONT_WEIGHT_SEMIBOLD),
                )
                .child(
                    text("Esc")
                        .text_size(tok::FONT_SIZE_XS)
                        .text_color(tok::TEXT_TERTIARY),
                ),
        )
        .child(
            switch(
                move || select_app.panel_actions.with(Vec::is_empty),
                move |empty, _| {
                    if empty {
                        row()
                            .w_full()
                            .p(8.)
                            .child(
                                text("No results")
                                    .text_color(tok::TEXT_SECONDARY),
                            )
                    } else {
                        action_list(list_app.clone())
                    }
                },
            )
            .w_full()
            .grow()
            .min_h(0.),
        )
}

fn action_list(app: Rc<App>) -> View {
    let offset = app.panel_offset.clone();
    let count_app = app.clone();
    let build_app = app.clone();
    let mount_app = app;
    virtual_list(
        offset,
        ACTION_HEIGHT,
        2,
        move || count_app.panel_actions.with(Vec::len),
        |index| index,
        move |index, _, _| action_row(build_app.clone(), index),
    )
    .role(Role::ListBox)
    .w_full()
    .h_full()
    .min_h(0.)
    .scrollbar(true)
    .list_ahead(0.)
    .on_mount(move |handle: NodeHandle| {
        *mount_app.panel_list.borrow_mut() = Some(handle);
    })
}

fn action_row(app: Rc<App>, index: Signal<usize>) -> View {
    let title_app = app.clone();
    let title_index = index.clone();
    let selected_a11y_app = app.clone();
    let selected_a11y_index = index.clone();
    let style_app = app.clone();
    let style_index = index.clone();
    let event_app = app;
    let event_index = index;
    row()
        .role(Role::ListBoxOption)
        .selected_when(move || {
            selected_a11y_app.panel_selection.get() == selected_a11y_index.get()
        })
        .h(ACTION_HEIGHT)
        .px(10.)
        .gap(8.)
        .items_center()
        .rounded(6.)
        .reactive_style(move || {
            if style_app.panel_selection.get() == style_index.get() {
                Styles::new().bg(tok::SELECTION_ITEM)
            } else {
                Styles::new()
            }
        })
        .on_event(move |cx| {
            if cx.phase == EventPhase::Capture {
                return;
            }
            match &cx.event {
                InputEvent::PointerMove { .. } => {
                    if event_app.pointer_moved() {
                        let i = event_index.with_untracked(|i| *i);
                        event_app.select_panel_hover(i);
                    }
                }
                InputEvent::PointerDown {
                    button: PointerButton::Primary,
                    ..
                } => {
                    let i = event_index.with_untracked(|i| *i);
                    event_app.click_panel_action(i);
                    cx.prevent_default();
                    cx.stop_propagation();
                }
                _ => {}
            }
        })
        .child(
            text_signal(move || {
                title_app
                    .panel_actions
                    .with(|actions| {
                        actions
                            .get(title_index.get())
                            .map(|action| action.title.clone())
                            .unwrap_or_default()
                    })
            })
            .grow()
            .truncate()
            .text_size(tok::FONT_SIZE_MD),
        )
}

fn footer(app: Rc<App>) -> View {
    let left_app = app.clone();
    let style_app = app;
    row()
        .w_full()
        .min_h(40.)
        .px(16.)
        .py(8.)
        .gap(12.)
        .items_center()
        .justify_between()
        .shrink_0()
        .child(
            text_signal(move || left_app.footer_left())
                .role(Role::Status)
                .live(Live::Polite)
                .grow()
                .min_w(0.)
                .text_wrap(true)
                .text_size(tok::FONT_SIZE_SM)
                .reactive_style(move || {
                    if style_app.status.get().is_some() {
                        Styles::new().text_color(tok::DANGER)
                    } else {
                        Styles::new().text_color(tok::TEXT_SECONDARY)
                    }
                }),
        )
        .child(
            row()
                .shrink_0()
                .gap(6.)
                .items_center()
                .child(
                    text("Actions")
                        .text_size(tok::FONT_SIZE_SM)
                        .text_color(tok::TEXT_SECONDARY),
                )
                .child(
                    text("Ctrl+K")
                        .text_size(tok::FONT_SIZE_SM)
                        .text_color(tok::TEXT_TERTIARY),
                ),
        )
}

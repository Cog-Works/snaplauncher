//! SnapLauncher's setup window. It looks like SnapLauncher, installs for the
//! current user without an administrator prompt, and runs the Inno Setup
//! installer embedded in this program. That installer still checks everything
//! and owns the files, registry entries and uninstaller.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod art;
mod install;
mod notes;

use install::{Found, Outcome, VERSION};
use std::{
    rc::Rc,
    sync::{Arc, mpsc},
    time::Duration,
};
use zgx::{
    compose::{prelude::*, switch_keeping_focus, text_signal},
    reactive::Signal,
    scene::Color,
    semantics::Role,
    theme::{Theme, ThemeKind, Themes, tok},
};
use zgx_desktop::{
    Application, FontData, TaskSpawner, Titlebar, WindowContext, WindowHandle, WindowOptions,
};

const WIDTH: f32 = 720.;
const HEIGHT: f32 = 664.;
const CAPTION: f32 = 40.;

/// SnapLauncher's dark palette, and a high-contrast one for Windows contrast themes.
#[derive(Clone, Copy, PartialEq)]
struct Colors {
    panel: Color,
    rim: Color,
    line: Color,
    primary: Color,
    secondary: Color,
    accent: Color,
    accent_hover: Color,
    on_accent: Color,
    quiet: Color,
    quiet_hover: Color,
    notes: Color,
    contrast: bool,
}

fn colors(contrast: bool) -> Colors {
    if contrast {
        return Colors {
            panel: rgb(0),
            rim: rgb(0xffffff),
            line: rgb(0xffffff),
            primary: rgb(0xffffff),
            secondary: rgb(0xf0f0f0),
            accent: rgb(0xffff00),
            accent_hover: rgb(0xffff66),
            on_accent: rgb(0),
            quiet: rgb(0x141414),
            quiet_hover: rgb(0x414141),
            notes: rgb(0),
            contrast: true,
        };
    }
    Colors {
        panel: Color(0x17, 0x18, 0x1e, 0xf2),
        rim: rgba(0xffffff26),
        line: rgba(0xffffff1c),
        primary: rgb(0xf4f4f7),
        secondary: rgb(0xb6b7c2),
        accent: rgb(0xff8054),
        accent_hover: rgb(0xff9169),
        on_accent: rgb(0x101115),
        quiet: rgba(0xffffff17),
        quiet_hover: rgba(0xffffff2b),
        notes: rgba(0xffffff08),
        contrast: false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Start(Found),
    Working {
        update: bool,
    },
    /// The installer's own pages are open.
    Standard,
    Done {
        update: bool,
    },
    Stopped(Outcome),
}

/// Heading, explanation, and the label of the main button.
type Words = (String, String, Option<&'static str>);

#[derive(Clone)]
struct Setup {
    step: Signal<Step>,
    /// A line about the last thing that didn't work.
    note: Signal<String>,
    tasks: TaskSpawner,
    window: WindowHandle,
}

impl Setup {
    /// Runs `work` on a thread of its own and hands its result to `then`.
    fn away<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(T) + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || sender.send(work()));
        self.tasks.spawn(async move {
            loop {
                match receiver.try_recv() {
                    Ok(value) => {
                        then(value);
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                    Err(mpsc::TryRecvError::Empty) => {}
                }
                zgx::timer::sleep(Duration::from_millis(60)).await;
            }
        });
    }

    fn look(&self) {
        if !matches!(self.step.get(), Step::Start(_)) {
            self.step.set(Step::Start(Found::Nothing));
        }
        let setup = self.clone();
        self.away(install::look, move |found| {
            if matches!(setup.step.get(), Step::Start(_)) {
                setup.step.set(Step::Start(found));
            }
        });
    }

    /// Installs with our window busy, or opens the standard wizard with its own pages.
    fn install(&self, standard: bool) {
        if matches!(
            self.step.get(),
            Step::Working { .. } | Step::Standard | Step::Done { .. }
        ) {
            return;
        }
        self.note.set(String::new());
        let before = self.step.get();
        let update = matches!(&before, Step::Start(Found::Older(_)));
        self.step.set(if standard {
            Step::Standard
        } else {
            Step::Working { update }
        });
        let args: Vec<String> = if standard {
            Vec::new()
        } else {
            install::QUIET
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        };
        let setup = self.clone();
        self.away(
            move || install::run(&args),
            move |outcome| match outcome {
                Outcome::Installed => {
                    setup.step.set(Step::Done { update });
                }
                Outcome::Declined => {
                    setup
                        .note
                        .set("Setup was canceled. Nothing was changed.".into());
                    setup.step.set(before);
                    setup.look();
                }
                stopped => {
                    setup.step.set(Step::Stopped(stopped));
                }
            },
        );
    }

    fn launch(&self) {
        match install::launch_installed() {
            Ok(()) => self.window.close(),
            Err(error) => {
                self.note.set(format!(
                    "SnapLauncher didn't start. Open it from the Start menu. {error}"
                ));
            }
        }
    }

    fn words(&self, step: &Step) -> Words {
        let keeps = "Your settings, scripts and clipboard history stay.";
        let words = |heading: &str, text: String, go| (heading.to_owned(), text, go);
        match step {
            Step::Start(Found::Nothing) => words(
                "Install SnapLauncher",
                "A fast keyboard launcher for apps, files, clipboard history, calculator, notes and more — one shortcut away.".into(),
                Some("Install"),
            ),
            Step::Start(Found::Older(version)) if version.is_empty() => words(
                "Update SnapLauncher",
                format!("SnapLauncher is already installed. This will update it to version {VERSION}. {keeps}"),
                Some("Update"),
            ),
            Step::Start(Found::Older(version)) => words(
                "Update SnapLauncher",
                format!("From version {version} to {VERSION}. {keeps}"),
                Some("Update"),
            ),
            Step::Start(Found::Same) => words(
                "SnapLauncher is already installed",
                format!("Installing version {VERSION} again replaces its files. {keeps}"),
                Some("Reinstall"),
            ),
            Step::Start(Found::Newer(version)) => words(
                "You have a newer version",
                format!("{version} is installed, and this setup has {VERSION}. Nothing will be changed."),
                None,
            ),
            Step::Start(Found::NoInstaller) => words(
                "There is nothing to install",
                "This is a test build of the setup window, without SnapLauncher inside.".into(),
                None,
            ),
            Step::Working { update: true } => words(
                "Updating SnapLauncher",
                "Setting up the new files for your user account. This takes a few seconds.".into(),
                None,
            ),
            Step::Working { update: false } => words(
                "Installing SnapLauncher",
                "Setting up the files for your user account. This takes a few seconds.".into(),
                None,
            ),
            Step::Standard => words(
                "Go on in the other window",
                "The standard setup is open and says what it needs.".into(),
                None,
            ),
            Step::Done { update: true } => words(
                "SnapLauncher has been updated",
                format!("SnapLauncher is now version {VERSION}. You can also find it in the Start menu."),
                Some("Launch SnapLauncher"),
            ),
            Step::Done { update: false } => words(
                "SnapLauncher is ready",
                format!("SnapLauncher {VERSION} is installed. You can also find it in the Start menu."),
                Some("Launch SnapLauncher"),
            ),
            Step::Stopped(Outcome::Refused) => words(
                "Something is in the way",
                "Another SnapLauncher installation or folder is in the way. The standard setup says which.".into(),
                Some("Open standard setup"),
            ),
            Step::Stopped(outcome) => {
                let detail = match outcome {
                    Outcome::Failed(detail) => detail.as_str(),
                    _ => "",
                };
                words(
                    "SnapLauncher wasn't installed",
                    format!("Setup stopped before it was finished. The standard setup may say more. ({detail})"),
                    Some("Open standard setup"),
                )
            }
        }
    }
}

fn action(id: &str, label: &str, main: bool, c: Colors) -> View {
    let (rest, over, ink) = if main {
        (c.accent, c.accent_hover, c.on_accent)
    } else {
        (c.quiet, c.quiet_hover, c.primary)
    };
    button()
        .id(id.to_owned())
        .accessible_label(label.to_owned())
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(40.)
        .px(18.)
        .rounded(10.)
        .border(if c.contrast { 1. } else { 0. })
        .border_color(c.rim)
        .bg(rest)
        .hover(move |s| s.bg(over))
        .active(move |s| s.bg(over))
        .focus(move |s| s.outline(2., c.primary).outline_offset(2.))
        .child(
            text(label.to_owned())
                .text_size(14.)
                .font_weight(600)
                .text_color(ink),
        )
}

fn fact(label: &str, value: &str, c: Colors) -> View {
    column()
        .grow()
        .flex_basis(0.)
        .min_w(0.)
        .gap(2.)
        .child(
            text(label.to_owned())
                .text_size(12.)
                .font_weight(500)
                .text_color(c.secondary),
        )
        .child(
            text(value.to_owned())
                .text_size(14.)
                .font_weight(500)
                .text_color(c.primary)
                .text_wrap(true),
        )
}

fn facts(c: Colors) -> View {
    row()
        .w_full()
        .gap(16.)
        .px(24.)
        .py(14.)
        .items_start()
        .child(fact("Version", VERSION, c))
        .child(fact("For", "Just you on this PC", c))
        .child(fact("Permission", "No administrator needed", c))
}

fn changelog(c: Colors, offset: Signal<f32>) -> View {
    let mut lines = column().w_full().gap(7.);
    for note in notes::current() {
        lines = lines.child(
            row()
                .w_full()
                .items_start()
                .gap(8.)
                .child(div().w(5.).h(5.).mt(7.).rounded(3.).bg(c.accent).shrink_0())
                .child(
                    text(note)
                        .text_size(13.)
                        .line_height(19.)
                        .text_color(c.primary)
                        .text_wrap(true)
                        .grow()
                        .flex_basis(0.)
                        .min_w(0.),
                ),
        );
    }
    column()
        .w_full()
        .px(24.)
        .py(14.)
        .gap(8.)
        .child(
            text(format!("What's new in {VERSION}"))
                .text_size(12.)
                .font_weight(600)
                .letter_spacing(0.4)
                .text_color(c.secondary),
        )
        .child(
            div()
                .w_full()
                .h(200.)
                .rounded(12.)
                .border(1.)
                .border_color(c.line)
                .bg(c.notes)
                .overflow_hidden()
                .child(
                    scroll(offset)
                        .w_full()
                        .h_full()
                        .child(lines.px(14.).py(12.)),
                ),
        )
}

fn panel(setup: &Setup, step: &Step, words: Words, c: Colors, offset: Signal<f32>) -> View {
    let (heading, explanation, go) = words;
    let show_notes = matches!(
        step,
        Step::Start(Found::Nothing | Found::Older(_) | Found::Same)
    );
    let mut card = column()
        .relative()
        .w(600.)
        .max_w_percent(94.)
        .shrink_0()
        .rounded(16.)
        .overflow_hidden()
        .border(1.)
        .border_color(c.rim)
        .bg(c.panel)
        .child(
            column()
                .w_full()
                .px(24.)
                .pt(22.)
                .pb(16.)
                .gap(8.)
                .child(
                    text(heading)
                        .heading(1)
                        .text_size(29.)
                        .font_weight(600)
                        .letter_spacing(-0.6)
                        .text_color(c.primary)
                        .text_wrap(true),
                )
                .child(
                    text(explanation)
                        .min_h(44.)
                        .text_size(15.)
                        .line_height(22.)
                        .text_color(c.secondary)
                        .text_wrap(true),
                ),
        )
        .child(div().w_full().h(1.).bg(c.line))
        .child(facts(c));
    if show_notes {
        card = card
            .child(div().w_full().h(1.).bg(c.line))
            .child(changelog(c, offset));
    }
    card = card.child(div().w_full().h(1.).bg(c.line));

    let busy = matches!(step, Step::Working { .. } | Step::Standard);
    let mut buttons = row()
        .w_full()
        .px(24.)
        .py(14.)
        .min_h(68.)
        .gap(10.)
        .items_center()
        .justify_end();
    let note = setup.note.clone();
    let status = match step {
        Step::Working { .. } => "Installing…",
        Step::Standard => "Setup is open.",
        _ => "",
    };
    buttons = buttons.child(
        text_signal(move || {
            let note = note.get();
            if note.is_empty() {
                status.to_owned()
            } else {
                note
            }
        })
        .role(Role::Status)
        .grow()
        .flex_basis(0.)
        .min_w(0.)
        .text_wrap(true)
        .text_size(13.)
        .text_color(c.secondary),
    );
    if !busy {
        let window = setup.window.clone();
        let label = if go.is_some() && !matches!(step, Step::Done { .. }) {
            "Cancel"
        } else {
            "Close"
        };
        buttons = buttons
            .child(action("setup-close", label, false, c).on_click(move || window.request_close()));
    }
    if let Some(label) = go {
        let setup = setup.clone();
        let step = step.clone();
        buttons = buttons.child(
            action("setup-go", label, true, c).on_click(move || match step {
                Step::Done { .. } => setup.launch(),
                Step::Stopped(_) => setup.install(true),
                _ => setup.install(false),
            }),
        );
    }
    card.child(buttons)
}

fn window(setup: Setup, offset: Signal<f32>) -> View {
    let mark = art::mark();
    let backdrop = art::backdrop_svg(WIDTH, HEIGHT);
    component(move |cx| {
        let system = Themes::of(&cx.runtime());
        let watch = setup.step.clone();
        let setup = setup.clone();
        let offset = offset.clone();
        let backdrop = backdrop.clone();
        let body = switch_keeping_focus(
            move || (watch.get(), system.system_preferences().increased_contrast),
            move |(step, contrast), _| {
                let c = colors(contrast);
                let words = setup.words(&step);
                let mut column = column()
                    .absolute()
                    .top(0.)
                    .left(0.)
                    .w_full()
                    .h_full()
                    .pt(CAPTION + 12.)
                    .px(24.)
                    .items_center();
                if let Some(mark) = mark.clone() {
                    column = column.child(
                        svg("", mark)
                            .size(52., 52.)
                            .shrink_0()
                            .pointer_events(false)
                            .accessible_hidden(),
                    );
                }
                let mut page = div()
                    .relative()
                    .w_full()
                    .h_full()
                    .overflow_hidden()
                    .bg(rgb(0x101115))
                    .child(if contrast {
                        div()
                            .absolute()
                            .w_full()
                            .h_full()
                            .bg(rgb(0))
                            .pointer_events(false)
                            .accessible_hidden()
                    } else if let Some(backdrop) = backdrop.clone() {
                        svg("", backdrop)
                            .absolute()
                            .top(0.)
                            .left(0.)
                            .size(WIDTH, HEIGHT)
                            .pointer_events(false)
                            .accessible_hidden()
                    } else {
                        div()
                    });
                page = page.child(column.child(div().h(14.).shrink_0()).child(panel(
                    &setup,
                    &step,
                    words,
                    c,
                    offset.clone(),
                )));
                page
            },
        );
        div()
            .relative()
            .w_full()
            .h_full()
            .overflow_hidden()
            .bg(rgb(0x101115))
            .child(body)
            .child(
                div()
                    .absolute()
                    .top(0.)
                    .left(0.)
                    .w_full()
                    .h(CAPTION)
                    .window_drag(),
            )
    })
}

fn build(cx: &mut WindowContext) {
    let c = colors(false);
    cx.ui.theme().register(
        Theme::new("snaplauncher-setup", ThemeKind::Dark)
            .extending(zgx::theme::DARK)
            .with(tok::ACCENT, c.accent)
            .with(tok::TEXT_PRIMARY, c.primary)
            .with(tok::TEXT_SECONDARY, c.secondary)
            .with(tok::FONT_SANS, zgx::text_layout::FontFamily::from("Geist")),
    );
    let _ = cx.ui.theme().set("snaplauncher-setup");
    let step = cx.ui.signal(Step::Start(install::look()));
    let running = step.clone();
    // An installer that was started can't be called back.
    cx.on_close_requested(move || {
        !running.with_untracked(|step| matches!(step, Step::Working { .. } | Step::Standard))
    });
    let offset = cx.ui.signal(0_f32);
    let setup = Setup {
        step,
        note: cx.ui.signal(String::new()),
        tasks: cx.tasks.clone(),
        window: cx.window.clone(),
    };
    setup.look();
    cx.render(window(setup, offset));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Silent installs (winget, Scoop, test-setup.ps1) go straight to the
    // embedded installer and pass its exit code through.
    if install::is_silent(&args) {
        let forwarded = install::silent_arguments(&args);
        let code = match install::run_raw(&forwarded) {
            Ok(code) => code,
            Err(error) => {
                eprintln!("SnapLauncher setup: {error}");
                1
            }
        };
        std::process::exit(code);
    }
    if std::env::var_os("ZGX_D3D11").is_none() {
        // SAFETY: no other thread is running yet.
        unsafe { std::env::set_var("ZGX_D3D11", "1") };
    }
    let geist: &[u8] = include_bytes!("../../snaplauncher/fonts/Geist.ttf");
    let opened = Rc::new(std::cell::Cell::new(false));
    let shown = opened.clone();
    let run = Application::new()
        .font(FontData::new(Arc::<[u8]>::from(geist))?)
        .window(WindowOptions {
            title: "SnapLauncher Setup".into(),
            titlebar: Titlebar::Inset,
            caption_height: Some(f64::from(CAPTION)),
            width: f64::from(WIDTH),
            height: f64::from(HEIGHT),
            resizable: false,
            ..Default::default()
        })
        .run(move |cx| {
            shown.set(true);
            build(cx);
        });
    // Without a window there is still the standard installer.
    if run.is_err() && !opened.get() {
        install::run(&[]);
        return Ok(());
    }
    run
}

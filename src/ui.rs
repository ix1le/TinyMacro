use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, AnyView, App, Context, Div, Entity, FocusHandle, FontWeight,
    KeyDownEvent, MouseButton, ScrollHandle, SharedString, Stateful, Window, WindowControlArea, div,
    img, prelude::*, px, rgb, size, svg,
};

use crate::app::*;
use crate::input::{Changed, NumInput};
use crate::theme::*;

const REPO: &str = "https://github.com/ix1le/TinyMacro";

#[derive(Clone, Copy, PartialEq)]
enum Page { Main, Settings, Segments }

struct Fonts { ui: SharedString, mono: SharedString }
impl gpui::Global for Fonts {}

pub fn mono(cx: &App) -> SharedString {
    cx.global::<Fonts>().mono.clone()
}

fn pick_font(installed: &[String], wanted: &[&str], fallback: &str) -> SharedString {
    wanted
        .iter()
        .find(|w| installed.iter().any(|n| n == *w))
        .copied()
        .unwrap_or(fallback)
        .to_string()
        .into()
}

pub struct TinyMacro {
    backend: Arc<Backend>,
    state: State,
    page: Page,
    speed: Entity<NumInput>,
    repeat: Entity<NumInput>,
    interval: Entity<NumInput>,
    focus: FocusHandle,
    cancel_replace: FocusHandle,
    showing_replacement: bool,
    scroll: ScrollHandle,
    new_version: Option<String>,
    checked: bool,
}

impl TinyMacro {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let names = cx.text_system().all_font_names();
        cx.set_global(Fonts {
            ui: pick_font(&names, &["Inter", "Geist", "Segoe UI Variable Text", "Segoe UI"], ".SystemUIFont"),
            mono: pick_font(&names, &["JetBrains Mono", "Geist Mono", "Cascadia Mono", "Consolas"], "DejaVu Sans Mono"),
        });

        let speed = cx.new(|cx| NumInput::new(window, cx));
        let repeat = cx.new(|cx| NumInput::new(window, cx));
        let interval = cx.new(|cx| NumInput::new(window, cx));

        cx.subscribe(&speed, |this, input, e: &Changed, cx| match parse_num(if e.0.is_empty() { "1" } else { &e.0 }) {
            Some(v) => {
                let v = v.clamp(0.1, 100.);
                input.update(cx, |i, _| i.set(fmt_num(v)));
                this.send(Command::Speed(v), cx);
            }
            None => cx.notify(),
        })
        .detach();
        cx.subscribe(&repeat, |this, input, e: &Changed, cx| match parse_num(if e.0.is_empty() { "0" } else { &e.0 }) {
            Some(v) => {
                let v = v.min(100_000.) as u32;
                input.update(cx, |i, _| i.set(v.to_string()));
                this.send(Command::Repeat(v), cx);
            }
            None => cx.notify(),
        })
        .detach();
        cx.subscribe(&interval, |this, input, e: &Changed, cx| match parse_num(if e.0.is_empty() { "0" } else { &e.0 }) {
            Some(v) => {
                input.update(cx, |i, _| i.set(fmt_num(v)));
                this.send(Command::IntervalMin(v), cx);
            }
            None => cx.notify(),
        })
        .detach();

        let (backend, changes) = Backend::start();
        cx.spawn(async move |this, cx| {
            while changes.recv().await.is_ok() {
                let alive = this.update(cx, |this: &mut Self, cx| {
                    this.state = this.backend.view();
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        let on_quit = backend.clone();
        App::on_app_quit(cx, move |_| {
            on_quit.shutdown();
            async {}
        })
        .detach();
        hide_native_border(window);
        let state = backend.view();
        if state.cfg.always_on_top {
            set_always_on_top(window, true);
        }

        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                cx.notify();
            }
        }).detach();

        Self {
            backend,
            state,
            page: Page::Main,
            speed,
            repeat,
            interval,
            focus,
            cancel_replace: cx.focus_handle(),
            showing_replacement: false,
            scroll: ScrollHandle::new(),
            new_version: None,
            checked: false,
        }
    }

    fn send(&mut self, command: Command, cx: &mut Context<Self>) {
        self.backend.handle(command);
        self.state = self.backend.view();
        cx.notify();
    }

    fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Settings && page != Page::Settings {
            self.backend.handle(Command::CancelCapture);
        }
        window.focus(&self.focus, cx);
        self.page = page;
        if page == Page::Settings {
            self.check_update(cx);
        }
        cx.notify();
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.checked, true) {
            return;
        }
        let request = cx.background_executor().spawn(async {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(8)))
                .build()
                .into();
            let body = agent
                .get("https://api.github.com/repos/ix1le/TinyMacro/releases/latest")
                .header("Accept", "application/vnd.github+json")
                .header("User-Agent", "TinyMacro")
                .call()
                .ok()?
                .body_mut()
                .read_json::<serde_json::Value>()
                .ok()?;
            body["tag_name"].as_str().map(str::to_string)
        });
        cx.spawn(async move |this, cx| {
            if let Some(tag) = request.await.filter(|t| is_newer(t, env!("CARGO_PKG_VERSION"))) {
                this.update(cx, |this, cx| {
                    this.new_version = Some(tag);
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn titlebar(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let available = !s.confirm_open && !s.review_recording && !s.file_dialog;
        let idle = available && s.phase == Phase::Idle;
        let logo = img("logo.png").size(px(16.)).flex_none();
        let drag = div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(logo)
            .child(div().ml(px(8.)).font_weight(FontWeight::MEDIUM).child("TinyMacro"));

        div()
            .flex()
            .items_center()
            .h(px(32.))
            .mx(px(-14.))
            .pl(px(14.))
            .pr(px(10.))
            .child(drag)
            .child(icon_button("open", "Open macro", 14., idle, false, cx, |t, _, cx| t.send(Command::OpenFile, cx)))
            .child(icon_button("save", "Save", 14., idle && !s.segments.is_empty(), false, cx, |t, _, cx| t.send(Command::SaveFile, cx)))
            .child(icon_button("edit", "Edit in Notepad (saved changes reload automatically)", 14., idle && s.has_path, false, cx, |t, _, cx| t.send(Command::EditFile, cx)))
            .child(icon_button("settings", "Settings", 14., available, self.page == Page::Settings, cx, |t, window, cx| {
                let next = if t.page == Page::Settings { Page::Main } else { Page::Settings };
                t.go(next, window, cx);
            }))
            .child(div().w(px(9.)))
            .child(icon_button("min", "Minimize", 12., true, false, cx, |_, window, _| window.minimize_window()))
            .child(icon_button("close", "Close", 12., true, false, cx, |_, _, cx| cx.quit()))
    }

    fn main_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let idle = s.phase == Phase::Idle;

        let mut head = String::from("Ready");
        let mut detail = String::new();
        if s.capturing.is_some() {
            head = "Press a key".into();
            detail = "Esc cancels".into();
        } else {
            match s.phase {
                Phase::Armed => {
                    head = if s.text.is_empty() { "Get ready".into() } else { shorten(&s.text) };
                    detail = "switch to the game".into();
                }
                Phase::Recording => {
                    head = format!("Recording {:.1} s", s.rec_elapsed);
                    detail = format!("{} mark", s.cfg.cut);
                    if s.rec_cuts > 0 {
                        detail += &format!(" ({})", s.rec_cuts);
                    }
                }
                Phase::Playing => {
                    head = match s.next_run {
                        Some(n) => format!("Next run in {}:{:02}", n / 60, n % 60),
                        None if s.text.is_empty() => "Playing".into(),
                        None => shorten(&s.text),
                    };
                }
                Phase::Idle if !s.text.is_empty() => head = shorten(&s.text),
                Phase::Idle => {}
            }
        }

        let full = s.text.clone();
        let mut headline = status_headline(head);
        if !full.is_empty() {
            headline = headline.tooltip(tip(full));
        }

        let status = status_row()
            .child(headline)
            .when(!detail.is_empty(), |d| {
                d.child(div().flex_none().text_color(rgb(DIM2)).child("·"))
                    .child(div().min_w_0().flex_shrink(100.).truncate().text_size(px(12.5)).text_color(rgb(DIM)).child(detail))
            });

        let (label, bg, bg_hover, border, fg) = match s.phase {
            Phase::Recording => ("Stop", 0x2E1A16, 0x3A201A, RED, 0xFFB4A3),
            Phase::Armed => ("Cancel", 0x2E2814, 0x3A3219, 0x8A6A1F, 0xF0D58A),
            _ => ("Record", BG, BTN_HI, BTN_BORDER, TEXT),
        };
        let dot = div().mx(px(1.)).size(px(8.)).flex_none();
        let dot: AnyElement = match s.phase {
            Phase::Recording => dot
                .rounded(px(2.))
                .bg(rgb(RED))
                .with_animation("blink", Animation::new(Duration::from_secs(1)).repeat(), |d, t| {
                    d.opacity(if (0.25..0.75).contains(&t) { 0.25 } else { 1. })
                })
                .into_any_element(),
            Phase::Armed => dot.rounded_full().bg(rgb(AMBER)).into_any_element(),
            _ => dot.rounded_full().bg(rgb(RED)).into_any_element(),
        };
        let record = main_button("rec", bg, bg_hover, border, border, fg, s.phase != Phase::Playing)
            .child(dot)
            .child(button_text(label, s.cfg.rec.clone(), rgb(DIM).into(), mono(cx)))
            .when(s.phase != Phase::Playing, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::RecordClick, cx))));

        let playing = s.phase == Phase::Playing;
        let enabled = idle || playing;
        let (bg, bg_hover, fg) = if playing { (RED, 0xE64A28, BG) } else { (ACCENT, ACCENT_HI, ON_ACCENT) };
        let icon: AnyElement = if playing {
            div().mx(px(1.)).size(px(8.)).flex_none().rounded(px(2.)).bg(rgb(fg)).into_any_element()
        } else {
            svg().path("play.svg").ml(px(3.)).mr(px(2.)).size(px(10.)).flex_none().text_color(rgb(fg)).into_any_element()
        };
        let mut key_color: gpui::Hsla = rgb(fg).into();
        key_color.a = 0.75;
        let play = main_button("play", bg, bg_hover, bg, bg_hover, fg, enabled)
            .child(icon)
            .child(button_text(if playing { "Stop" } else { "Play" }, s.cfg.play.clone(), key_color, mono(cx)))
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::PlayClick, cx))));

        let file = match &s.file_name {
            Some(n) if s.dirty => format!("{n} *"),
            Some(n) => n.clone(),
            None => "(unsaved)".into(),
        };
        let many = s.segments.len() >= 2;
        let stats = div()
            .id("stats")
            .flex()
            .flex_none()
            .items_center()
            .ml_auto()
            .mr(px(-4.))
            .px(px(4.))
            .py(px(3.))
            .rounded(px(5.))
            .font_family(mono(cx))
            .text_size(px(12.))
            .line_height(px(12.))
            .text_color(rgb(DIM))
            .child(format!("{} seg", s.segments.len()))
            .child(div().mx(px(7.)).w(px(1.)).h(px(11.)).bg(rgb(LINE)))
            .child(format!("{:.1}s", s.total_secs))
            .when(!idle, |d| d.invisible())
            .when(idle && many, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                    .tooltip(tip("Segments"))
                    .on_click(cx.listener(|t, _, window, cx| t.go(Page::Segments, window, cx)))
            });
        let foot = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_w_0()
            .h(px(18.))
            .mt(px(13.))
            .mx(px(2.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.5))
                    .text_color(rgb(0xB8B8B8))
                    .child(svg().path("file.svg").size(px(13.)).flex_none().text_color(rgb(DIM)))
                    .child(div().id("fname").min_w_0().truncate().tooltip(tip(file.clone())).child(file)),
            )
            .child(stats);

        div()
            .flex()
            .flex_col()
            .child(status)
            .when(s.backup_failed, |d| d.child(draft_backup_warning()))
            .when(!s.toast.is_empty(), |d| {
                d.child(div().mt(px(6.)).mx(px(2.)).text_size(px(12.)).text_color(rgb(0xFF8A70)).child(s.toast.clone()))
            })
            .child(div().flex().gap(px(8.)).mt(px(9.)).child(record).child(play))
            .child(foot)
    }

    fn replacement_page(&self, cx: &mut Context<Self>) -> Div {
        let message = "Save changes before opening another macro?";
        let enabled = !self.state.file_dialog;
        let cancel = main_button("cancel-replacement", BG, BTN_HI, BTN_BORDER, BTN_BORDER, TEXT, enabled)
            .flex_none()
            .justify_center()
            .track_focus(&self.cancel_replace)
            .focus_visible(|d| d.border_color(rgb(DIM)))
            .child("Cancel")
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::CancelReplacement, cx))));
        let discard = main_button("discard-replacement", BG, BTN_HI, BTN_BORDER, BTN_BORDER, TEXT, enabled)
            .flex_none()
            .justify_center()
            .child("Discard")
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::DiscardAndContinue, cx))));
        let save = main_button("save-replacement", ACCENT, ACCENT_HI, ACCENT, ACCENT_HI, ON_ACCENT, enabled)
            .justify_center()
            .whitespace_nowrap()
            .child("Save & continue")
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::SaveAndContinue, cx))));
        div()
            .flex()
            .flex_col()
            .child(status_row().child(status_headline("Unsaved macro")))
            .child(div().mx(px(2.)).mt(px(2.)).text_size(px(12.5)).text_color(rgb(DIM)).child(message))
            .when(self.state.backup_failed, |d| d.child(draft_backup_warning()))
            .when(!self.state.toast.is_empty(), |d| {
                d.child(div().mx(px(2.)).mt(px(6.)).text_size(px(12.)).text_color(rgb(0xFF8A70)).child(self.state.toast.clone()))
            })
            .child(div().flex().gap(px(8.)).mt(px(9.)).child(cancel).child(discard).child(save))
    }

    fn recording_review_page(&self, cx: &mut Context<Self>) -> Div {
        let enabled = !self.state.file_dialog;
        let previous = main_button("keep-previous", BG, BTN_HI, BTN_BORDER, BTN_BORDER, TEXT, enabled)
            .flex_none()
            .px(px(8.))
            .justify_center()
            .track_focus(&self.cancel_replace)
            .focus_visible(|d| d.border_color(rgb(DIM)))
            .child("Keep old")
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::KeepPreviousRecording, cx))));
        let save = main_button("save-and-use-new", ACCENT, ACCENT_HI, ACCENT, ACCENT_HI, ON_ACCENT, enabled)
            .px(px(8.))
            .justify_center()
            .whitespace_nowrap()
            .child("Save & use new")
            .tooltip(tip("Save the previous macro, then use the new recording"))
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::SaveAndUseNewRecording, cx))));
        let new = main_button("use-new", BG, BTN_HI, BTN_BORDER, BTN_BORDER, TEXT, enabled)
            .flex_none()
            .px(px(8.))
            .justify_center()
            .child("Use new")
            .when(enabled, |d| d.on_click(cx.listener(|t, _, _, cx| t.send(Command::UseNewRecording, cx))));
        div()
            .flex()
            .flex_col()
            .child(status_row().child(status_headline("Unsaved macro")))
            .child(div().mx(px(2.)).mt(px(2.)).text_size(px(12.5)).text_color(rgb(DIM))
                .child("Replace the previous unsaved macro?"))
            .when(!self.state.toast.is_empty(), |d| {
                d.child(div().mx(px(2.)).mt(px(6.)).text_size(px(12.)).text_color(rgb(0xFF8A70)).child(self.state.toast.clone()))
            })
            .child(div().flex().gap(px(8.)).mt(px(9.)).child(previous).child(new).child(save))
    }

    fn settings_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let (speed, repeat, interval) = (fmt_num(s.cfg.speed), s.repeat.to_string(), fmt_num(s.interval_min));
        self.speed.update(cx, |i, _| i.sync(speed, window));
        self.repeat.update(cx, |i, _| i.sync(repeat, window));
        self.interval.update(cx, |i, _| i.sync(interval, window));

        let s = &self.state;
        let idle = s.phase == Phase::Idle;
        let (from_start, on_top, mouse) = (s.interval_from_start, s.cfg.always_on_top, s.cfg.mouse);

        let playback = section("Playback")
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(field("Speed ×", self.speed.clone()))
                    .child(field("Repeats", self.repeat.clone()))
                    .child(field("Pause, min", self.interval.clone())),
            )
            .child(
                div().flex().items_center().min_h(px(25.)).mt(px(8.)).text_size(px(12.5)).child(
                    checkbox("from-start", "Count the pause from the start of a run", from_start)
                        .on_click(cx.listener(move |t, _, _, cx| t.send(Command::FromStart(!from_start), cx))),
                ),
            )
            .child(hint("0 repeats = forever"));

        let keys = [(Slot::Rec, "Record", &s.cfg.rec), (Slot::Play, "Play", &s.cfg.play), (Slot::Cut, "Split", &s.cfg.cut)];
        let mono_font = mono(cx);
        let hotkeys = section("Hotkeys")
            .child(div().flex().gap(px(8.)).children(keys.into_iter().map(|(slot, name, key)| {
                let capturing = s.capturing == Some(slot);
                let button = div()
                    .id(name)
                    .h(px(24.))
                    .w_full()
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .border_1()
                    .font_family(mono_font.clone())
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(11.5))
                    .border_color(rgb(if capturing { ACCENT } else { LINE }))
                    .bg(rgb(if capturing { ACCENT } else { KEY_BG }))
                    .text_color(rgb(if capturing { ON_ACCENT } else { TEXT }))
                    .child(div().min_w_0().truncate().child(if capturing { "Press…".to_string() } else { key.clone() }))
                    .when(!capturing && !idle, |d| d.opacity(0.45))
                    .when(!capturing && idle, |d| {
                        d.cursor_pointer()
                            .hover(|d| d.bg(rgb(KEY_HI)))
                            .on_click(cx.listener(move |t, _, window, cx| {
                                window.focus(&t.focus, cx);
                                t.send(Command::CaptureHotkey(slot), cx);
                            }))
                    });
                field(name, button)
            })))
            .child(hint("Combos work too (Ctrl+F8). Esc to cancel."));

        let segmented = |id: &'static str, label: &'static str, value: Mouse, cx: &mut Context<Self>| {
            let on = mouse == value;
            div()
                .id(id)
                .flex_1()
                .h(px(22.))
                .px(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(if on { ON_ACCENT } else { DIM }))
                .when(on, |d| d.bg(rgb(ACCENT)))
                .when(!on, |d| d.hover(|d| d.text_color(rgb(TEXT))))
                .on_click(cx.listener(move |t, _, _, cx| t.send(Command::MouseMode(value), cx)))
                .child(label)
        };
        let mouse_section = section("Mouse while recording")
            .child(
                div()
                    .flex()
                    .w_full()
                    .p(px(2.))
                    .gap(px(2.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(LINE))
                    .bg(rgb(KEY_BG))
                    .child(segmented("rel", "Raw input", Mouse::Rel, cx))
                    .child(segmented("abs", "Screen coordinates", Mouse::Abs, cx)),
            )
            .child(hint(match mouse {
                Mouse::Rel => "For cameras. Windows may scale cursor movement.",
                Mouse::Abs => "Exact screen positions, e.g. UI clicks.",
            }));

        let bottom = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .min_h(px(25.))
            .mx(px(2.))
            .text_size(px(12.5))
            .child(checkbox("on-top", "Always on top", on_top).on_click(cx.listener(move |t, _, window, cx| {
                set_always_on_top(window, !on_top);
                t.send(Command::AlwaysOnTop(!on_top), cx);
            })))
            .child(
                link_button("folder", "Macros folder")
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(BTN_HI)))
                    .on_click(cx.listener(|t, _, _, cx| t.send(Command::OpenMacrosDir, cx))),
            );

        let (text, url, color) = match &self.new_version {
            Some(v) => (format!("{} available", fmt_ver(v)), format!("{REPO}/releases"), ACCENT_TEXT),
            None => ("GitHub".to_string(), REPO.to_string(), DIM),
        };
        let version = div()
            .flex()
            .justify_center()
            .gap(px(3.))
            .mt(px(12.))
            .text_size(px(11.))
            .text_color(rgb(DIM2))
            .child(format!("{} ·", fmt_ver(env!("CARGO_PKG_VERSION"))))
            .child(
                div()
                    .id("repo")
                    .underline()
                    .cursor_pointer()
                    .text_color(rgb(color))
                    .when(self.new_version.is_none(), |d| d.hover(|d| d.text_color(rgb(TEXT))))
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child(text),
            );

        div()
            .flex()
            .flex_col()
            .child(self.page_head("Settings", cx))
            .child(playback)
            .child(hotkeys)
            .child(mouse_section)
            .child(bottom)
            .child(version)
    }

    fn page_head(&self, title: &'static str, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .mt(px(10.))
            .mb(px(8.))
            .mx(px(2.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .id("done")
                    .h(px(24.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .bg(rgb(ACCENT))
                    .text_color(rgb(ON_ACCENT))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(ACCENT_HI)).border_color(rgb(ACCENT_HI)))
                    .on_click(cx.listener(|t, _, window, cx| t.go(Page::Main, window, cx)))
                    .child("Done"),
            )
    }

    fn segments_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.state;
        let idle = s.phase == Phase::Idle;
        let mono_font = mono(cx);

        let rows: Vec<_> = s
            .segments
            .iter()
            .enumerate()
            .map(|(i, g)| {
                let default_name = g.name.strip_prefix("Segment ").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
                let name = if default_name { (i + 1).to_string() } else { format!("{}. {}", i + 1, g.name) };
                let action = |id: &'static str, label: &'static str, title: &'static str, kind: SegKind, cx: &mut Context<Self>| {
                    link_button((id, i), label)
                        .flex_none()
                        .h(px(22.))
                        .px(px(8.))
                        .text_size(px(11.5))
                        .tooltip(tip(title))
                        .when(!idle, |d| d.opacity(0.4))
                        .when(idle, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(BTN_HI)))
                                .on_click(cx.listener(move |t, _, window, cx| {
                                    t.send(Command::SegmentAction { index: i, kind }, cx);
                                    t.go(Page::Main, window, cx);
                                }))
                        })
                };
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .mb(px(6.))
                    .py(px(6.))
                    .pl(px(10.))
                    .pr(px(6.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(rgb(PANEL_BORDER))
                    .bg(rgb(PANEL))
                    .child(div().id(("name", i)).flex_1().min_w_0().truncate().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).tooltip(tip(g.name.clone())).child(name))
                    .child(div().flex_none().mr(px(4.)).font_family(mono_font.clone()).text_size(px(11.)).text_color(rgb(DIM)).child(format!("{:.1} s", g.dur)))
                    .child(action("redo", "Redo", "Record this segment again", SegKind::Rerecord, cx))
                    .child(action("only", "Only", "Play this segment once", SegKind::Only, cx))
                    .child(action("from", "From", "Start here, then repeat the full route", SegKind::From, cx))
            })
            .collect();

        let max = f32::from(self.scroll.max_offset().y);
        let view = f32::from(self.scroll.bounds().size.height);
        let thumb = (max > 0.5 && view > 0.).then(|| {
            let h = view * view / (view + max);
            let pos = (-f32::from(self.scroll.offset().y)).clamp(0., max);
            let top = (view - h) * (pos / max);
            div().absolute().right(px(-2.)).top(px(top)).w(px(6.)).h(px(h)).rounded(px(3.)).bg(rgb(LINE))
        });

        div()
            .flex()
            .flex_col()
            .child(self.page_head("Segments", cx))
            .child(hint("Re-recording replaces only the chosen segment. Press Save to keep the result.").mt(px(-2.)).mb(px(8.)).mx(px(2.)))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("list")
                            .flex()
                            .flex_col()
                            .max_h(px(214.))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                            .children(rows),
                    )
                    .children(thumb),
            )
    }
}

impl Render for TinyMacro {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.page == Page::Segments && self.state.segments.len() < 2 {
            self.page = Page::Main;
        }
        let confirming = self.state.confirm_open || self.state.review_recording;
        if confirming != self.showing_replacement {
            let confirm_open = self.state.confirm_open;
            let focus = if confirm_open { self.cancel_replace.clone() } else { self.focus.clone() };
            window.defer(cx, move |window, cx| {
                if confirm_open {
                    window.activate_window();
                }
                window.focus(&focus, cx);
            });
            self.showing_replacement = confirming;
        }
        let content = if self.state.review_recording {
            self.recording_review_page(cx)
        } else if self.state.confirm_open {
            self.replacement_page(cx)
        } else {
            match self.page {
                Page::Main => self.main_page(cx),
                Page::Settings => self.settings_page(window, cx),
                Page::Segments => self.segments_page(cx),
            }
        };

        let win = div()
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .px(px(14.))
            .pb(px(15.))
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(BG))
            .overflow_hidden()
            .child(self.titlebar(cx))
            .child(content);

        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(cx.global::<Fonts>().ui.clone())
            .text_size(px(13.))
            .line_height(gpui::relative(1.25))
            .text_color(rgb(TEXT))
            .track_focus(&self.focus)
            .when(confirming, |d| d.on_key_down(cx.listener(|t, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape"
                    || (e.keystroke.key == "enter" && t.cancel_replace.is_focused(window))
                {
                    let command = if t.state.review_recording {
                        Command::KeepPreviousRecording
                    } else {
                        Command::CancelReplacement
                    };
                    t.send(command, cx);
                }
            })))
            .on_children_prepainted(|bounds, window, cx| {
                let Some(win) = bounds.first() else { return };
                let height = px(f32::from(win.size.height).ceil().clamp(100., 800.));
                let current = window.viewport_size();
                if window.is_window_active() && (f32::from(current.height) - f32::from(height)).abs() >= 1. {
                    window.defer(cx, move |window, _| {
                        if window.is_window_active() {
                            window.resize(size(current.width, height));
                        }
                    });
                }
            })
            .child(win)
    }
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(240.))
            .px(px(7.))
            .py(px(3.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(PANEL))
            .font_family(cx.global::<Fonts>().ui.clone())
            .text_size(px(11.))
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

fn icon_button(
    name: &'static str,
    title: &'static str,
    icon: f32,
    enabled: bool,
    on: bool,
    cx: &mut Context<TinyMacro>,
    action: impl Fn(&mut TinyMacro, &mut Window, &mut Context<TinyMacro>) + 'static,
) -> Stateful<Div> {
    let (hover_bg, hover_fg) = if name == "close" { (0xE5484D, 0xFFFFFF) } else { (HOVER, TEXT) };
    let glyph = svg()
        .path(format!("{name}.svg"))
        .size(px(icon))
        .text_color(rgb(if on { TEXT } else { DIM }))
        .when(enabled, |s| s.group_hover(name, move |s| s.text_color(rgb(hover_fg))));
    div()
        .id(name)
        .group(name)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(6.))
        .tooltip(tip(title))
        .when(on, |d| d.bg(rgb(HOVER)))
        .when(!enabled, |d| d.opacity(0.35))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |d| d.bg(rgb(hover_bg)))
                .active(|d| d.bg(rgb(0x303030)))
                .on_click(cx.listener(move |t, _, window, cx| action(t, window, cx)))
        })
        .child(glyph)
}

fn draft_backup_warning() -> Div {
    div().mt(px(6.)).mx(px(2.)).text_size(px(12.)).text_color(rgb(0xFF8A70))
        .child("Draft backup failed. Use Save to keep this macro.")
}

fn status_row() -> Div {
    div().flex().items_center().gap(px(7.)).h(px(20.)).min_w_0().mt(px(11.)).mx(px(2.))
}

fn status_headline(text: impl Into<SharedString>) -> Stateful<Div> {
    div().id("headline").min_w_0().max_w_full().flex_shrink(1.).truncate()
        .font_weight(FontWeight::SEMIBOLD).child(text.into())
}

fn main_button(id: &'static str, bg: u32, bg_hover: u32, border: u32, border_hover: u32, fg: u32, enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap(px(9.))
        .h(px(36.))
        .px(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(px(13.))
        .when(!enabled, |d| d.opacity(0.45))
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(move |d| d.bg(rgb(bg_hover)).border_color(rgb(border_hover)))
                .active(|d| d.top(px(0.5)))
        })
}

fn button_text(label: &'static str, key: String, key_color: gpui::Hsla, mono: SharedString) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .items_baseline()
        .justify_between()
        .child(div().whitespace_nowrap().child(label))
        .child(div().whitespace_nowrap().font_family(mono).font_weight(FontWeight::MEDIUM).text_size(px(11.)).line_height(px(11.)).text_color(key_color).child(key))
}

fn section(title: &str) -> Div {
    let caps = div()
        .flex()
        .mb(px(5.))
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(DIM2))
        .children(title.to_uppercase().chars().map(|c| {
            div().child(if c == ' ' { "\u{a0}".to_string() } else { c.to_string() })
        }));
    div()
        .flex()
        .flex_col()
        .mb(px(6.))
        .pt(px(8.))
        .px(px(11.))
        .pb(px(9.))
        .rounded(px(10.))
        .border_1()
        .border_color(rgb(PANEL_BORDER))
        .bg(rgb(PANEL))
        .child(caps)
}

fn hint(text: &'static str) -> Div {
    div().mt(px(6.)).text_size(px(11.)).line_height(gpui::relative(1.35)).text_color(rgb(DIM2)).child(text)
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .child(div().mb(px(4.)).text_size(px(11.)).whitespace_nowrap().text_color(rgb(DIM2)).child(label))
        .child(control)
}

fn checkbox(id: &'static str, label: &'static str, checked: bool) -> Stateful<Div> {
    let square = div()
        .size(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(if checked { ACCENT } else { 0x858585 }))
        .bg(rgb(if checked { ACCENT } else { 0x3B3B3B }))
        .when(checked, |d| d.child(svg().path("check.svg").size(px(11.)).text_color(rgb(0xFFFFFF))));
    div().id(id).flex().items_center().gap(px(8.)).cursor_pointer().child(square).child(label)
}

fn link_button(id: impl Into<gpui::ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(24.))
        .px(px(10.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(LINE))
        .bg(rgb(FIELD))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .child(label)
}

fn shorten(text: &str) -> String {
    let t = match text {
        "Empty recording — nothing was captured" => "Nothing captured",
        "Recording ready. Press Save." => "Recording ready",
        "Nothing to play: the macro is empty" => "Macro is empty",
        "The macro has no actions" => "No actions",
        "This key is already used by another action" => "Key already in use",
        other => other,
    };
    if t.starts_with("Hotkey set") {
        return "Hotkey set".into();
    }
    t.split(" — ").next().unwrap_or(t).to_string()
}

fn fmt_num(v: f64) -> String {
    ((v * 1000.).round() / 1000.).to_string()
}

fn parse_num(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.)
}

fn ver_parts(v: &str) -> Vec<u32> {
    v.trim_start_matches(['v', 'V']).split('.').map(|n| n.parse().unwrap_or(0)).collect()
}

fn fmt_ver(v: &str) -> String {
    let mut p: Vec<&str> = v.trim_start_matches(['v', 'V']).split('.').collect();
    if p.len() == 3 && p[2] == "0" {
        p.pop();
    }
    format!("v{}", p.join("."))
}

fn is_newer(a: &str, b: &str) -> bool {
    let (mut x, mut y) = (ver_parts(a), ver_parts(b));
    let n = x.len().max(y.len());
    x.resize(n, 0);
    y.resize(n, 0);
    x > y
}

#[cfg(windows)]
fn hide_native_border(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(hwnd: isize, attribute: u32, value: *const u32, size: u32) -> i32;
    }
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else { return };
    unsafe { DwmSetWindowAttribute(win32.hwnd.get(), DWMWA_BORDER_COLOR, &DWMWA_COLOR_NONE, 4) };
}

#[cfg(not(windows))]
fn hide_native_border(_: &Window) {}

#[cfg(windows)]
fn set_always_on_top(window: &Window, on: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else { return };
    let hwnd = win32.hwnd.get();
    std::thread::spawn(move || unsafe {
        let after = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
        SetWindowPos(hwnd, after, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    });
}

#[cfg(not(windows))]
fn set_always_on_top(_: &Window, _: bool) {}

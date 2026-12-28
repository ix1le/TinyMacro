use gpui::{
    App, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, KeyDownEvent,
    Window, actions, div, prelude::*, px, rgb,
};

use crate::theme::*;

actions!(num_input, [Backspace, Delete, Left, Right, Home, End, SelectAll, Copy, Paste, Commit]);

pub fn bind_keys(cx: &mut App) {
    let c = Some("NumInput");
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, c),
        KeyBinding::new("delete", Delete, c),
        KeyBinding::new("left", Left, c),
        KeyBinding::new("right", Right, c),
        KeyBinding::new("home", Home, c),
        KeyBinding::new("end", End, c),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-a" } else { "ctrl-a" }, SelectAll, c),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" }, Copy, c),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" }, Paste, c),
        KeyBinding::new("enter", Commit, c),
        KeyBinding::new("escape", Commit, c),
    ]);
}

pub struct Changed(pub String);

pub struct NumInput {
    text: String,
    cursor: usize,
    selected: bool,
    edited: bool,
    focus: FocusHandle,
}

impl EventEmitter<Changed> for NumInput {}

impl Focusable for NumInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NumInput {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_blur(&focus, window, |this, _, cx| this.commit(cx)).detach();
        Self { text: String::new(), cursor: 0, selected: false, edited: false, focus }
    }

    pub fn sync(&mut self, value: String, window: &Window) {
        if !self.focus.is_focused(window) {
            self.set(value);
        }
    }

    pub fn set(&mut self, value: String) {
        self.cursor = value.len();
        self.text = value;
        self.selected = false;
        self.edited = false;
    }

    fn commit(&mut self, cx: &mut Context<Self>) {
        self.selected = false;
        if std::mem::take(&mut self.edited) {
            cx.emit(Changed(self.text.clone()));
        }
        cx.notify();
    }

    fn insert(&mut self, s: &str) {
        let s: String = s
            .chars()
            .map(|c| if c == ',' { '.' } else { c })
            .filter(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if s.is_empty() {
            return;
        }
        if std::mem::take(&mut self.selected) {
            self.text.clear();
            self.cursor = 0;
        }
        if self.text.len() + s.len() <= 8 {
            self.text.insert_str(self.cursor, &s);
            self.cursor += s.len();
            self.edited = true;
        }
    }

    fn erase(&mut self, back: bool) {
        if std::mem::take(&mut self.selected) {
            self.text.clear();
            self.cursor = 0;
        } else if back && self.cursor > 0 {
            self.cursor -= 1;
            self.text.remove(self.cursor);
        } else if !back && self.cursor < self.text.len() {
            self.text.remove(self.cursor);
        } else {
            return;
        }
        self.edited = true;
    }

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        self.cursor = to.min(self.text.len());
        self.selected = false;
        cx.notify();
    }
}

impl Render for NumInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let (head, tail) = self.text.split_at(self.cursor);
        let value = if focused && self.selected {
            div().bg(rgb(ACCENT)).child(self.text.clone())
        } else {
            div()
                .flex()
                .items_center()
                .child(head.to_string())
                .when(focused, |d| d.child(div().w(px(1.)).h(px(14.)).bg(rgb(TEXT))))
                .child(tail.to_string())
        };
        div()
            .id("num")
            .key_context("NumInput")
            .track_focus(&self.focus)
            .w_full()
            .h(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(rgb(if focused { ACCENT_TEXT } else { LINE }))
            .bg(rgb(FIELD))
            .font_family(crate::ui::mono(cx))
            .text_size(px(12.))
            .cursor_text()
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.focus.is_focused(window) {
                    window.blur(cx);
                    this.commit(cx);
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                let m = e.keystroke.modifiers;
                if let Some(ch) = e.keystroke.key_char.as_deref().filter(|_| !m.control && !m.platform) {
                    this.insert(ch);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Backspace, _, cx| { this.erase(true); cx.notify(); }))
            .on_action(cx.listener(|this, _: &Delete, _, cx| { this.erase(false); cx.notify(); }))
            .on_action(cx.listener(|this, _: &Left, _, cx| this.go(this.cursor.saturating_sub(1), cx)))
            .on_action(cx.listener(|this, _: &Right, _, cx| this.go(this.cursor + 1, cx)))
            .on_action(cx.listener(|this, _: &Home, _, cx| this.go(0, cx)))
            .on_action(cx.listener(|this, _: &End, _, cx| this.go(usize::MAX, cx)))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| { this.selected = true; cx.notify(); }))
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(this.text.clone()));
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| {
                if let Some(s) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    this.insert(s.trim());
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Commit, window, cx| {
                this.commit(cx);
                window.blur(cx);
            }))
            .child(value)
    }
}

//! A terminal tab: the user's shell in the project folder (`yaat-terminal`
//! runs it), drawn cell by cell on a canvas. Key bindings act first; every
//! other key goes to the shell. Closing the tab hangs the shell up; the shell
//! exiting closes the tab.
//!
//! History scrolls smoothly (the editor's `SmoothScroll`): the view may sit
//! between two lines, so while scrolled back the screen carries one more
//! line below. Typing returns to the live screen; new output keeps it in view
//! unless the user scrolled away.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, EventEmitter, FocusHandle, Font, FontStyle, FontWeight, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, ScrollEvent, SharedString, StrikethroughStyle,
    TextAlign, TextRun, TouchPhase, UnderlineStyle, WeakEntity, Window, canvas, div, fill, font, outline, point,
    prelude::*, px, size,
};
use yaat_terminal::{
    CursorStyle, Paint, Screen, Size, Terminal, TerminalEvent,
    keys::{self, Mods},
};
use yaat_ui::{
    Theme,
    scroll::SmoothScroll,
    scrollbar::ScrollBar,
    theme::metrics,
};
use serde::{Deserialize, Serialize};

use crate::{
    editor::{CARET_W, EditorSettings},
    shell::registry::{self, Module, Registry, TabKindDef},
    shell::tab::Item,
    terminal::list::{TerminalsEvent, TerminalsView},
};

/// A shell in the project folder; a fresh one after a restart.
pub const TERMINAL: &str = "terminal";
/// The open terminals.
pub const TERMINALS: &str = "terminals";

/// Cell size until the font is measured on first paint.
const FALLBACK_CELL_W: f32 = 8.;
const FALLBACK_CELL_H: f32 = 18.;
/// Thickness of the underline cursor.
const UNDERLINE_CURSOR_H: f32 = 2.;

/// `"terminal"` settings. Font and size default to the editor's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
    /// Row height as a multiple of the font size.
    pub line_height: Option<f32>,
}

impl yaat_core::settings::Settings for TerminalSettings {
    const NAMESPACE: &'static str = "terminal";
    const FIELDS: &'static [yaat_core::settings::Field] = {
        use yaat_core::settings::{Field, Kind};
        &[
            Field { key: "font_family", title: "Font", help: "", kind: Kind::Text { placeholder: "The editor's font" } },
            Field {
                key: "font_size",
                title: "Font size",
                help: "Unset: the editor's.",
                kind: Kind::Number { min: 6., max: 72., step: 1., from: 14. },
            },
            Field {
                key: "line_height",
                title: "Line height",
                help: "A multiple of the font size.",
                kind: Kind::Number { min: 1., max: 3., step: 0.1, from: 1.3 },
            },
        ]
    };
}

pub struct TerminalModule;

impl Module for TerminalModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<TerminalSettings>();
        // Ctrl C and Ctrl V belong to the shell; the shifted ones copy and paste.
        r.command("terminal.copy", "Copy", |_, window, cx| {
            if let Some(view) = focused(window, cx) {
                view.update(cx, |v, cx| v.copy(cx));
            }
        })
        .key("ctrl-shift-c")
        .key_context("Terminal");
        r.command("terminal.paste", "Paste", |_, window, cx| {
            if let Some(view) = focused(window, cx) {
                view.update(cx, |v, cx| v.paste(cx));
            }
        })
        .key("ctrl-shift-v")
        .key("shift-insert")
        .key_context("Terminal");
        r.tab_kind(TabKindDef {
            id: TERMINAL,
            panel: false,
            shows_file: false,
            // A shell may title its tab (the running command, the folder).
            title: Rc::new(|_, _, set| set.cloned().unwrap_or_else(|| "Terminal".into())),
            build: Rc::new(|w, tab, _, cx| {
                let (root, theme) = (w.root().to_path_buf(), w.theme());
                let view = cx.new(|cx| TerminalView::new(root, theme, cx));
                let sub = cx.subscribe(&view, move |this, _, event, cx| match event {
                    TerminalViewEvent::Titled(title) => {
                        let short: String = title.chars().take(24).collect();
                        let short = if short.len() < title.len() { format!("{short}…") } else { short };
                        this.set_tab_title(tab, short.into(), cx);
                    }
                    TerminalViewEvent::Exited => this.close_tab(tab, cx),
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
        r.tab_kind(TabKindDef {
            id: TERMINALS,
            panel: true,
            shows_file: false,
            title: Rc::new(|_, _, _| "Terminals".into()),
            build: Rc::new(|w, tab, _, cx| {
                let theme = w.theme();
                let view = cx.new(|_| TerminalsView::new(theme));
                let sub = cx.subscribe(&view, |this, _, event, cx| match event {
                    TerminalsEvent::Focus(tab) => this.activate_and_focus(*tab, cx),
                    TerminalsEvent::New => this.new_terminal(cx),
                });
                w.keep_subscription(tab, sub);
                Some(Item::new(&view, cx))
            }),
        });
    }
}

/// Every terminal view, to find the focused one for a command.
#[derive(Default)]
struct TerminalViews(Vec<WeakEntity<TerminalView>>);

impl gpui::Global for TerminalViews {}

fn focused(window: &Window, cx: &mut App) -> Option<gpui::Entity<TerminalView>> {
    let all = &mut cx.default_global::<TerminalViews>().0;
    all.retain(|v| v.upgrade().is_some());
    let live: Vec<_> = all.iter().filter_map(WeakEntity::upgrade).collect();
    live.into_iter().find(|v| v.read(cx).focus.is_focused(window))
}

pub enum TerminalViewEvent {
    /// The shell set its title.
    Titled(SharedString),
    /// The shell exited.
    Exited,
}

pub struct TerminalView {
    terminal: Option<Terminal>,
    /// Why there is no shell.
    error: Option<SharedString>,
    screen: Rc<Screen>,
    focus: FocusHandle,
    theme: Theme,
    /// Through history, in pixels from its top; the end is the live screen.
    scroll: SmoothScroll,
    bar: ScrollBar,
    /// Keep the live screen in view as output arrives.
    follow: bool,
    /// Wheel movement not yet sent as arrow keys to a full-screen program.
    wheel_rest: f32,
    /// One cell, at the last render.
    cell: gpui::Size<Pixels>,
    /// The grid's area, at the last paint, for hit tests.
    area: Rc<Cell<Bounds<Pixels>>>,
    selecting: bool,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl crate::shell::tab::Tab for TerminalView {
    fn focus_handle(&self, _cx: &gpui::App) -> Option<gpui::FocusHandle> {
        Some(TerminalView::focus_handle(self))
    }
}

impl TerminalView {
    pub fn new(root: std::path::PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let me = cx.entity().downgrade();
        cx.default_global::<TerminalViews>().0.push(me);
        // Resized to the panel on first paint.
        let size = Size { columns: 80, lines: 24, cell_width: 8, cell_height: 18 };
        let (terminal, error) = match Terminal::spawn(&root, size) {
            Ok((terminal, events)) => {
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        if this.update(cx, |this, cx| this.on_event(event, cx)).is_err() {
                            break;
                        }
                    }
                })
                .detach();
                (Some(terminal), None)
            }
            Err(e) => (None, Some(format!("Could not start a shell: {e}").into())),
        };
        let screen = Rc::new(terminal.as_ref().map(Terminal::screen).unwrap_or_else(|| Screen {
            lines: Vec::new(),
            cursor: None,
            selection: None,
            display_offset: 0,
            history: 0,
        }));
        Self {
            terminal,
            error,
            screen,
            focus: cx.focus_handle(),
            theme,
            scroll: SmoothScroll::new(18.),
            bar: ScrollBar::vertical(),
            follow: true,
            wheel_rest: 0.,
            cell: gpui::size(px(FALLBACK_CELL_W), px(FALLBACK_CELL_H)),
            area: Rc::default(),
            selecting: false,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn on_event(&mut self, event: TerminalEvent, cx: &mut Context<Self>) {
        match event {
            TerminalEvent::Wakeup => self.refresh(cx),
            TerminalEvent::Title(title) => {
                cx.emit(TerminalViewEvent::Titled(title.unwrap_or_else(|| "Terminal".into()).into()))
            }
            TerminalEvent::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            TerminalEvent::Exited(_) => cx.emit(TerminalViewEvent::Exited),
            TerminalEvent::Bell => {}
        }
    }

    /// Takes a fresh screen and fits the scroll range to its history.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(t) = &self.terminal else { return };
        self.screen = Rc::new(t.screen());
        let end = self.screen.history as f32 * self.cell.height.as_f32();
        self.scroll.set_max(end);
        if self.follow {
            self.scroll.jump_to(end);
        }
        cx.notify();
    }

    fn end(&self) -> f32 {
        self.screen.history as f32 * self.cell.height.as_f32()
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        // Super and Fn chords belong to the desktop and to Yaat.
        if m.platform || m.function {
            return;
        }
        let Some(terminal) = &self.terminal else { return };
        let mods = Mods { ctrl: m.control, alt: m.alt, shift: m.shift };
        if let Some(bytes) = keys::encode(&keystroke.key, keystroke.key_char.as_deref(), mods, terminal.modes()) {
            terminal.clear_selection();
            terminal.input(bytes);
            self.show_live_screen(cx);
            cx.stop_propagation();
        }
    }

    fn show_live_screen(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.scroll.jump_to(self.end());
        self.refresh(cx);
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.terminal.as_ref().and_then(Terminal::selected_text) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        if let Some(t) = &self.terminal {
            t.clear_selection();
            t.paste(&text);
        }
        self.show_live_screen(cx);
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let Some(t) = &self.terminal else { return };
        let line_h = self.cell.height.as_f32();
        let dy = -event.delta.pixel_delta(px(line_h)).y.as_f32();
        // A full-screen program (vi, less) has no history: it reads the wheel
        // as arrow keys.
        let modes = t.modes();
        if modes.alt_scroll {
            self.wheel_rest += dy / line_h;
            let lines = self.wheel_rest.trunc();
            self.wheel_rest -= lines;
            let key = if lines < 0. { "up" } else { "down" };
            for _ in 0..lines.abs() as usize {
                if let Some(bytes) = keys::encode(key, None, Mods::default(), modes) {
                    t.input(bytes);
                }
            }
            return;
        }
        if dy != 0. {
            self.scroll.scroll_by(dy, event.delta.precise(), Instant::now());
        }
        self.follow = self.scroll.target() >= self.end() - 0.5;
        if event.touch_phase == TouchPhase::Ended {
            self.scroll.settle();
        }
        cx.notify();
    }

    /// Lines back from the live screen, and how far the view sits above
    /// that line (0 to one row).
    fn view_offset(&self) -> (usize, f32) {
        let line_h = self.cell.height.as_f32();
        let back = (self.end() - self.scroll.offset()).max(0.);
        let lines = (back / line_h - 0.001).ceil().max(0.);
        (lines as usize, lines * line_h - back)
    }

    /// The cell under a window position: row in view, column, and whether
    /// on its right half.
    fn cell_at(&self, position: gpui::Point<Pixels>) -> (i32, usize, bool) {
        let area = self.area.get();
        let (_, shift) = self.view_offset();
        let x = (position.x - area.origin.x).as_f32().max(0.) / self.cell.width.as_f32();
        let y = ((position.y - area.origin.y).as_f32() + shift) / self.cell.height.as_f32();
        (y.floor() as i32, x.floor() as usize, x.fract() > 0.5)
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(t) = &self.terminal else { return };
        let (row, col, right) = self.cell_at(event.position);
        if event.modifiers.shift {
            t.select_to(row, col, right);
        } else {
            t.select(row, col, right, event.click_count.clamp(1, 3));
        }
        self.selecting = true;
        self.refresh(cx);
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let (row, col, right) = self.cell_at(event.position);
        if let Some(t) = &self.terminal {
            t.select_to(row, col, right);
        }
        self.refresh(cx);
    }

    /// Ending a selection puts it in the primary selection, as Linux terminals do.
    fn on_mouse_up(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.selecting)
            && let Some(text) = self.terminal.as_ref().and_then(Terminal::selected_text)
        {
            cx.write_to_primary(ClipboardItem::new_string(text));
        }
    }

    fn resize(&mut self, size: Size, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.terminal
            && t.size() != size
        {
            t.resize(size);
            self.refresh(cx);
        }
    }
}

/// How a cell's text is drawn; a run of cells shares one.
#[derive(Clone, Copy, PartialEq)]
struct Style {
    fg: Hsla,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

struct Metrics {
    font: Font,
    font_size: Pixels,
    cell: gpui::Size<Pixels>,
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        let settings: TerminalSettings = registry::settings(cx, None);
        let editor: EditorSettings = registry::settings(cx, None);
        let family = settings.font_family.filter(|f| !f.trim().is_empty()).unwrap_or_else(|| editor.font(&t));
        let font_size = px(settings.font_size.unwrap_or(editor.font_size).clamp(6., 72.));
        let line_height = settings.line_height.unwrap_or(1.3).clamp(1., 3.);
        let font = font(SharedString::from(family));
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font);
        let width = text_system.advance(font_id, font_size, 'm').map(|s| s.width).unwrap_or(font_size * 0.6);
        let cell = size(width, (font_size * line_height).round());
        if cell != self.cell {
            self.cell = cell;
            self.scroll.set_line_height(cell.height.as_f32());
            self.scroll.set_max(self.end());
            if self.follow {
                self.scroll.jump_to(self.end());
            }
        }
        let metrics = Rc::new(Metrics { font, font_size, cell });

        // The scroll bar: off the end stops following the output, back at it follows again.
        if self.bar.apply(&mut self.scroll) {
            self.follow = self.scroll.target() >= self.end() - 0.5;
            window.request_animation_frame();
        }
        if self.scroll.tick(Instant::now()) {
            if cx.reduce_motion() {
                self.scroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        let (back, shift) = self.view_offset();
        if let Some(term) = &self.terminal
            && back != self.screen.display_offset
        {
            term.scroll_to(back);
            self.screen = Rc::new(term.screen());
        }

        let focused = self.focus.is_focused(window);
        let screen = self.screen.clone();
        let entity = cx.entity();
        let area = self.area.clone();
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .children({
                let view = self.area.get().size.height.as_f32();
                self.bar.render("terminal-bar", &t, self.scroll.offset(), view, view + self.scroll.max())
            })
            .p(px(metrics::GAP))
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.on_mouse_up(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.on_mouse_up(cx)))
            .when_some(self.error.clone(), |d, error| d.text_color(t.warning).child(error))
            .child(
                canvas(
                    {
                        let metrics = metrics.clone();
                        move |bounds, _, cx| {
                            area.set(bounds);
                            let cell = metrics.cell;
                            let size = Size {
                                columns: (bounds.size.width / cell.width).floor().max(2.) as u16,
                                lines: (bounds.size.height / cell.height).floor().max(1.) as u16,
                                cell_width: cell.width.as_f32().round() as u16,
                                cell_height: cell.height.as_f32().round() as u16,
                            };
                            entity.update(cx, |this, cx| this.resize(size, cx));
                        }
                    },
                    move |bounds, (), window, cx| {
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            paint(&screen, &metrics, &t, focused, bounds, shift, window, cx)
                        })
                    },
                )
                .size_full(),
            )
    }
}

fn color(paint: Paint, t: &Theme) -> Option<Hsla> {
    match paint {
        Paint::Foreground => Some(t.text),
        Paint::Background => None,
        Paint::Ansi(i) => Some(t.ansi[i as usize & 15]),
        Paint::Rgb(r, g, b) => Some(gpui::rgb(u32::from_be_bytes([0, r, g, b])).into()),
    }
}

/// Draws the screen, `shift` pixels up (the view between two lines).
#[allow(clippy::too_many_arguments)]
fn paint(
    screen: &Screen,
    m: &Metrics,
    t: &Theme,
    focused: bool,
    bounds: Bounds<Pixels>,
    shift: f32,
    window: &mut Window,
    cx: &mut App,
) {
    let cell = m.cell;
    let top = bounds.origin - point(px(0.), px(shift));
    let at = |row: usize, col: usize| top + point(cell.width * col as f32, cell.height * row as f32);
    // Text on a cell painted with the default foreground (reverse video, the cursor).
    let ink = Hsla { a: 1., ..t.editor };
    let selection = screen.selection;

    for (row, line) in screen.lines.iter().enumerate() {
        // Backgrounds, then the selection, each merged across a row's cells.
        let mut spans = |fill_of: &dyn Fn(usize) -> Option<Hsla>| {
            let mut col = 0;
            while col < line.len() {
                let bg = fill_of(col);
                let start = col;
                while col < line.len() && fill_of(col) == bg {
                    col += 1;
                }
                if let Some(bg) = bg {
                    let span = size(cell.width * (col - start) as f32, cell.height);
                    window.paint_quad(fill(Bounds::new(at(row, start), span), bg));
                }
            }
        };
        spans(&|col| color(line[col].bg, t));
        if let Some(s) = selection {
            spans(&|col| s.contains(row as i32, col).then_some(t.accent_fill_strong));
        }

        let cursor_here = screen.cursor.filter(|c| c.0 == row);
        // Text, in runs of one style. A character outside ASCII is drawn on
        // its own, at its column, so a fallback font's width cannot shift
        // the rest of the line.
        let style_of = |col: usize| {
            let c = &line[col];
            let mut fg = match c.fg {
                Paint::Background => ink,
                p => color(p, t).unwrap_or(t.text),
            };
            if c.dim {
                fg.a *= 0.6;
            }
            if focused && matches!(cursor_here, Some((_, cc, CursorStyle::Block)) if cc == col) {
                fg = ink;
            }
            Style { fg, bold: c.bold, italic: c.italic, underline: c.underline, strike: c.strike }
        };
        let mut col = 0;
        while col < line.len() {
            let style = style_of(col);
            let start = col;
            let mut text = String::new();
            if line[col].c.is_ascii() {
                while col < line.len() && line[col].c.is_ascii() && style_of(col) == style {
                    text.push(line[col].c);
                    col += 1;
                }
            } else {
                text.push(line[col].c);
                col += if line[col].wide { 2 } else { 1 };
            }
            if text.trim().is_empty() && !style.underline && !style.strike {
                continue;
            }
            let run = TextRun {
                len: text.len(),
                font: Font {
                    weight: if style.bold { FontWeight::BOLD } else { FontWeight::NORMAL },
                    style: if style.italic { FontStyle::Italic } else { FontStyle::Normal },
                    ..m.font.clone()
                },
                color: style.fg,
                background_color: None,
                underline: style.underline.then_some(UnderlineStyle { thickness: px(1.), color: Some(style.fg), wavy: false }),
                strikethrough: style.strike.then_some(StrikethroughStyle { thickness: px(1.), color: Some(style.fg) }),
            };
            let shaped = window.text_system().shape_line(text.into(), m.font_size, &[run], None);
            // The cursor block goes under its character.
            if focused
                && let Some((_, cc, CursorStyle::Block)) = cursor_here
                && (start..col).contains(&cc)
            {
                window.paint_quad(fill(Bounds::new(at(row, cc), cell), t.text));
            }
            let _ = shaped.paint(at(row, start), cell.height, TextAlign::Left, None, window, cx);
        }

        if let Some((_, col, style)) = cursor_here {
            let origin = at(row, col);
            let quad = match (focused, style) {
                // Under a blank cell (the usual prompt): no text run painted it.
                (true, CursorStyle::Block) if line.get(col).is_none_or(|c| c.c == ' ') => {
                    fill(Bounds::new(origin, cell), t.text)
                }
                (true, CursorStyle::Block) => continue,
                (true, CursorStyle::Beam) => fill(Bounds::new(origin, size(px(CARET_W), cell.height)), t.accent),
                (true, CursorStyle::Underline) => {
                    let h = px(UNDERLINE_CURSOR_H);
                    fill(Bounds::new(origin + point(px(0.), cell.height - h), size(cell.width, h)), t.accent)
                }
                // Unfocused: an outline, whatever the program asked for.
                _ => outline(Bounds::new(origin, cell), t.text_muted, gpui::BorderStyle::Solid),
            };
            window.paint_quad(quad);
        }
    }
}

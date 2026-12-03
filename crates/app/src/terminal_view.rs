//! A terminal tab: the user's shell in the project folder (`scroll-terminal`
//! runs it), drawn cell by cell on a canvas. Key bindings act first; every
//! other key goes to the shell. Closing the tab hangs the shell up; the shell
//! exiting closes the tab.

use std::rc::Rc;

use gpui::{
    App, Bounds, Context, EventEmitter, FocusHandle, Font, FontStyle, FontWeight, Hsla,
    KeyDownEvent, MouseButton, Pixels, SharedString, StrikethroughStyle, TextAlign, TextRun,
    UnderlineStyle, Window, canvas, div, fill, font, outline, point, prelude::*, px, size,
};
use scroll_terminal::{
    CursorStyle, Paint, Screen, Size, Terminal, TerminalEvent,
    keys::{self, Mods},
};
use scroll_ui::{Theme, theme::metrics};
use serde::{Deserialize, Serialize};

use crate::{
    editor::EditorSettings,
    registry::{self, Module, Registry},
};

/// `"terminal"` settings. Font and size default to the editor's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalSettings {
    pub font_family: Option<String>,
    pub font_size: Option<f32>,
    /// Row height as a multiple of the font size.
    pub line_height: Option<f32>,
}

impl scroll_core::settings::Settings for TerminalSettings {
    const NAMESPACE: &'static str = "terminal";
}

pub struct TerminalModule;

impl Module for TerminalModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<TerminalSettings>();
    }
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
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl TerminalView {
    pub fn new(root: std::path::PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        // Resized to the panel on first paint.
        let size = Size {
            columns: 80,
            lines: 24,
            cell_width: 8,
            cell_height: 18,
        };
        let (terminal, error) = match Terminal::spawn(&root, size) {
            Ok((terminal, events)) => {
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        if this
                            .update(cx, |this, cx| this.on_event(event, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                (Some(terminal), None)
            }
            Err(e) => (None, Some(format!("Could not start a shell: {e}").into())),
        };
        let screen = Rc::new(
            terminal
                .as_ref()
                .map(Terminal::screen)
                .unwrap_or_else(|| Screen {
                    lines: Vec::new(),
                    cursor: None,
                    display_offset: 0,
                    history: 0,
                }),
        );
        Self {
            terminal,
            error,
            screen,
            focus: cx.focus_handle(),
            theme,
        }
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    fn on_event(&mut self, event: TerminalEvent, cx: &mut Context<Self>) {
        match event {
            TerminalEvent::Wakeup => {
                if let Some(t) = &self.terminal {
                    self.screen = Rc::new(t.screen());
                    cx.notify();
                }
            }
            TerminalEvent::Title(title) => cx.emit(TerminalViewEvent::Titled(
                title.unwrap_or_else(|| "Terminal".into()).into(),
            )),
            TerminalEvent::Copy(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text))
            }
            TerminalEvent::Exited(_) => cx.emit(TerminalViewEvent::Exited),
            TerminalEvent::Bell => {}
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        // Super and Fn chords belong to the desktop and to Scroll.
        if m.platform || m.function {
            return;
        }
        let Some(terminal) = &self.terminal else {
            return;
        };
        let mods = Mods {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
        };
        if let Some(bytes) = keys::encode(
            &keystroke.key,
            keystroke.key_char.as_deref(),
            mods,
            terminal.modes(),
        ) {
            terminal.input(bytes);
            cx.stop_propagation();
        }
    }

    fn resize(&mut self, size: Size, cx: &mut Context<Self>) {
        if let Some(t) = &mut self.terminal
            && t.size() != size
        {
            t.resize(size);
            self.screen = Rc::new(t.screen());
            cx.notify();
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
        let family = settings.font_family.unwrap_or(editor.font_family);
        let font_size = px(settings
            .font_size
            .unwrap_or(editor.font_size)
            .clamp(6., 72.));
        let line_height = settings.line_height.unwrap_or(1.3).clamp(1., 3.);
        let font = font(SharedString::from(family));
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font);
        let width = text_system
            .advance(font_id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let metrics = Rc::new(Metrics {
            font,
            font_size,
            cell: size(width, (font_size * line_height).round()),
        });

        let focused = self.focus.is_focused(window);
        let screen = self.screen.clone();
        let entity = cx.entity();
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .p(px(metrics::GAP))
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus, cx);
                }),
            )
            .when_some(self.error.clone(), |d, error| {
                d.text_color(t.warning).child(error)
            })
            .child(
                canvas(
                    {
                        let metrics = metrics.clone();
                        move |bounds, _, cx| {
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
                        paint(&screen, &metrics, &t, focused, bounds, window, cx)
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

fn paint(
    screen: &Screen,
    m: &Metrics,
    t: &Theme,
    focused: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let cell = m.cell;
    let at = |row: usize, col: usize| {
        bounds.origin + point(cell.width * col as f32, cell.height * row as f32)
    };
    // Text on a cell painted with the default foreground (reverse video, the cursor).
    let ink = Hsla { a: 1., ..t.editor };

    for (row, line) in screen.lines.iter().enumerate() {
        // Backgrounds, merged across cells of one colour.
        let mut col = 0;
        while col < line.len() {
            let bg = color(line[col].bg, t);
            let start = col;
            while col < line.len() && color(line[col].bg, t) == bg {
                col += 1;
            }
            if let Some(bg) = bg {
                window.paint_quad(fill(
                    Bounds::new(
                        at(row, start),
                        size(cell.width * (col - start) as f32, cell.height),
                    ),
                    bg,
                ));
            }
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
            Style {
                fg,
                bold: c.bold,
                italic: c.italic,
                underline: c.underline,
                strike: c.strike,
            }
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
                    weight: if style.bold {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    style: if style.italic {
                        FontStyle::Italic
                    } else {
                        FontStyle::Normal
                    },
                    ..m.font.clone()
                },
                color: style.fg,
                background_color: None,
                underline: style.underline.then_some(UnderlineStyle {
                    thickness: px(1.),
                    color: Some(style.fg),
                    wavy: false,
                }),
                strikethrough: style.strike.then_some(StrikethroughStyle {
                    thickness: px(1.),
                    color: Some(style.fg),
                }),
            };
            let shaped = window
                .text_system()
                .shape_line(text.into(), m.font_size, &[run], None);
            // The cursor block goes under its character.
            if focused
                && let Some((_, cc, CursorStyle::Block)) = cursor_here
                && (start..col).contains(&cc)
            {
                window.paint_quad(fill(Bounds::new(at(row, cc), cell), t.text));
            }
            let _ = shaped.paint(
                at(row, start),
                cell.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        if let Some((_, col, style)) = cursor_here {
            let origin = at(row, col);
            let quad = match (focused, style) {
                // Under a blank cell (the usual prompt): no text run painted it.
                (true, CursorStyle::Block) if line.get(col).is_none_or(|c| c.c == ' ') => {
                    fill(Bounds::new(origin, cell), t.text)
                }
                (true, CursorStyle::Block) => continue,
                (true, CursorStyle::Beam) => {
                    fill(Bounds::new(origin, size(px(1.5), cell.height)), t.accent)
                }
                (true, CursorStyle::Underline) => fill(
                    Bounds::new(
                        origin + point(px(0.), cell.height - px(2.)),
                        size(cell.width, px(2.)),
                    ),
                    t.accent,
                ),
                // Unfocused: an outline, whatever the program asked for.
                _ => outline(
                    Bounds::new(origin, cell),
                    t.text_muted,
                    gpui::BorderStyle::Solid,
                ),
            };
            window.paint_quad(quad);
        }
    }
}

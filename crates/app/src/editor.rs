//! One open file: its lines, syntax colors and smooth scroll
//! (Stele: project/scroll/architecture/editor-scroll-glides-and-snaps-to-lines),
//! and the agent changes waiting for review, inline: changed lines tinted,
//! removed lines struck through, a bar with Keep / Revert above each hunk
//! (Stele: project/scroll/architecture/agent-edits-are-reviewed-proposals).

use std::time::Instant;

use gpui::{
    Context, Entity, FontStyle, HighlightStyle, Hsla, ScrollEvent, SharedString, StyledText,
    Subscription, TouchPhase, Window, div, prelude::*, px,
};
use scroll_core::{
    review::Hunk,
    syntax::{self, Kind, Language, LineSpans},
};
use scroll_ui::{
    Theme,
    scroll::{self, SmoothScroll},
    theme::{Syntax, fonts, metrics},
};

use serde::{Deserialize, Serialize};

use crate::{
    buffers::FileBuffer,
    registry::{self, Module, Registry},
};

/// `"editor"` settings; per-language sections apply (`"[rust]": { "editor": … }`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorSettings {
    pub font_family: String,
    pub font_size: f32,
    /// Row height in pixels; scrolling snaps to it.
    pub line_height: f32,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self { font_family: fonts::CODE.into(), font_size: fonts::CODE_SIZE, line_height: 22. }
    }
}

impl scroll_core::settings::Settings for EditorSettings {
    const NAMESPACE: &'static str = "editor";
}

pub struct EditorModule;

impl Module for EditorModule {
    fn register(&self, r: &mut Registry) {
        r.settings::<EditorSettings>();
    }
}

/// One drawn row.
enum Row {
    /// A line of the file, by index; `changed` when an agent hunk covers it.
    Line { ix: usize, changed: bool },
    /// A baseline line the agent removed or replaced.
    Removed(SharedString),
    /// The Keep / Revert bar above a hunk, by index into `hunks`.
    Bar(usize),
}

pub struct Editor {
    buffer: Entity<FileBuffer>,
    lines: Vec<SharedString>,
    rows: Vec<Row>,
    hunks: Vec<Hunk>,
    /// Colored spans per line; empty until the background parse lands.
    spans: Vec<LineSpans>,
    /// The buffer version the spans were parsed from.
    parsed_version: Option<u64>,
    scroll: SmoothScroll,
    /// Bumped on each scroll input: only the latest idle timer settles.
    scroll_generation: usize,
    /// Row height, from settings.
    line_h: f32,
    /// The file's language id, for per-language settings.
    language: Option<&'static str>,
    theme: Theme,
    _observe: Subscription,
}

impl Editor {
    pub fn new(buffer: Entity<FileBuffer>, theme: Theme, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&buffer, |this, _, cx| this.refresh(cx));
        let mut editor = Self {
            buffer,
            lines: Vec::new(),
            rows: Vec::new(),
            hunks: Vec::new(),
            spans: Vec::new(),
            parsed_version: None,
            scroll: SmoothScroll::new(EditorSettings::default().line_height),
            scroll_generation: 0,
            line_h: EditorSettings::default().line_height,
            language: None,
            theme,
            _observe: observe,
        };
        editor.refresh(cx);
        editor
    }

    /// Rebuilds lines, hunks and rows from the buffer; re-parses colors when
    /// the text changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let file = self.buffer.read(cx);
        let b = &file.buffer;
        let text = b.text();
        let version = b.version();
        self.lines = text.lines().map(|l| SharedString::from(l.to_string())).collect();
        let mut hunks: Vec<Hunk> = b.sessions_in_review().flat_map(|s| b.hunks(s)).collect();
        hunks.sort_by_key(|h| (h.current_lines.start, h.session.clone()));

        let mut rows = Vec::with_capacity(self.lines.len() + hunks.len() * 3);
        let mut next_line = 0;
        for (hi, h) in hunks.iter().enumerate() {
            let start = h.current_lines.start.min(self.lines.len());
            rows.extend((next_line..start.max(next_line)).map(|ix| Row::Line { ix, changed: false }));
            next_line = next_line.max(start);
            rows.push(Row::Bar(hi));
            if let Some(base) = b.baseline(&h.session) {
                rows.extend(base[h.base.clone()].lines().map(|l| Row::Removed(l.to_string().into())));
            }
            let end = h.current_lines.end.min(self.lines.len());
            rows.extend((next_line..end).map(|ix| Row::Line { ix, changed: true }));
            next_line = next_line.max(end);
        }
        rows.extend((next_line..self.lines.len()).map(|ix| Row::Line { ix, changed: false }));
        self.rows = rows;
        self.hunks = hunks;
        self.language = Language::for_path(&file.path).map(Language::id);
        self.scroll.set_max(self.rows.len().saturating_sub(1) as f32 * self.line_h);

        if self.parsed_version != Some(version) {
            self.parsed_version = Some(version);
            if let Some(language) = Language::for_path(&file.path) {
                // Parse off the main thread; old colors stay until it lands.
                cx.spawn(async move |this, cx| {
                    let spans = cx.background_executor().spawn(async move { syntax::highlight(language, &text) }).await;
                    if let Some(spans) = spans {
                        this.update(cx, |this, cx| {
                            if this.parsed_version == Some(version) {
                                this.spans = spans;
                                cx.notify();
                            }
                        })
                        .ok();
                    }
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn keep(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hunks.get(hi).cloned() else { return };
        self.buffer.update(cx, |f, cx| {
            if f.buffer.keep_hunk(&h).is_ok() {
                cx.notify();
            }
        });
    }

    fn revert(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hunks.get(hi).cloned() else { return };
        self.buffer.update(cx, |f, cx| {
            if f.buffer.revert_hunk(&h).is_ok() {
                if let Err(e) = f.save() {
                    eprintln!("scroll: cannot save {}: {e}", f.path.display());
                }
                cx.notify();
            }
        });
    }

    fn keep_all(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            let sessions: Vec<String> = f.buffer.sessions_in_review().map(str::to_string).collect();
            for s in sessions {
                f.buffer.keep_all(&s);
            }
            cx.notify();
        });
    }

    fn revert_all(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            let sessions: Vec<String> = f.buffer.sessions_in_review().map(str::to_string).collect();
            for s in sessions {
                let _ = f.buffer.revert_all(&s);
            }
            if let Err(e) = f.save() {
                eprintln!("scroll: cannot save {}: {e}", f.path.display());
            }
            cx.notify();
        });
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = -event.delta.pixel_delta(px(self.line_h)).y.as_f32();
        if dy != 0. {
            self.scroll.scroll_by(dy, event.delta.precise(), Instant::now());
        }
        self.scroll_generation += 1;
        if event.touch_phase == TouchPhase::Ended {
            self.scroll.settle();
        } else {
            // Wheels and some touchpads never say the gesture ended: settle
            // once the input has been quiet for a moment.
            let generation = self.scroll_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(scroll::SETTLE_AFTER).await;
                this.update(cx, |this, cx| {
                    if this.scroll_generation == generation {
                        this.scroll.settle();
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn render_bar(&self, hi: usize, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let h = &self.hunks[hi];
        let button = |id: &'static str, label: &'static str| {
            div()
                .id((id, hi))
                .px(px(8.))
                .h(px(18.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .cursor_pointer()
                .bg(t.card)
                .hover(|d| d.bg(t.card_hover))
                .text_color(t.text)
                .child(label)
        };
        let removed = h.base_lines.len();
        let added = h.current_lines.len();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .font_family(fonts::UI)
            .text_size(px(12.))
            // Buttons first: a narrow pane clips the end of the row.
            .child(div().w(px(3.)).h(px(14.)).rounded_full().bg(t.origin.agent))
            .child(button("keep", "Keep").on_click(cx.listener(move |this, _, _, cx| this.keep(hi, cx))))
            .child(button("revert", "Revert").on_click(cx.listener(move |this, _, _, cx| this.revert(hi, cx))))
            .child(div().whitespace_nowrap().text_color(t.text_muted).child(format!("Agent change  +{added} −{removed}")))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings: EditorSettings = registry::settings(cx, self.language);
        if settings.line_height != self.line_h && settings.line_height > 0. {
            // Keeps the same line at the top.
            self.line_h = settings.line_height;
            self.scroll.set_line_height(self.line_h);
            self.scroll.set_max(self.rows.len().saturating_sub(1) as f32 * self.line_h);
        }
        let line_h = self.line_h;
        if self.scroll.tick(Instant::now()) {
            if cx.reduce_motion() {
                self.scroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        let t = self.theme;
        let digits = self.lines.len().max(1).ilog10() as f32 + 1.;
        let gutter_w = px(9. * digits + 28.);
        // Draw on whole device pixels so glyphs stay crisp mid-glide.
        let scale = window.scale_factor();
        let offset = (self.scroll.offset() * scale).round() / scale;
        let pad = metrics::GAP;
        let first = ((offset - pad) / line_h).floor().max(0.) as usize;
        let visible = (window.viewport_size().height.as_f32() / line_h).ceil() as usize + 2;
        let last = (first + visible).min(self.rows.len());
        let changed_bg = Hsla { a: 0.10, ..t.origin.agent };

        let rows: Vec<gpui::Div> = (first..last)
            .map(|r| {
                let row = div().h(px(line_h)).flex().items_center();
                let gutter = |label: String| {
                    div().w(gutter_w).flex_none().pr(px(16.)).flex().justify_end().text_color(t.text_faint).child(label)
                };
                match &self.rows[r] {
                    Row::Line { ix, changed } => {
                        let text = self.lines[*ix].clone();
                        let highlights = self
                            .spans
                            .get(*ix)
                            .map(|spans| {
                                spans
                                    .iter()
                                    // `lines()` drops a trailing `\r`; clip spans that ran onto it.
                                    .map(|(r, k)| (r.start..r.end.min(text.len()), *k))
                                    .filter(|(r, _)| r.start < r.end)
                                    .map(|(r, k)| (r, highlight_style(&t.syntax, k)))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        row.when(*changed, |d| d.bg(changed_bg).border_l_2().border_color(t.origin.agent))
                            .child(gutter(format!("{}", ix + 1)))
                            .child(
                                div()
                                    .text_color(t.text)
                                    .whitespace_nowrap()
                                    .child(StyledText::new(text).with_highlights(highlights)),
                            )
                    }
                    Row::Removed(text) => row
                        .border_l_2()
                        .border_color(t.hairline)
                        .child(gutter(String::new()))
                        .child(div().text_color(t.text_faint).line_through().whitespace_nowrap().child(text.clone())),
                    Row::Bar(hi) => row.child(div().w(gutter_w).flex_none()).child(self.render_bar(*hi, cx)),
                }
            })
            .collect();

        let in_review = !self.hunks.is_empty();
        div()
            .id("editor")
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("editor-lines")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .font_family(SharedString::from(settings.font_family.clone()))
                    .text_size(px(settings.font_size))
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(pad + first as f32 * line_h - offset))
                            .flex()
                            .flex_col()
                            .children(rows),
                    ),
            )
            .when(in_review, |d| {
                let button = |id: &'static str, label: &'static str| {
                    div()
                        .id(id)
                        .px(px(10.))
                        .py(px(3.))
                        .rounded(px(metrics::ROW_RADIUS - 2.))
                        .cursor_pointer()
                        .bg(t.card)
                        .hover(|d| d.bg(t.card_hover))
                        .text_color(t.text)
                        .child(label)
                };
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(metrics::GAP * 1.5))
                        .py(px(6.))
                        .border_t_1()
                        .border_color(t.hairline)
                        .font_family(fonts::UI)
                        .text_size(px(fonts::SECONDARY))
                        .child(div().size(px(7.)).rounded_full().bg(t.origin.agent))
                        .child(div().flex_1().text_color(t.text_muted).child(format!(
                            "{} agent change{} to review",
                            self.hunks.len(),
                            if self.hunks.len() == 1 { "" } else { "s" }
                        )))
                        .child(button("keep-all", "Keep all").on_click(cx.listener(|this, _, _, cx| this.keep_all(cx))))
                        .child(button("revert-all", "Revert all").on_click(cx.listener(|this, _, _, cx| this.revert_all(cx)))),
                )
            })
    }
}

fn highlight_style(colors: &Syntax, kind: Kind) -> HighlightStyle {
    let color: Hsla = match kind {
        Kind::Keyword | Kind::Tag => colors.keyword,
        Kind::Function => colors.function,
        Kind::Type | Kind::Constructor => colors.r#type,
        Kind::String => colors.string,
        Kind::Constant | Kind::Number => colors.constant,
        Kind::Comment => colors.comment,
        Kind::Macro => colors.r#macro,
        Kind::Attribute | Kind::Label => colors.attribute,
        Kind::Property => colors.property,
        Kind::Operator | Kind::Punctuation => colors.punctuation,
        Kind::Escape => colors.escape,
        Kind::Module => colors.module,
        Kind::VariableBuiltin => colors.builtin_variable,
        Kind::Parameter => colors.parameter,
    };
    HighlightStyle {
        color: Some(color),
        font_style: (kind == Kind::Comment).then_some(FontStyle::Italic),
        ..Default::default()
    }
}

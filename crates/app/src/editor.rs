//! One open file: its lines, syntax colors and smooth scroll
//! (Stele: project/scroll/architecture/editor-scroll-glides-and-snaps-to-lines).

use std::{path::PathBuf, time::Instant};

use gpui::{
    Context, FontStyle, HighlightStyle, Hsla, ScrollEvent, SharedString, StyledText, TouchPhase,
    Window, div, prelude::*, px,
};
use scroll_core::syntax::{self, Kind, Language, LineSpans};
use scroll_ui::{
    Theme,
    scroll::{self, SmoothScroll},
    theme::{Syntax, fonts, metrics},
};

pub const LINE_H: f32 = 22.;

pub struct Editor {
    lines: Vec<SharedString>,
    /// Colored spans per line; empty until the background parse lands.
    spans: Vec<LineSpans>,
    scroll: SmoothScroll,
    /// Bumped on each scroll input: only the latest idle timer settles.
    scroll_generation: usize,
    theme: Theme,
}

impl Editor {
    pub fn new(path: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| format!("Cannot open this file: {e}"));
        let lines: Vec<SharedString> =
            text.lines().map(|l| SharedString::from(l.to_string())).collect();
        let mut scroll = SmoothScroll::new(LINE_H);
        scroll.set_max(lines.len().saturating_sub(1) as f32 * LINE_H);
        if let Some(language) = Language::for_path(&path) {
            // Parse off the main thread; the file shows uncolored until it lands.
            cx.spawn(async move |this, cx| {
                let spans = cx
                    .background_executor()
                    .spawn(async move { syntax::highlight(language, &text) })
                    .await;
                if let Some(spans) = spans {
                    this.update(cx, |this, cx| {
                        this.spans = spans;
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        Self { lines, spans: Vec::new(), scroll, scroll_generation: 0, theme }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let dy = -event.delta.pixel_delta(px(LINE_H)).y.as_f32();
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
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let first = ((offset - pad) / LINE_H).floor().max(0.) as usize;
        let visible = (window.viewport_size().height.as_f32() / LINE_H).ceil() as usize + 2;
        let last = (first + visible).min(self.lines.len());

        let rows = (first..last).map(|ix| {
            let text = self.lines[ix].clone();
            let highlights = self
                .spans
                .get(ix)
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
            div()
                .h(px(LINE_H))
                .flex()
                .items_center()
                .child(
                    div()
                        .w(gutter_w)
                        .flex_none()
                        .pr(px(16.))
                        .flex()
                        .justify_end()
                        .text_color(t.text_faint)
                        .child(format!("{}", ix + 1)),
                )
                .child(
                    div()
                        .text_color(t.text)
                        .whitespace_nowrap()
                        .child(StyledText::new(text).with_highlights(highlights)),
                )
        });

        div()
            .id("editor-lines")
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family(fonts::CODE)
            .text_size(px(fonts::CODE_SIZE))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(pad + first as f32 * LINE_H - offset))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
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

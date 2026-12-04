//! Draws a `core::markdown::Doc`: the one renderer behind `.md` preview tabs
//! and agent replies (Stele: project/scroll/architecture/markdown-and-mermaid).
//! Stateless: callers parse, keep the doc, and render it each frame.

use std::{cell::Cell, ops::Range};

use gpui::{
    AnyElement, App, Div, FontStyle, FontWeight, HighlightStyle, InteractiveText, SharedString,
    StrikethroughStyle, StyledText, UnderlineStyle, div, prelude::*, px,
};
use scroll_core::{
    markdown::{Align, Block, Doc, Inline, Item},
    syntax::{self, Language},
};
use scroll_ui::{
    Theme,
    motion::Reveal,
    theme::{fonts, metrics, space},
};

use crate::editor::highlight_style;

/// What to draw and how.
pub struct Markdown<'a> {
    /// The source the doc was parsed from.
    pub src: &'a str,
    pub doc: &'a Doc,
    pub theme: Theme,
    /// Text size of a paragraph.
    pub size: f32,
    /// A streamed reply: text past the reveal's edge is hidden, the edge fades.
    pub reveal: Option<Reveal>,
    /// Makes element ids unique among several docs in one view.
    pub id: SharedString,
}

pub fn render(md: &Markdown, cx: &mut App) -> AnyElement {
    let r = Renderer { md, next_id: Cell::new(0) };
    r.blocks(&md.doc.blocks, cx).into_any_element()
}

struct Renderer<'a, 'b> {
    md: &'b Markdown<'a>,
    next_id: Cell<usize>,
}

impl Renderer<'_, '_> {
    fn id(&self) -> SharedString {
        let n = self.next_id.get();
        self.next_id.set(n + 1);
        format!("{}-{n}", self.md.id).into()
    }

    fn blocks(&self, blocks: &[Block], cx: &mut App) -> Div {
        div().flex().flex_col().gap(px(metrics::GAP)).children(blocks.iter().map(|b| self.block(b, cx)))
    }

    fn block(&self, block: &Block, cx: &mut App) -> AnyElement {
        let t = self.md.theme;
        match block {
            Block::Paragraph(text) => self.inline(text, self.md.size).into_any_element(),
            Block::Heading { level, text } => {
                let size = match level {
                    1 => self.md.size * 1.55,
                    2 => self.md.size * 1.32,
                    3 => self.md.size * 1.15,
                    _ => self.md.size,
                };
                div()
                    .when(*level <= 2, |d| d.mt(px(metrics::GAP * 0.6)))
                    .font_family(t.style.font_display)
                    .font_weight(if *level <= 2 { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                    .child(self.inline(text, size))
                    .into_any_element()
            }
            Block::Code { lang: Some(lang), code, .. } if lang.eq_ignore_ascii_case("mermaid") => {
                crate::mermaid::render(code, t, cx)
            }
            Block::Code { lang, code, source } => self.code(lang.as_deref(), code, source.clone()),
            Block::List { start, items } => div()
                .flex()
                .flex_col()
                .gap(px(space::S4))
                .children(items.iter().enumerate().map(|(i, item)| self.item(*start, i, item, cx)))
                .into_any_element(),
            Block::Quote(blocks) => div()
                .pl(px(space::S12))
                .border_l_2()
                .border_color(t.hairline)
                .text_color(t.text_muted)
                .child(self.blocks(blocks, cx))
                .into_any_element(),
            Block::Table { align, head, rows } => self.table(align, head, rows),
            Block::Rule => div().h(px(1.)).bg(t.hairline).into_any_element(),
        }
    }

    fn item(&self, start: Option<u64>, i: usize, item: &Item, cx: &mut App) -> AnyElement {
        let t = self.md.theme;
        let marker: AnyElement = match (item.task, start) {
            (Some(done), _) => div()
                .mt(px(space::S4))
                .size(px(space::S12))
                .rounded(px(t.style.small_radius))
                .border_1()
                .border_color(if done { t.accent } else { t.text_faint })
                .when(done, |d| d.bg(t.accent))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(fonts::MICRO))
                .text_color(t.editor)
                .when(done, |d| d.child("✓"))
                .into_any_element(),
            (None, Some(n)) => div().text_color(t.text_muted).child(format!("{}.", n + i as u64)).into_any_element(),
            (None, None) => div().text_color(t.text_muted).child("•").into_any_element(),
        };
        div()
            .flex()
            .gap(px(space::S8))
            .child(div().flex_none().min_w(px(space::S16)).flex().justify_end().child(marker))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(item.task == Some(true), |d| d.text_color(t.text_muted))
                    .child(self.blocks(&item.blocks, cx)),
            )
            .into_any_element()
    }

    /// Styled text, links clickable, faded by the reveal.
    fn inline(&self, text: &Inline, size: f32) -> AnyElement {
        let t = self.md.theme;
        let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut links: Vec<(Range<usize>, String)> = Vec::new();
        for run in &text.runs {
            let s = run.style;
            if s == Default::default() && run.link.is_none() {
                continue;
            }
            let mut h = HighlightStyle::default();
            if s.strong {
                h.font_weight = Some(FontWeight::SEMIBOLD);
            }
            if s.emphasis {
                h.font_style = Some(FontStyle::Italic);
            }
            if s.strike {
                h.strikethrough = Some(StrikethroughStyle { thickness: px(1.), color: None });
            }
            if s.code {
                h.background_color = Some(t.card);
            }
            if let Some(url) = &run.link {
                h.color = Some(t.accent);
                h.underline = Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false });
                links.push((run.range.clone(), url.clone()));
            }
            styles.push((run.range.clone(), h));
        }
        let fades = self.fades(&text.text, |i| text.source_of(i));
        let highlights: Vec<_> = gpui::combine_highlights(styles, fades).collect();
        let mut styled = StyledText::new(SharedString::from(text.text.clone())).with_highlights(highlights);
        // Code spans in the code font: a run per span, as highlights cannot change the family.
        if text.runs.iter().any(|r| r.style.code) {
            styled = styled.with_font_family_overrides(
                text.runs.iter().filter(|r| r.style.code).map(|r| (r.range.clone(), SharedString::from(t.style.font_code))),
            );
        }
        let body = div().text_size(px(size)).text_color(t.text);
        if links.is_empty() {
            return body.child(styled).into_any_element();
        }
        let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        body.child(InteractiveText::new(gpui::ElementId::Name(self.id()), styled).on_click(ranges, move |ix, _, cx| {
            cx.open_url(&urls[ix]);
        }))
        .into_any_element()
    }

    /// Fades for text whose bytes map to source offsets by `source`: none
    /// without a reveal, else hidden past its edge and fading across it.
    fn fades(&self, text: &str, source: impl Fn(usize) -> usize) -> Vec<(Range<usize>, HighlightStyle)> {
        let Some(reveal) = self.md.reveal else { return Vec::new() };
        if text.is_empty() || reveal.fade_at(source(text.len() - 1)) == 0. {
            return Vec::new();
        }
        let mut out: Vec<(Range<usize>, f32)> = Vec::new();
        let mut at = 0;
        while at < text.len() {
            let mut next = (at + 4).min(text.len());
            while !text.is_char_boundary(next) {
                next += 1;
            }
            let fade = (reveal.fade_at(source(at)) * 20.).round() / 20.;
            match out.last_mut() {
                Some((r, f)) if *f == fade => r.end = next,
                _ => out.push((at..next, fade)),
            }
            at = next;
        }
        out.into_iter()
            .filter(|(_, f)| *f > 0.)
            .map(|(r, f)| (r, HighlightStyle { fade_out: Some(f), ..Default::default() }))
            .collect()
    }

    fn code(&self, lang: Option<&str>, code: &str, source: Range<usize>) -> AnyElement {
        let t = self.md.theme;
        let code = code.strip_suffix('\n').unwrap_or(code);
        let spans = lang.and_then(Language::for_name).and_then(|l| syntax::highlight(l, code));
        // Code starts after the opening fence's line.
        let fence = self.md.src.get(source.clone()).and_then(|s| s.find('\n')).map_or(0, |n| n + 1);
        let mut offset = source.start + fence;
        let lines = code.split('\n').enumerate().map(|(i, line)| {
            let mut hl: Vec<(Range<usize>, HighlightStyle)> = spans
                .as_ref()
                .and_then(|s| s.get(i))
                .map(|s| {
                    s.iter()
                        .map(|(r, k)| (r.start.min(line.len())..r.end.min(line.len()), highlight_style(&t.syntax, *k)))
                        .filter(|(r, _)| r.start < r.end)
                        .collect()
                })
                .unwrap_or_default();
            let start = offset;
            offset += line.len() + 1;
            let fades = self.fades(line, |b| start + b);
            hl = gpui::combine_highlights(hl, fades).collect();
            div()
                .min_h(px(self.md.size * 1.4))
                .whitespace_nowrap()
                .child(StyledText::new(SharedString::from(line.to_string())).with_highlights(hl))
        });
        div()
            .id(gpui::ElementId::Name(self.id()))
            .p(px(metrics::GAP))
            .rounded(px(t.style.row_radius))
            .bg(t.card)
            .border_1()
            .border_color(t.hairline)
            .font_family(t.style.font_code)
            .text_size(px(self.md.size * 0.9))
            .text_color(t.text)
            .overflow_x_scroll()
            .children(lines)
            .into_any_element()
    }

    fn table(&self, align: &[Align], head: &[Inline], rows: &[Vec<Inline>]) -> AnyElement {
        let t = self.md.theme;
        let row = |cells: &[Inline], header: bool| {
            div().flex().border_b_1().border_color(t.hairline).children(cells.iter().enumerate().map(|(i, cell)| {
                let d = div().flex_1().min_w_0().px(px(space::S8)).py(px(space::S6)).flex();
                let d = match align.get(i) {
                    Some(Align::Right) => d.justify_end(),
                    Some(Align::Center) => d.justify_center(),
                    _ => d,
                };
                d.when(header, |d| d.font_weight(FontWeight::SEMIBOLD)).child(self.inline(cell, self.md.size))
            }))
        };
        div()
            .flex()
            .flex_col()
            .rounded(px(t.style.row_radius))
            .border_1()
            .border_color(t.hairline)
            .overflow_hidden()
            .child(row(head, true).bg(t.card))
            .children(rows.iter().map(|r| row(r, false)))
            .into_any_element()
    }
}

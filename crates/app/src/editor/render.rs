//! Drawing a text field: the gutter, lines in their syntax colors, selections
//! and carets, problems, blame, the review, git and conflict bars and the
//! cards over it; and laying a line out in its colors.

use std::time::Instant;

use gpui::{
    AnimationExt as _,
    Context, ElementInputHandler, FontStyle, HighlightStyle, Hsla, MouseButton, ScrollEvent, ShapedLine, SharedString, TextRun,
    Window, canvas, div, font, prelude::*, px,
};
use yaat_core::{text::syntax::Kind, vcs::git as core_git};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, Surfaces, button, line},
    motion::{self, Glide},
    scrollbar::BarMark,
    theme::{Syntax, fonts, metrics, space},
};

use super::{
    CARET_ROOM, CARET_W, Editor, EditorSettings, Guides, InlineBlame, LineHighlight, Mode, PROMPT_MAX_ROWS, Row, SIDE_MARGIN, minimap, now_secs,
    git::git_mark,
    go_to_line::GO_TO_W,
    language::severity_color,
    motion_scale,
    text_motion::{TextMotion, motion_line, shift},
};
use crate::shell::registry;

/// A problem's underline: its thickness, and how far above the row's bottom.
const UNDERLINE_H: f32 = 1.5;
const UNDERLINE_INSET: f32 = 2.;

/// Spaces between a line's end and its blame.
const BLAME_GAP: f32 = 4.;

/// Selected spans of a line (start, end, runs past its end) and its caret.
/// What a visible line draws over its text.
#[derive(Default)]
struct LineMarks {
    /// Selected byte spans, whether the selection runs past the line's end,
    /// and, while a caret glides along this line, its x and which edge it
    /// moves (true: the end), so the selection grows with it.
    selections: Vec<(usize, usize, bool, Option<(bool, f32)>)>,
    /// Text inserted a moment ago, by byte span, with how far faded in (0 to 1).
    fades: Vec<(std::ops::Range<usize>, f32)>,
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        // The hover card went while holding the keys: they come back here.
        if self.hover.is_none()
            && let Some(focus) = self.hover_focus.take()
            && focus.is_focused(window)
        {
            window.focus(&self.focus, cx);
        }
        if !self.folds.is_empty() {
            self.open_folds_at_carets(cx);
        }
        let settings: EditorSettings = registry::settings(cx, self.language);
        if self.mode == Mode::File && settings.line_height != self.line_h && settings.line_height > 0. {
            // Keeps the same line at the top.
            self.line_h = settings.line_height;
            self.scroll.set_line_height(self.line_h);
            self.scroll.set_max(self.rows.len().saturating_sub(1) as f32 * self.line_h);
        }
        match self.mode {
            Mode::File => {
                self.font_family = settings.font(&self.theme).into();
                self.font_size = settings.font_size;
            }
            Mode::Prompt | Mode::Field => self.font_family = self.theme.style.font_ui.into(),
        }
        // A prompt rewraps when its width changes (first paint, resized pane).
        if self.mode == Mode::Prompt && self.area.get().size.width.as_f32() - self.gutter_w() - CARET_ROOM != self.wrap_w {
            let rows = self.lines.iter().enumerate().map(|(ix, l)| Row::Line { ix, changed: false, start: 0, end: l.len() }).collect();
            self.set_rows(rows, cx);
        }
        let line_h = self.line_h;
        // An empty prompt or field shows what it is for.
        let empty_prompt = self.mode != Mode::File && self.lines.iter().all(|l| l.is_empty());
        let unreadable: Option<SharedString> = self.unreadable(cx).map(|why| format!("{why} It is not shown, and Yaat will not save over it.").into());
        // The scroll bars' drags and clicks, before the glides move.
        if self.vbar.apply(&mut self.scroll) | self.hbar.apply(&mut self.hscroll) {
            window.request_animation_frame();
        }
        if self.scroll.tick(Instant::now()) {
            if cx.reduce_motion() {
                self.scroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        // New text fades in, whoever wrote it.
        let now = Instant::now();
        self.motion_scale = motion_scale(&settings, cx);
        self.minimap_on = settings.minimap;
        let (text_in, text_out) = (motion::TEXT_IN.mul_f32(self.motion_scale), motion::TEXT_OUT.mul_f32(self.motion_scale));
        self.fresh.expire(now, text_in + motion::TEXT_STAGGER_MAX.mul_f32(self.motion_scale));
        let fading = !self.fresh.is_empty() && self.motion_scale > 0.;
        if fading {
            window.request_animation_frame();
        }
        let t = self.theme;
        let gutter_w = px(self.gutter_w());
        // Draw on whole device pixels so glyphs stay crisp mid-glide.
        let scale = window.scale_factor();
        let offset = (self.scroll.offset() * scale).round() / scale;
        // A caret asked to be shown sideways: its x needs the window, so here.
        let mut revealed_x = 0f32;
        if let Some(at) = self.reveal_x.filter(|_| self.text_w() > 0.) {
            self.reveal_x = None;
            let b = &self.buffer.read(cx).buffer;
            let at = at.min(b.len());
            let line = b.line_of(at).min(self.lines.len().saturating_sub(1));
            let (_, x) = self.place(line, at - b.line_start(line), window);
            let text_w = self.text_w();
            // Its line may not have been drawn yet (a jump to a far line).
            revealed_x = x;
            self.widest = self.widest.max(x);
            self.hscroll.set_max((self.widest + CARET_ROOM - text_w).max(0.));
            let margin = (self.font_size * SIDE_MARGIN).min(text_w / 4.);
            self.hscroll.reveal_range(x - margin, x + CARET_W + margin, text_w, now);
        }
        if self.hscroll.tick(now) {
            if cx.reduce_motion() {
                self.hscroll.finish();
            } else {
                window.request_animation_frame();
            }
        }
        let offset_x = if self.scrolls_x() { (self.hscroll.offset() * scale).round() / scale } else { 0. };
        let pad = self.pad();
        let changed_bg = Hsla { a: 0.10, ..t.origin.agent };
        let focused = self.focus.is_focused(window);
        let selection_bg = if focused { t.accent_fill_strong } else { t.accent_fill };
        let b = &self.buffer.read(cx).buffer;
        let mut fx = if fading { self.text_motion(b, now, text_in, text_out, window) } else { TextMotion::default() };
        // Rows sliding in from outside the view are drawn too.
        let reach = (fx.slides.iter().map(|s| s.dy.abs()).sum::<f32>() / line_h).ceil() as usize;
        let first = (((offset - pad) / line_h).floor().max(0.) as usize).saturating_sub(reach);
        let visible = (window.viewport_size().height.as_f32() / line_h).ceil() as usize + 2 + 2 * reach;
        let last = (first + visible).min(self.rows.len());
        let shown_lines = self.rows[first.min(last)..last].iter().filter_map(|r| match r {
            Row::Line { ix, .. } => Some(*ix),
            _ => None,
        });
        if self.mode == Mode::File {
            self.add_inlay_hints(&mut fx, shown_lines.collect::<Vec<_>>().into_iter(), window);
        }

        // Carets glide to their heads. A jump farther than the view snaps:
        // the scroll glide carries it.
        let targets: Vec<(f32, f32)> = if focused {
            self.edit
                .selections()
                .iter()
                .map(|s| {
                    let line = b.line_of(s.head).min(self.lines.len().saturating_sub(1));
                    let col = s.head - b.line_start(line);
                    let (row, x) = self.place(line, col, window);
                    // Wrapped lines don't slide text aside (see the rows below).
                    let shift = if self.wrapped(line) { 0. } else { fx.shift_x(line, col) };
                    (x + shift, row as f32 * line_h + fx.row_offset(row))
                })
                .collect()
        } else {
            Vec::new()
        };
        if self.carets.len() != targets.len() {
            self.carets = targets.iter().map(|&(x, y)| [Glide::new(x), Glide::new(y)]).collect();
        }
        let dt = self.caret_frame.map_or(0., |t| (now - t).as_secs_f32().min(0.05));
        let far = self.area.get().size.height.as_f32().max(line_h * 4.);
        let snap = self.motion_scale == 0.;
        let caret_tau = motion::CARET_TAU * self.motion_scale;
        let mut moving = false;
        for (g, &to) in self.carets.iter_mut().zip(&targets) {
            moving |= motion::glide_caret(g, to, dt, caret_tau, far, snap);
        }
        if moving {
            self.caret_frame = Some(now);
            window.request_animation_frame();
        } else {
            self.caret_frame = None;
        }
        let carets = &self.carets;
        // The caret lines: their numbers brighten, and a band runs behind
        // them, gliding with each caret (where its head is, unfocused).
        let caret_lines: std::collections::HashSet<usize> = if self.mode == Mode::File {
            self.edit.selections().iter().map(|s| b.line_of(s.head)).collect()
        } else {
            Default::default()
        };
        // Who last changed the caret's line (or the pointer's), faint after
        // its text; nothing on a line not committed yet.
        let blame_line = match settings.inline_blame {
            _ if self.mode != Mode::File => None,
            InlineBlame::Off => None,
            InlineBlame::Caret => self.blame_resting.then(|| b.line_of(self.edit.primary().head)),
            InlineBlame::Hover => self.pointer_line,
        };
        let blame_text = blame_line
            .and_then(|line| self.blame_of(line))
            .flatten()
            .map(|c| format!("{}, {} • {}", c.author, core_git::ago(c.time, now_secs()), c.summary));
        let band = (self.mode == Mode::File).then_some(settings.line_highlight).filter(|h| *h != LineHighlight::None);
        let mut band_ys: Vec<(usize, f32)> = if !carets.is_empty() {
            carets.iter().map(|g| ((g[1].target / line_h).round() as usize, g[1].value)).collect()
        } else {
            caret_lines
                .iter()
                .filter_map(|&l| self.line_rows.get(l).map(|&row| (row, row as f32 * line_h + fx.row_offset(row))))
                .collect()
        };
        band_ys.sort_by_key(|(row, _)| *row);
        band_ys.dedup_by_key(|(row, _)| *row);
        let band_bg = Hsla { a: if focused { 0.06 } else { 0.03 }, ..t.text };
        // Block guides: the innermost block around the main caret is active.
        let caret_line = b.line_of(self.edit.primary().head);
        let active_block = self.blocks.iter().filter(|k| (k.line..=k.last).contains(&caret_line)).max_by_key(|k| k.line).map(|k| k.line);
        let guides = if self.mode == Mode::File { settings.guides } else { Guides::None };
        let space_w = self.shape(&" ".into(), window).width.as_f32();
        let (guide_color, active_guide_color) = (Hsla { a: 0.16, ..t.text }, Hsla { a: 0.6, ..t.accent });

        // Per visible line: selected byte spans (and whether the selection
        // runs past the line's end) and text fading in.
        let decorate = |ix: usize| -> LineMarks {
            let (ls, le) = (b.line_start(ix), b.line_end(ix));
            let mut marks = LineMarks { fades: fx.fades.get(&ix).cloned().unwrap_or_default(), ..Default::default() };
            for (i, s) in self.edit.selections().iter().enumerate() {
                let r = s.range();
                if !s.is_empty() && r.start <= le && r.end > ls {
                    let (start, end, past) = (r.start.max(ls) - ls, r.end.min(le) - ls, r.end > le);
                    // The edge at the head follows its caret once the caret is on this line.
                    let glide = carets
                        .get(i)
                        .filter(|g| (ls..=le).contains(&s.head) && (g[1].value - g[1].target).abs() < 0.5)
                        .map(|g| (s.head == r.end, g[0].value));
                    if start < end || past {
                        marks.selections.push((start, end, past, glide));
                    }
                }
            }
            marks
        };
        let decorations: std::collections::HashMap<usize, LineMarks> = (first..last)
            .filter_map(|r| match self.rows[r] {
                Row::Line { ix, .. } => Some((ix, decorate(ix))),
                _ => None,
            })
            .collect();

        // Text right of the gutter, clipped to it and moved by the sideways
        // scroll; the gutter stays put.
        let scrolled = |text: gpui::Div| div().flex_1().min_w_0().h_full().overflow_hidden().child(text.left(px(-offset_x)));
        let problems = self.problems_by_line(cx);
        let mut widest = 0f32;
        let rows: Vec<gpui::Div> = (first..last)
            .map(|r| {
                let dy = fx.row_offset(r);
                let row = div()
                    .h(px(line_h))
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(dy != 0., |d| d.relative().top(px(dy)));
                let gutter = |label: String, caret: bool| {
                    div()
                        .w(gutter_w)
                        .flex_none()
                        .when(gutter_w > px(0.), |d| d.pr(px(space::S16)))
                        .relative()
                        .flex()
                        .justify_end()
                        .text_color(if caret { t.text_muted } else { t.text_faint })
                        .child(label)
                };
                // A block's first line: a chevron in the gutter's margin folds it,
                // shown while the pointer is over the text or when folded.
                let chevron = |line: usize, folded: bool| {
                    div()
                        .absolute()
                        .right(px(0.))
                        .top(px(0.))
                        .bottom(px(0.))
                        .w(px(space::S16))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(fonts::MICRO))
                        .text_color(t.text_faint)
                        .cursor_pointer()
                        .hover(|d| d.text_color(t.text))
                        .when(!folded, |d| d.opacity(0.).group_hover("editor-lines", |d| d.opacity(1.)))
                        .child(if folded { "▸" } else { "▾" })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_fold(line, cx);
                            }),
                        )
                };
                match &self.rows[r] {
                    Row::Line { ix, changed, start: seg_start, end: seg_end } => {
                        let full = &self.lines[*ix];
                        let (seg_start, seg_end) = (*seg_start, (*seg_end).min(full.len()));
                        // A wrapped line draws one piece per row, its marks clipped to it.
                        let whole = seg_start == 0 && seg_end == full.len();
                        let text = if whole { full.clone() } else { SharedString::from(full[seg_start..seg_end].to_string()) };
                        let clip = |r: std::ops::Range<usize>| {
                            let (a, z) = (r.start.max(seg_start), r.end.min(seg_end));
                            (a < z).then(|| a - seg_start..z - seg_start)
                        };
                        let highlights = self
                            .spans
                            .get(*ix)
                            .map(|spans| {
                                spans
                                    .iter()
                                    // `lines()` drops a trailing `\r`; clip spans that ran onto it.
                                    .filter_map(|(r, k)| Some((clip(r.clone())?, highlight_style(&t.syntax, *k))))
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let marks = decorations.get(ix);
                        let spans: Vec<_> = marks
                            .map(|m| m.selections.as_slice())
                            .unwrap_or_default()
                            .iter()
                            .filter_map(|&(s, e, past, glide)| {
                                if whole {
                                    return Some((s, e, past, glide));
                                }
                                let past = past && seg_end == full.len();
                                let (a, z) = (s.max(seg_start), e.min(seg_end));
                                (a < z || (past && e >= seg_end)).then(|| (a.min(z) - seg_start, z - seg_start, past, None))
                            })
                            .collect();
                        let fades: Vec<_> = marks
                            .map(|m| m.fades.clone())
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|(r, shown)| Some((clip(r)?, shown)))
                            .collect();
                        let (shaped, colors) = self.shape_styled(&text, &highlights, window);
                        let line_ix = *ix;
                        let shift = |i: usize| if whole { fx.shift_x(line_ix, i) } else { 0. };
                        // The line's end, past what stands there too (a chaining hint).
                        let end_x = shaped.x_for_index(full.len()).as_f32()
                            + if whole { fx.inline.get(&line_ix).map_or(0., |items| self::shift(items, full.len(), true)) } else { 0. };
                        widest = widest.max(end_x);
                        let x = |i: usize| shaped.x_for_index(i).as_f32() + shift(i);
                        let inline = if whole { fx.inline.get(ix).cloned().unwrap_or_default() } else { Vec::new() };
                        // A selection that takes the line break shows half a space past the end.
                        let past_w = self.font_size * 0.3;
                        // A line with problems: its number in the worst one's colour, each underlined.
                        let line_problems = problems.get(ix).filter(|_| whole);
                        let git_mark = self.git_marks.get(ix).filter(|_| whole).map(|&m| {
                            let line = *ix;
                            git_mark(&t, m, line_h).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle_peek(line, m, cx);
                                }),
                            )
                        });
                        let opens_block = self.mode == Mode::File && whole && self.blocks.binary_search_by_key(&line_ix, |k| k.line).is_ok();
                        let is_folded = opens_block && self.folds.contains(&line_ix);
                        // A folded line ends in a pill that opens it.
                        let pill = is_folded.then(|| {
                            div()
                                .absolute()
                                .top(px(line_h * 0.2))
                                .bottom(px(line_h * 0.2))
                                .left(px(end_x + space_w))
                                .px(px(space_w * 0.5))
                                .flex()
                                .items_center()
                                .rounded(px(line_h * 0.15))
                                .bg(t.accent_fill)
                                .text_color(t.text_muted)
                                .cursor_pointer()
                                .hover(|d| d.bg(t.accent_fill_strong))
                                .child("⋯")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_fold(line_ix, cx);
                                    }),
                                )
                        });
                        // Guides of the blocks this line is inside, through its indentation only.
                        let lead = full.len() - full.trim_start().len();
                        let blank = lead == full.len();
                        let guide_divs = self
                            .blocks
                            .iter()
                            .take_while(|k| k.line < line_ix)
                            .filter(|k| k.hidden.contains(&line_ix) && (blank || lead > k.indent) && whole)
                            .filter(|k| guides == Guides::All || (guides == Guides::Active && Some(k.line) == active_block))
                            .map(|k| {
                                let gx = if blank { k.indent as f32 * space_w } else { x(k.indent) };
                                let color = if Some(k.line) == active_block { active_guide_color } else { guide_color };
                                div().absolute().top(px(0.)).bottom(px(0.)).left(px(gx)).w(px(1.)).bg(color)
                            })
                            .collect::<Vec<_>>();
                        let underlines = line_problems.into_iter().flat_map(|(_, all)| all).map(|(r, s)| {
                            let (left, right) = (x(r.start), x(r.end));
                            div()
                                .absolute()
                                .bottom(px(UNDERLINE_INSET))
                                .h(px(UNDERLINE_H))
                                .left(px(left))
                                .w(px((right - left).max(UNDERLINE_H)))
                                .bg(severity_color(&t, *s))
                        });
                        row.when(*changed, |d| d.bg(changed_bg).border_l_2().border_color(t.origin.agent))
                            .when_some(self.conflict_tint(line_ix), |d, c| d.bg(c))
                            .child(
                                gutter(if self.mode == Mode::File { format!("{}", ix + 1) } else { String::new() }, caret_lines.contains(ix))
                                    .when_some(line_problems, |d, (worst, _)| d.text_color(severity_color(&t, *worst)))
                                    .children(git_mark)
                                    .when(opens_block, |d| d.child(chevron(line_ix, is_folded))),
                            )
                            .child(scrolled(
                                div()
                                    .relative()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .text_color(t.text)
                                    .whitespace_nowrap()
                                    .children(spans.iter().map(|&(start, end, past, glide)| {
                                        let (mut left, mut right) = (x(start), x(end));
                                        match glide {
                                            Some((true, gx)) => right = gx,
                                            Some((false, gx)) => left = gx,
                                            None => {}
                                        }
                                        let right = right.max(left) + if past { past_w } else { 0. };
                                        div().absolute().top(px(0.)).bottom(px(0.)).left(px(left)).w(px(right - left)).bg(selection_bg)
                                    }))
                                    .children(guide_divs)
                                    .children(pill)
                                    .children(underlines)
                                    .children(blame_text.clone().filter(|_| whole && blame_line == Some(line_ix)).map(|text| {
                                        div()
                                            .absolute()
                                            .left(px(end_x + space_w * BLAME_GAP))
                                            .text_color(t.text_faint)
                                            .whitespace_nowrap()
                                            .child(text)
                                    }))
                                    .child(motion_line(shaped.clone(), colors, fades, inline, t.text_muted, t.text_faint, line_h)),
                            ))
                    }
                    Row::Removed(text) => row
                        .border_l_2()
                        .border_color(t.hairline)
                        .child(gutter(String::new(), false))
                        .child(scrolled(
                            div().relative().h_full().flex().items_center().text_color(t.text_faint).line_through().whitespace_nowrap().child(text.clone()),
                        )),
                    Row::Bar(hi) => row.child(div().w(gutter_w).flex_none()).child(self.render_bar(*hi, cx)),
                    Row::GitBar => row.child(div().w(gutter_w).flex_none()).child(self.render_git_bar(cx)),
                    Row::ConflictBar(k) => row.child(div().w(gutter_w).flex_none()).child(self.render_conflict_bar(*k, cx)),
                }
            })
            .collect();
        // Sideways, as far as the widest line drawn lets the caret past its end.
        if std::mem::take(&mut self.remeasure) {
            self.widest = widest.max(revealed_x);
        } else if widest > self.widest {
            self.widest = widest;
        }
        let max_x = if self.scrolls_x() { (self.widest + CARET_ROOM - self.text_w()).max(0.) } else { 0. };
        self.hscroll.set_max(max_x);
        if self.hscroll.offset() != offset_x && offset_x > max_x {
            // The text got narrower under the view: draw it again, in bounds.
            window.request_animation_frame();
        }

        let view_h = self.area.get().size.height.as_f32();
        let marks = self.row_marks(&t, &problems);
        let minimap = self.render_minimap(&t, view_h, &marks, cx);
        let minimap_w = if minimap.is_some() { minimap::WIDTH } else { 0. };
        // The text's own height: the file scrolls past its end, the bar does not.
        let bar_marks: Vec<_> = marks
            .iter()
            .map(|&(a, z, color)| BarMark { start: pad + a as f32 * line_h, end: pad + z as f32 * line_h, color })
            .collect();
        let vbar = self.vbar.render_marked("editor-vbar", &t, self.scroll.offset(), view_h, self.rows.len() as f32 * line_h + 2. * pad, &bar_marks);
        let text_w = self.text_w();
        let hbar = (self.mode == Mode::File && text_w > 0.)
            .then(|| self.hbar.render("editor-hbar", &t, self.hscroll.offset(), text_w, text_w + self.hscroll.max()))
            .flatten();
        let in_review = !self.hunks.is_empty();
        let area = self.area.clone();
        let focus = self.focus.clone();
        let entity = cx.entity();
        let completion = self.render_completion(window, cx);
        div()
            .id("editor")
            .key_context("TextEdit")
            .track_focus(&self.focus)
            .map(|d| match self.mode {
                Mode::File => d.size_full(),
                // A prompt grows with its text, then scrolls.
                Mode::Prompt => {
                    let rows = self.rows.len().clamp(1, PROMPT_MAX_ROWS) as f32;
                    d.w_full().h(px(rows * line_h + 2. * pad))
                }
                Mode::Field => d.w_full().h(px(line_h + 2. * pad)),
            })
            .flex()
            .flex_col()
            .child(
                div()
                    .id("editor-lines")
                    .group("editor-lines")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .font_family(self.font_family.clone())
                    .text_size(px(self.font_size))
                    .cursor_text()
                    .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_scroll(event, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                        // Into the hover card keeps it.
                        let on_card = this.hover.as_ref().and_then(|h| h.bounds.get()).is_some_and(|b| b.contains(&window.mouse_position()));
                        if !*hovered && !on_card {
                            this.hide_hover(cx);
                        }
                        if !*hovered && this.pointer_line.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .children(self.render_hover(window, cx))
                    .children(self.go_to.as_ref().map(|g| {
                        div()
                            .absolute()
                            .top(px(space::S8))
                            .right(px(space::S16))
                            .w(px(GO_TO_W))
                            .flex()
                            .items_center()
                            .gap(px(space::S8))
                            .px(px(space::S10))
                            .py(px(space::S4))
                            .raised(&t)
                            .font_family(t.style.font_ui)
                            .text_size(px(fonts::CAPTION))
                            .cursor_default()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(div().flex_none().text_color(t.text_muted).child("Go to line"))
                            .child(div().flex_1().min_w_0().child(g.field.clone()))
                            .child(div().flex_none().text_color(t.text_faint).child("line:col"))
                    }))
                    .children(self.render_rename())
                    .children(self.render_actions())
                    .children(completion)
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = false))
                    // Records where the lines area is, for hit tests.
                    .child(
                        canvas(
                            move |bounds, _, _| area.set(bounds),
                            // Typed text and input methods reach the focused field through this.
                            move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx),
                        )
                        .absolute()
                        .size_full(),
                    )
                    // Caret line bands, under the text.
                    .children(band.into_iter().flat_map(|h| {
                        band_ys.iter().map(move |&(_, y)| {
                            let d = div().absolute().top(px(pad + y - offset)).h(px(line_h)).bg(band_bg);
                            match h {
                                LineHighlight::Gutter => d.left(px(0.)).w(gutter_w),
                                LineHighlight::Line => d.left(gutter_w).right(px(0.)),
                                _ => d.left(px(0.)).right(px(0.)),
                            }
                        })
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(0.))
                            .right(px(0.))
                            .top(px(pad + first as f32 * line_h - offset))
                            .flex()
                            .flex_col()
                            .children(rows)
                            // Removed lines erase in the gap, which closes over them once they are gone.
                            .children(fx.gaps.iter().filter(|g| (first..last).contains(&g.row)).map(|g| {
                                let row_top = (g.row - first) as f32 * line_h + fx.row_offset(g.row);
                                let top = if g.above { row_top - g.height } else { row_top + line_h };
                                div()
                                    .absolute()
                                    .left(gutter_w)
                                    .right(px(0.))
                                    .top(px(top))
                                    .h(px(g.height))
                                    .overflow_hidden()
                                    .children(g.lines.iter().map(|(l, fades)| {
                                        let colors = vec![(l.len(), t.text_muted)];
                                        div().h(px(line_h)).relative().left(px(-offset_x)).flex().items_center().child(motion_line(
                                            l.clone(),
                                            colors,
                                            fades.clone(),
                                            Vec::new(),
                                            t.text_muted,
                                            t.text_faint,
                                            line_h,
                                        ))
                                    }))
                            })),
                    )
                    // An empty prompt shows what it is for, focused or not, under
                    // the caret; it fades in as the last letter fades out.
                    .when(empty_prompt, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .right(px(0.))
                                .top(px(pad))
                                .h(px(line_h))
                                .flex()
                                .items_center()
                                .text_color(t.text_faint)
                                .child(line(self.placeholder.clone()))
                                .with_animation(
                                    "prompt-placeholder",
                                    gpui::Animation::new(motion::TEXT_IN.mul_f32(self.motion_scale.max(0.01))).with_easing(motion::standard()),
                                    |d, p| d.opacity(p),
                                ),
                        )
                    })
                    // A file that could not be read says why instead of showing empty.
                    .when_some(unreadable, |d, why| {
                        d.child(
                            div()
                                .absolute()
                                .left(gutter_w)
                                .top(px(pad))
                                .h(px(line_h))
                                .flex()
                                .items_center()
                                .text_color(t.text_muted)
                                .child(why),
                        )
                    })
                    // Carets, over the text, clipped beside the gutter. Static
                    // between moves: the design has no looping motion.
                    .child(div().absolute().top(px(0.)).bottom(px(0.)).left(gutter_w).right(px(0.)).overflow_hidden().children(
                        self.carets.iter().map(|g| {
                            let row = (g[1].target / line_h) as usize;
                            let border = if matches!(self.rows.get(row), Some(Row::Line { changed: true, .. })) { 2. } else { 0. };
                            div()
                                .absolute()
                                .top(px(pad + g[1].value - offset + line_h * 0.15))
                                .h(px(line_h * 0.7))
                                // Never past the clipped left edge: a caret at column 0 of a prompt stays whole.
                                .left(px((border + g[0].value - 0.75).max(0.) - offset_x))
                                .w(px(CARET_W))
                                .bg(t.accent)
                        }),
                    ))
                    // The scroll bars: down the right edge, and sideways under the text (past the gutter).
                    .children(minimap)
                    .children(vbar)
                    .children(hbar.map(|bar| div().absolute().left(gutter_w).right(px(minimap_w)).top(px(0.)).bottom(px(0.)).child(bar))),
            )
            .when(in_review, |d| {
                let button = |id: &'static str, label: &'static str| button(&t, id, ButtonKind::Filled, ButtonSize::Medium, label);
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(space::S8))
                        .px(px(metrics::GAP * 1.5))
                        .py(px(space::S6))
                        .border_t_1()
                        .border_color(t.hairline)
                        .font_family(t.style.font_ui)
                        .text_size(px(fonts::SECONDARY))
                        .child(div().size(px(metrics::DOT)).rounded_full().bg(t.origin.agent))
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

impl Editor {
    /// A line laid out in its syntax colors and font styles, with its colors
    /// by run (byte length, color) for `motion_line`.
    fn shape_styled(
        &self,
        text: &SharedString,
        highlights: &[(std::ops::Range<usize>, HighlightStyle)],
        window: &Window,
    ) -> (ShapedLine, Vec<(usize, Hsla)>) {
        let base = font(self.font_family.clone());
        let run = |len: usize, style: Option<&HighlightStyle>| TextRun {
            len,
            font: match style.and_then(|s| s.font_style) {
                Some(s) => gpui::Font { style: s, ..base.clone() },
                None => base.clone(),
            },
            color: style.and_then(|s| s.color).unwrap_or(self.theme.text),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let mut runs = Vec::new();
        let mut at = 0;
        for (r, style) in highlights {
            if r.start < at || r.end > text.len() || r.start >= r.end {
                continue;
            }
            if r.start > at {
                runs.push(run(r.start - at, None));
            }
            runs.push(run(r.end - r.start, Some(style)));
            at = r.end;
        }
        if at < text.len() || runs.is_empty() {
            runs.push(run(text.len() - at, None));
        }
        let colors = runs.iter().map(|r| (r.len, r.color)).collect();
        (window.text_system().shape_line(text.clone(), px(self.font_size), &runs, None), colors)
    }
}

pub(crate) fn highlight_style(colors: &Syntax, kind: Kind) -> HighlightStyle {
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

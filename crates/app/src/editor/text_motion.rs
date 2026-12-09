//! Text that changed a moment ago, in motion (Stele: project/yaat/
//! architecture/text-never-pops-in): rows sliding, inserted characters
//! opening and fading in, deleted ones closing, painted glyph by glyph.

use std::time::{Duration, Instant};

use gpui::{
    Bounds, ContentMask, Hsla, Pixels, ShapedGlyph, ShapedLine, SharedString, Window, canvas, point, prelude::*, px, size,
};
use yaat_ui::motion;

use super::Editor;

/// Rows moving by `dy`: those after `row`, or from `row` on when `inclusive`.
pub(super) struct Slide {
    row: usize,
    inclusive: bool,
    pub(super) dy: f32,
}

/// Removed lines, drawn below (or, for whole lines, above) `row` while the gap closes.
pub(super) struct Gap {
    pub(super) row: usize,
    pub(super) above: bool,
    /// Each removed line, with how much of each character is left (by byte span).
    pub(super) lines: Vec<(ShapedLine, Fades)>,
    pub(super) height: f32,
}

/// Characters by byte span, with how much of each is shown (0 to 1).
type Fades = Vec<(std::ops::Range<usize>, f32)>;

/// One character of an edit inside a line: its byte span (in the line, or
/// in the deleted text), how much of its width is open (0 to 1), its width.
#[derive(Clone)]
pub(super) struct Char {
    span: std::ops::Range<usize>,
    open: f32,
    w: f32,
}

/// Text changing inside a line. Each character opens or closes on its own
/// clock, so the text after it slides over character by character.
#[derive(Clone)]
pub(super) enum Inline {
    /// Deleted text at a column, laid out on its own.
    Closing { col: usize, text: Box<ShapedLine>, chars: Vec<Char> },
    /// An inlay hint at a column, `w` wide: open for good.
    Hint { col: usize, text: Box<ShapedLine>, w: f32 },
    /// Inserted text: its characters, spans of the line.
    Opening { start: usize, chars: Vec<Char> },
}

impl Inline {
    pub(super) fn col(&self) -> usize {
        match self {
            Inline::Closing { col, .. } | Inline::Hint { col, .. } => *col,
            Inline::Opening { start, .. } => *start,
        }
    }

    /// How far it moves what sits at `col` from where it will rest: right by
    /// deleted text still open before it (at `col` too when `at_col`: the
    /// caret sits left of a ghost, the text right of it), left by inserted
    /// text not open yet.
    fn shift(&self, col: usize, at_col: bool) -> f32 {
        match self {
            Inline::Closing { col: c, chars, .. } if *c < col || (at_col && *c == col) => chars.iter().map(|c| c.open * c.w).sum(),
            Inline::Opening { chars, .. } => chars.iter().filter(|c| c.span.start < col).map(|c| -(1. - c.open) * c.w).sum(),
            Inline::Hint { col: c, w, .. } if *c < col || (at_col && *c == col) => *w,
            _ => 0.,
        }
    }
}

pub(super) fn shift(items: &[Inline], col: usize, at_col: bool) -> f32 {
    items.iter().map(|i| i.shift(col, at_col)).sum()
}

#[test]
fn a_hint_keeps_the_caret_on_its_left_and_the_text_on_its_right() {
    let hint = |col: usize, w: f32| Inline::Hint { col, text: Box::default(), w };
    let items = [hint(3, 20.), hint(7, 5.)];
    // Before the first hint, nothing moves.
    assert_eq!(shift(&items, 2, true), 0.);
    // At its column: the caret stays left of it, the character there moves right.
    assert_eq!(shift(&items, 3, false), 0.);
    assert_eq!(shift(&items, 3, true), 20.);
    // Past both: both widths.
    assert_eq!(shift(&items, 8, false), 25.);
}

/// How text that changed a moment ago is drawn this frame (Stele:
/// project/yaat/architecture/text-never-pops-in).
#[derive(Default)]
pub(super) struct TextMotion {
    pub(super) slides: Vec<Slide>,
    /// Per line, inserted characters by byte span, with how far faded in (0 to 1).
    pub(super) fades: std::collections::HashMap<usize, Vec<(std::ops::Range<usize>, f32)>>,
    pub(super) gaps: Vec<Gap>,
    /// Per line, text opening or closing inside it, sorted by column.
    pub(super) inline: std::collections::HashMap<usize, Vec<Inline>>,
}

impl TextMotion {
    pub(super) fn row_offset(&self, row: usize) -> f32 {
        self.slides.iter().filter(|s| row > s.row || (s.inclusive && row == s.row)).map(|s| s.dy).sum()
    }

    /// How far a caret at a column of a line sits from where it will rest.
    pub(super) fn shift_x(&self, line: usize, col: usize) -> f32 {
        self.inline.get(&line).map_or(0., |items| shift(items, col, false))
    }
}

/// More lines than this added at once fade in without sliding the rest.
const MAX_SLIDE_LINES: usize = 40;

impl Editor {
    /// Slides, fades and gaps for text inserted or deleted a moment ago.
    pub(super) fn text_motion(&self, b: &yaat_core::text::buffer::Buffer, now: Instant, text_in: Duration, text_out: Duration, window: &Window) -> TextMotion {
        // Text moving aside is reflow: the `standard` curve, which keeps
        // easing to the end instead of jumping most of the way at once.
        let curve = motion::standard();
        let h = self.line_h;
        let mut fx = TextMotion::default();
        let row_of = |line: usize| self.line_rows.get(line).copied();
        let (per, most) = (
            motion::TEXT_STAGGER.mul_f32(self.motion_scale).as_secs_f32(),
            motion::TEXT_STAGGER_MAX.mul_f32(self.motion_scale).as_secs_f32(),
        );
        // The delay between the characters of an edit of `n` of them.
        let step = |n: usize| per.min(most / n.max(1) as f32);
        // How far through `life` a character starting `delay` into an edit `age` old is.
        let progress = |age: Duration, delay: f32, life: Duration| curve(((age.as_secs_f32() - delay) / life.as_secs_f32()).clamp(0., 1.));
        let width = |l: &ShapedLine, span: &std::ops::Range<usize>| l.x_for_index(span.end).as_f32() - l.x_for_index(span.start).as_f32();
        for (r, age) in self.fresh.spans(now) {
            let inserted = b.slice(r.clone());
            let k = inserted.matches('\n').count();
            let line = b.line_of(r.start);
            let step = step(inserted.chars().count());
            // Characters type in left to right.
            let (mut l, mut ls) = (line, b.line_start(line));
            let mut chars = Vec::new();
            for (i, (o, c)) in inserted.char_indices().enumerate() {
                let at = r.start + o;
                if c == '\n' {
                    (l, ls) = (l + 1, at + 1);
                    continue;
                }
                let p = progress(age, i as f32 * step, text_in);
                let span = at - ls..at - ls + c.len_utf8();
                fx.fades.entry(l).or_default().push((span.clone(), p));
                chars.push((span, p));
            }
            if k == 0 {
                // Within a line: the text after it moves aside as each character opens.
                let Some(text) = self.lines.get(line) else { continue };
                let shaped = self.shape(text, window);
                let chars = chars
                    .into_iter()
                    .filter(|(span, _)| span.end <= text.len())
                    .map(|(span, open)| Char { w: width(&shaped, &span), span, open })
                    .collect();
                fx.inline.entry(line).or_default().push(Inline::Opening { start: r.start - b.line_start(line), chars });
                continue;
            }
            if k > MAX_SLIDE_LINES {
                continue;
            }
            let Some(row) = row_of(line) else { continue };
            // Lines below start where they were and move down; the new ones type in.
            let p = progress(age, 0., text_in);
            fx.slides.push(Slide { row, inclusive: false, dy: -(k as f32) * h * (1. - p) });
        }
        for (g, age) in self.fresh.ghosts(now) {
            let n = g.text.chars().count();
            let step = step(n);
            // The gap closes as the last character to go (the first) goes.
            let gap_left = 1. - progress(age, n.saturating_sub(1) as f32 * step, text_out);
            if gap_left <= 0. || g.at > b.len() {
                continue;
            }
            let line = b.line_of(g.at);
            let Some(row) = row_of(line) else { continue };
            // Characters erase from the end back, as held Backspace does: (byte, char, how much is left).
            let chars: Vec<(usize, char, f32)> =
                g.text.char_indices().enumerate().map(|(i, (o, c))| (o, c, 1. - progress(age, (n - 1 - i) as f32 * step, text_out))).collect();
            // A deleted line, from its byte offset in the deleted text, with its characters' fades.
            let gap_line = |(o, part): (usize, &str)| {
                let fades = chars.iter().filter(|(b, ..)| (o..o + part.len()).contains(b)).map(|(b, c, left)| (b - o..b - o + c.len_utf8(), *left)).collect();
                (self.shape(&SharedString::from(part.to_string()), window), fades)
            };
            let mut pieces = Vec::new();
            let mut o = 0;
            for part in g.text.split('\n') {
                pieces.push((o, part.strip_suffix('\r').unwrap_or(part)));
                o += part.len() + 1;
            }
            if g.at == b.line_start(line) && g.text.ends_with('\n') {
                // Cut lines: the gap is where they were, above what follows.
                let lines: Vec<_> = pieces[..pieces.len() - 1].iter().copied().map(gap_line).collect();
                let height = lines.len() as f32 * h * gap_left;
                fx.slides.push(Slide { row, inclusive: true, dy: height });
                fx.gaps.push(Gap { row, above: true, lines, height });
                continue;
            }
            let head = pieces[0].1;
            if !head.is_empty() {
                let text = self.shape(&SharedString::from(head.to_string()), window);
                let chars = chars
                    .iter()
                    .filter(|(o, ..)| *o < head.len())
                    .map(|&(o, c, open)| {
                        let span = o..o + c.len_utf8();
                        Char { w: width(&text, &span), span, open }
                    })
                    .collect();
                fx.inline.entry(line).or_default().push(Inline::Closing { col: g.at - b.line_start(line), text: Box::new(text), chars });
            }
            if pieces.len() > 1 {
                let lines: Vec<_> = pieces[1..].iter().copied().map(gap_line).collect();
                let height = lines.len() as f32 * h * gap_left;
                fx.slides.push(Slide { row, inclusive: false, dy: height });
                fx.gaps.push(Gap { row, above: false, lines, height });
            }
        }
        for items in fx.inline.values_mut() {
            // Stable: at one column, newest (leftmost) ghost first, as `ghosts()` gives them.
            items.sort_by_key(Inline::col);
        }
        fx
    }
}

/// A line painted glyph by glyph from its resting layout (`colors`: byte
/// lengths and their colors). Inserted characters fade (`fades`) and open,
/// deleted ones close in `ghost`, and the rest slides by what is open. The
/// line is never re-laid out mid-motion, so kerning and ligatures hold and
/// the last frame is the resting frame: nothing settles when motion ends.
pub(super) fn motion_line(
    line: ShapedLine,
    colors: Vec<(usize, Hsla)>,
    fades: Vec<(std::ops::Range<usize>, f32)>,
    items: Vec<Inline>,
    ghost: Hsla,
    hint: Hsla,
    line_h: f32,
) -> impl IntoElement {
    let width = (line.width.as_f32() + shift(&items, line.len(), true)).max(0.);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let o = bounds.origin;
            let baseline = o.y + (bounds.size.height - line.ascent - line.descent) / 2. + line.ascent;
            let color_at = |i: usize| {
                let mut end = 0;
                colors.iter().find(|(len, _)| {
                    end += len;
                    i < end
                })
                .or(colors.last())
                .map_or(ghost, |c| c.1)
            };
            // A glyph at `x`, cut to `clip` px wide while it opens or closes.
            let paint = |window: &mut Window, x: Pixels, font_id, g: &ShapedGlyph, color: Hsla, clip: Option<f32>| {
                let origin = point(x, baseline);
                let draw = |window: &mut Window| {
                    let _ = if g.is_emoji {
                        window.paint_emoji(origin, font_id, g.id, line.font_size)
                    } else {
                        window.paint_glyph(origin, font_id, g.id, line.font_size, color)
                    };
                };
                match clip {
                    Some(w) => window.with_content_mask(Some(ContentMask { bounds: Bounds::new(point(x, o.y), size(px(w), bounds.size.height)) }), draw),
                    None => draw(window),
                }
            };
            for run in &line.runs {
                for g in &run.glyphs {
                    let i = g.index;
                    let alpha = fades.iter().find(|(r, _)| r.contains(&i)).map_or(1., |f| f.1);
                    if alpha <= 0. {
                        continue;
                    }
                    let clip = items.iter().find_map(|it| match it {
                        Inline::Opening { chars, .. } => chars.iter().find(|c| c.span.contains(&i)).and_then(|c| (c.open < 1.).then_some(c.open * c.w)),
                        Inline::Closing { .. } | Inline::Hint { .. } => None,
                    });
                    let mut color = color_at(i);
                    color.a *= alpha;
                    paint(window, o.x + g.position.x + px(shift(&items, i, true)), run.font_id, g, color, clip);
                }
            }
            for (k, it) in items.iter().enumerate() {
                // A hint: its label in the gap it holds open, on a faint pill.
                if let Inline::Hint { col, text, w } = it {
                    let x = o.x + line.x_for_index(*col) + px(shift(&items[..k], *col, true));
                    let pill = Bounds::new(point(x, o.y + px(line_h * 0.15)), size(px(*w), px(line_h * 0.7)));
                    window.paint_quad(gpui::fill(pill, Hsla { a: 0.07, ..hint }).corner_radii(px(line_h * 0.15)));
                    for run in &text.runs {
                        for g in &run.glyphs {
                            paint(window, x + g.position.x, run.font_id, g, hint, None);
                        }
                    }
                    continue;
                }
                let Inline::Closing { col, text, chars } = it else { continue };
                // After everything before it, including newer ghosts at its column.
                let mut x = o.x + line.x_for_index(*col) + px(shift(&items[..k], *col, true));
                for c in chars {
                    if c.open > 0. {
                        let from = text.x_for_index(c.span.start);
                        for run in &text.runs {
                            for g in run.glyphs.iter().filter(|g| c.span.contains(&g.index)) {
                                paint(window, x + g.position.x - from, run.font_id, g, Hsla { a: ghost.a * c.open, ..ghost }, Some(c.open * c.w));
                            }
                        }
                    }
                    x += px(c.open * c.w);
                }
            }
        },
    )
    .flex_none()
    .w(px(width))
    .h(px(line_h))
}

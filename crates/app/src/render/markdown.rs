//! Draws a `core::markdown::Doc`: the one renderer behind `.md` preview tabs
//! and agent replies (Stele: project/yaat/architecture/markdown-and-mermaid).
//! Stateless: callers parse, keep the doc, and render it each frame.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClipboardItem, Div, ElementId, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, ObjectFit, SharedString, StyledImage as _, StrikethroughStyle, StyledText, UnderlineStyle, Window, div, img, prelude::*, px,
};
use yaat_core::{
    rendered::markdown::{Align, Block, Doc, Inline, Item},
    rendered::refs::{self, Target},
    text::syntax::{self, Language},
    rendered::text_select::Break,
};
use yaat_ui::{
    Theme,
    components::{MarkKind, Surfaces, check_mark, icon_button},
    motion::{self, Reveal},
    theme::{fonts, metrics, space},
};

use crate::{
    editor::highlight_style,
    git::{self, Git, Open},
    git::issues::{IssueCard, Issues},
    render::text_select::Pieces,
};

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
    /// Makes the text selectable, its pieces in this group.
    pub select: Option<&'a Pieces>,
    /// The folder relative paths are from (the project, a `.md` file's):
    /// paths and `#51` in the text become links. None: only Markdown links.
    pub base: Option<&'a Path>,
}

pub fn render(md: &Markdown, cx: &mut App) -> AnyElement {
    let issues = md.base.is_some() && Issues::tracked(cx);
    let r = Renderer { md, next_id: Cell::new(0), lead: RefCell::new(None), lists: Cell::new(0), issues };
    r.blocks(&md.doc.blocks, cx).into_any_element()
}

struct Renderer<'a, 'b> {
    md: &'b Markdown<'a>,
    next_id: Cell<usize>,
    /// A list item's marker and break, for the first piece of text in it.
    lead: RefCell<Option<(String, Break)>>,
    /// How many lists the text drawn now is in.
    lists: Cell<usize>,
    /// `#51` is a link: the project has an issue tracker.
    issues: bool,
}

impl Renderer<'_, '_> {
    fn id(&self) -> SharedString {
        let n = self.next_id.get();
        self.next_id.set(n + 1);
        format!("{}-{n}", self.md.id).into()
    }

    /// How the next piece of text joins the one before it when copied
    /// (`brk`, unless it starts a list item), and what leads it.
    fn joint(&self, brk: Break) -> (Break, Option<String>) {
        match self.lead.borrow_mut().take() {
            Some((lead, brk)) => (brk, Some(lead)),
            None => (brk, None),
        }
    }

    /// `child`, which draws `text` with `layout`, as a selectable piece when
    /// the text is selectable.
    fn piece(&self, text: SharedString, layout: gpui::TextLayout, brk: Break, child: impl IntoElement) -> AnyElement {
        let (brk, lead) = self.joint(brk);
        match self.md.select {
            Some(pieces) => pieces.piece(text, layout, brk, lead, child),
            None => child.into_any_element(),
        }
    }

    fn blocks(&self, blocks: &[Block], cx: &mut App) -> Div {
        div().flex().flex_col().gap(px(metrics::GAP)).children(blocks.iter().map(|b| self.block(b, cx)))
    }

    fn block(&self, block: &Block, cx: &mut App) -> AnyElement {
        let t = self.md.theme;
        match block {
            Block::Paragraph(text) if only_images(text, self.md.base) => self.images(text),
            Block::Paragraph(text) => self.inline(text, self.md.size, Break::Block).into_any_element(),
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
                    .child(self.inline(text, size, Break::Block))
                    .into_any_element()
            }
            Block::Code { lang: Some(lang), code, .. } if lang.eq_ignore_ascii_case("mermaid") => {
                crate::render::mermaid::render(code, t, cx)
            }
            Block::Code { lang, code, source } => self.code(lang.as_deref(), code, source.clone(), cx),
            Block::List { start, items } => {
                self.lists.set(self.lists.get() + 1);
                let list = div()
                    .flex()
                    .flex_col()
                    .gap(px(space::S4))
                    .children(items.iter().enumerate().map(|(i, item)| self.item(*start, i, item, cx)).collect::<Vec<_>>())
                    .into_any_element();
                self.lists.set(self.lists.get() - 1);
                self.lead.take();
                list
            }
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
        // Copied text keeps the marker; a list's items are lines of one block.
        let lead = match (item.task, start) {
            (Some(done), _) => format!("- [{}] ", if done { "x" } else { " " }),
            (None, Some(n)) => format!("{}. ", n + i as u64),
            (None, None) => "- ".into(),
        };
        let nested = i > 0 || self.lists.get() > 1;
        *self.lead.borrow_mut() = Some((lead, if nested { Break::Line } else { Break::Block }));
        let marker: AnyElement = match (item.task, start) {
            (Some(done), _) => check_mark(&t, MarkKind::Check, done, space::S12).mt(px(space::S4)).into_any_element(),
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

    /// A paragraph of images: each drawn, a click opens it; its alt text
    /// (a link) when it cannot be read.
    fn images(&self, text: &Inline) -> AnyElement {
        let t = self.md.theme;
        let images = text.runs.iter().filter(|r| r.image).filter_map(|r| {
            let src = r.link.clone()?;
            let alt = SharedString::from(text.text[r.range.clone()].to_string());
            let source = local_image(&src, self.md.base)?;
            let base = self.md.base.map(Path::to_path_buf);
            Some(
                div()
                    .id(self.id())
                    .cursor_pointer()
                    .on_click(move |_, window, cx| open_link(&src, base.as_deref(), window, cx))
                    .child(
                        img(source)
                            .max_w_full()
                            .max_h(px(IMAGE_MAX_H))
                            .object_fit(ObjectFit::Contain)
                            .rounded(px(t.style.small_radius))
                            .with_fallback(move || div().text_color(t.accent).underline().child(alt.clone()).into_any_element()),
                    ),
            )
        });
        div().flex().flex_wrap().gap(px(space::S8)).children(images.collect::<Vec<_>>()).into_any_element()
    }

    /// Styled text, links clickable, faded by the reveal.
    fn inline(&self, text: &Inline, size: f32, brk: Break) -> AnyElement {
        let t = self.md.theme;
        let mut styles: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        let mut links: Vec<(Range<usize>, String)> = Vec::new();
        // Paths and issues in the text, outside Markdown links.
        if self.md.base.is_some() {
            let linked = |r: &Range<usize>| text.runs.iter().any(|run| run.link.is_some() && run.range.start < r.end && r.start < run.range.end);
            let found = refs::find(&text.text, self.issues).into_iter().filter(|(r, _)| !linked(r));
            for (range, target) in found {
                styles.push((range.clone(), link_style(&t)));
                links.push((range, target));
            }
        }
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
                h.underline = link_style(&t).underline;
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
        let (shown, layout) = (SharedString::from(text.text.clone()), styled.layout().clone());
        if links.is_empty() {
            return body.child(self.piece(shown, layout, brk, styled)).into_any_element();
        }
        links.sort_by_key(|(r, _)| r.start);
        let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
        // A drag that ends on the link it started on selects; only a click opens it.
        let select = self.md.select.map(|p| p.selectable().clone());
        let base = self.md.base.map(Path::to_path_buf);
        let (hovered, issues) = (ranges.clone(), urls.clone());
        let links = InteractiveText::new(gpui::ElementId::Name(self.id()), styled)
            .on_click(ranges, move |ix, window, cx| {
                if !select.as_ref().is_some_and(|s| s.has_selection()) {
                    open_link(&urls[ix], base.as_deref(), window, cx);
                }
            })
            // An issue's card.
            .tooltip(move |at, _, cx| {
                let ix = hovered.iter().position(|r| r.contains(&at))?;
                match Target::parse(&issues[ix]) {
                    Target::Issue(n) => Some(cx.new(|cx| IssueCard::new(n, cx)).into()),
                    _ => None,
                }
            });
        body.child(self.piece(shown, layout, brk, links)).into_any_element()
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

    fn code(&self, lang: Option<&str>, code: &str, source: Range<usize>, cx: &App) -> AnyElement {
        let t = self.md.theme;
        let code = code.strip_suffix('\n').unwrap_or(code);
        let spans = lang.and_then(Language::for_name).and_then(|l| syntax::highlight(l, code));
        // Code starts after the opening fence's line.
        let fence = self.md.src.get(source.clone()).and_then(|s| s.find('\n')).map_or(0, |n| n + 1);
        let mut offset = source.start + fence;
        let lines: Vec<_> = code.split('\n').enumerate().map(|(i, line)| {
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
            let text = SharedString::from(line.to_string());
            let styled = StyledText::new(text.clone()).with_highlights(hl);
            let layout = styled.layout().clone();
            div()
                .min_h(px(self.md.size * 1.4))
                .whitespace_nowrap()
                .child(self.piece(text, layout, if i == 0 { Break::Block } else { Break::Line }, styled))
        }).collect();
        let id = self.id();
        // The copy button stays put in the corner while the code scrolls sideways.
        div()
            .relative()
            .group(id.clone())
            .child(
                div()
                    .id(ElementId::Name(id.clone()))
                    .p(px(metrics::GAP))
                    .card(&t)
                    .font_family(t.style.font_code)
                    .text_size(px(self.md.size * 0.9))
                    .text_color(t.text)
                    .overflow_x_scroll()
                    .children(lines),
            )
            .child(
                div()
                    .absolute()
                    .top(px(space::S4))
                    .right(px(space::S4))
                    .child(copy_button(&t, id, SharedString::from(code.to_string()), cx)),
            )
            .into_any_element()
    }

    fn table(&self, align: &[Align], head: &[Inline], rows: &[Vec<Inline>]) -> AnyElement {
        let t = self.md.theme;
        // Columns share the width by their longest cell, short ones kept readable.
        let widths: Vec<f32> = (0..head.len())
            .map(|i| {
                let len = |cells: &[Inline]| cells.get(i).map_or(0, |c| c.text.chars().count());
                rows.iter().map(|r| len(r)).chain([len(head)]).max().unwrap_or(0).max(12) as f32
            })
            .collect();
        // Copied as tab-separated rows.
        let row = |cells: &[Inline], header: bool| {
            div().flex().border_b_1().border_color(t.hairline).children(cells.iter().enumerate().map(|(i, cell)| {
                let brk = match (i, header) {
                    (0, true) => Break::Block,
                    (0, false) => Break::Line,
                    _ => Break::Cell,
                };
                // A block, not a flex row: its text wraps to the cell's width.
                let d = div()
                    .flex_basis(px(0.))
                    .flex_grow(widths.get(i).copied().unwrap_or(12.))
                    .min_w_0()
                    .px(px(space::S8))
                    .py(px(space::S6));
                let d = match align.get(i) {
                    Some(Align::Right) => d.text_right(),
                    Some(Align::Center) => d.text_center(),
                    _ => d,
                };
                d.when(header, |d| d.font_weight(FontWeight::SEMIBOLD)).child(self.inline(cell, self.md.size, brk))
            }).collect::<Vec<_>>())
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

// Lucide `copy` and `check` (ISC).
const COPY_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/></svg>"#;
const CHECK_ICON: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>"#;

/// How long "Copied" stays before it fades out.
const COPIED_FOR: Duration = Duration::from_millis(1200);

/// The copy button clicked last, and when: it says "Copied" for a moment.
#[derive(Default)]
struct LastCopy(Option<(SharedString, Instant)>);

impl gpui::Global for LastCopy {}

/// A button that copies `text`, shown while its `group` is hovered; once
/// clicked it says "Copied", fading in and out, whether hovered or not.
fn copy_button(t: &Theme, group: SharedString, text: SharedString, cx: &App) -> AnyElement {
    let since = cx
        .try_global::<LastCopy>()
        .and_then(|c| c.0.as_ref())
        .filter(|(id, _)| *id == group)
        .map(|(_, at)| at.elapsed())
        .filter(|e| *e < COPIED_FOR + motion::FADE_OUT);
    let id = group.clone();
    let button = icon_button(t, ElementId::Name(format!("{group}-copy").into()), if since.is_some() { CHECK_ICON } else { COPY_ICON }, t.style.icon_button_small(), false)
        .bg(t.glass_raised)
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            cx.set_global(LastCopy(Some((id.clone(), Instant::now()))));
            cx.refresh_windows();
            // Redraw when the word fades out, and when it is gone.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(COPIED_FOR).await;
                cx.refresh();
                cx.background_executor().timer(motion::FADE_OUT).await;
                cx.refresh();
            })
            .detach();
        });
    let row = div().flex().items_center().gap(px(space::S4)).text_size(px(fonts::CAPTION)).text_color(t.text_muted);
    match since {
        None => row.opacity(0.).group_hover(group, |s| s.opacity(1.)).child(button).into_any_element(),
        Some(e) => {
            let (fade, out) = if e < COPIED_FOR { (motion::FADE_IN, false) } else { (motion::FADE_OUT, true) };
            row.child(div().child("Copied").with_animation(
                ElementId::Name(format!("{group}-copied-{out}").into()),
                Animation::new(fade).with_easing(motion::standard()),
                move |d, p| d.opacity(if out { 1. - p } else { p }),
            ))
            .child(button)
            .into_any_element()
        }
    }
}

/// The tallest an image in text is drawn.
const IMAGE_MAX_H: f32 = 420.;

/// A paragraph that is images only (and the spaces between them), each one
/// `local_image` draws; else it is text, the images' alt text links.
fn only_images(text: &Inline, base: Option<&Path>) -> bool {
    let drawn = |r: &yaat_core::rendered::markdown::Run| r.image && r.link.as_deref().and_then(|l| local_image(l, base)).is_some();
    text.runs.iter().any(|r| r.image) && text.runs.iter().all(|r| drawn(r) || text.text[r.range.clone()].trim().is_empty())
}

/// The biggest image file drawn in text.
const IMAGE_MAX_BYTES: u64 = 20 * 1024 * 1024;

/// The file an image in text draws from: a local file only (an agent's or
/// an issue's text must not make Yaat fetch a URL, which could carry data
/// out), regular and not too big (not `/dev/zero`). None: its alt text is
/// a link instead.
fn local_image(src: &str, base: Option<&Path>) -> Option<PathBuf> {
    let Target::Path { path, .. } = Target::parse(src) else { return None };
    let path = base.map_or(PathBuf::from(&path), |b| b.join(&path));
    std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= IMAGE_MAX_BYTES).then_some(path)
}

fn link_style(t: &Theme) -> HighlightStyle {
    HighlightStyle {
        color: Some(t.accent),
        underline: Some(UnderlineStyle { thickness: px(1.), color: None, wavy: false }),
        ..Default::default()
    }
}

/// Opens what a link in rendered text points to: a page in the browser, an
/// issue in its tab, a file (from `base`, else the project; found by the
/// end of its path when not there) beside the agent, at its line.
pub fn open_link(link: &str, base: Option<&Path>, window: &mut Window, cx: &mut App) {
    match Target::parse(link) {
        Target::Url(url) => cx.open_url(&url),
        Target::Issue(n) => git::open(Open::Beside(crate::shell::layout::TabKind::Issue(n)), window, cx),
        Target::Path { path, line, column } => {
            let Some(root) = Git::global(cx).map(|g| g.read(cx).root().to_path_buf()) else { return };
            let files = || {
                let out = yaat_core::vcs::git::run(&root, &["ls-files", "--cached", "--others", "--exclude-standard"]);
                out.map(|o| String::from_utf8_lossy(&o).lines().map(str::to_string).collect()).unwrap_or_default()
            };
            match refs::resolve(&path, base.unwrap_or(&root), &root, files) {
                Some(path) => git::open(Open::FileAt { path, line, column }, window, cx),
                None => eprintln!("scroll: no file {path} in {}", root.display()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_files_draw_as_images() {
        let dir = std::env::temp_dir().join(format!("yaat-md-img-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"png").unwrap();
        assert_eq!(local_image("a.png", Some(&dir)), Some(dir.join("a.png")));
        // A URL could carry data out; a folder, a missing file or a device is no image.
        assert_eq!(local_image("https://example.com/x.png?leak=1", Some(&dir)), None);
        assert_eq!(local_image("missing.png", Some(&dir)), None);
        assert_eq!(local_image(".", Some(&dir)), None);
        assert_eq!(local_image("/dev/zero", None), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}

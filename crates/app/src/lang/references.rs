//! The References tab: every place a symbol is used, as a language server
//! found them, grouped by file, each with its line. A row opens its place; a
//! file's header folds its rows away.

use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{
    Context, ElementId, EventEmitter, FontWeight, HighlightStyle, ScrollEvent, SharedString, StyledText, Window, div,
    prelude::*, px,
};
use yaat_lsp::{Encoding, Location, Position};
use yaat_ui::{
    Theme,
    components::ScrollArea,
    theme::{fonts, metrics, space},
};

/// One file's references.
#[derive(Clone, Debug, PartialEq)]
pub struct FileRefs {
    pub path: PathBuf,
    /// Relative to the project root when inside it.
    pub shown: String,
    pub lines: Vec<RefLine>,
}

/// One reference: its line's text, without its indent, and the symbol in it.
#[derive(Clone, Debug, PartialEq)]
pub struct RefLine {
    pub at: Position,
    pub text: String,
    /// Bytes of `text`.
    pub mark: Range<usize>,
}

/// Sorts `locations` into files (by path) and lines (in order), reading each
/// file's text with `text_of`; a file that cannot be read shows its places
/// without text.
pub fn group(
    locations: &[Location],
    root: &Path,
    encoding: Encoding,
    mut text_of: impl FnMut(&Path) -> Option<String>,
) -> Vec<FileRefs> {
    let mut locations: Vec<&Location> = locations.iter().collect();
    locations.sort_by(|a, b| (&a.path, a.range.start).cmp(&(&b.path, b.range.start)));
    locations.dedup_by(|a, b| a.path == b.path && a.range.start == b.range.start);
    let mut out: Vec<FileRefs> = Vec::new();
    let mut text = None;
    for loc in locations {
        if out.last().is_none_or(|f| f.path != loc.path) {
            text = text_of(&loc.path);
            let shown = loc.path.strip_prefix(root).unwrap_or(&loc.path).to_string_lossy().into_owned();
            out.push(FileRefs { path: loc.path.clone(), shown, lines: Vec::new() });
        }
        let line = text.as_deref().and_then(|t| t.lines().nth(loc.range.start.line as usize)).unwrap_or("");
        let byte = |p: Position| yaat_lsp::to_offset(line, Position { line: 0, character: p.character }, encoding);
        let start = byte(loc.range.start);
        let end = if loc.range.end.line == loc.range.start.line { byte(loc.range.end) } else { line.len() };
        let indent = line.len() - line.trim_start().len();
        let text = line.trim().to_string();
        let mark = start.saturating_sub(indent).min(text.len())..end.saturating_sub(indent).min(text.len());
        out.last_mut().unwrap().lines.push(RefLine { at: loc.range.start, text, mark });
    }
    out
}

pub enum ReferencesEvent {
    Open { path: PathBuf, at: Position, encoding: Encoding },
}

pub struct ReferencesView {
    symbol: SharedString,
    files: Vec<FileRefs>,
    encoding: Encoding,
    folded: HashSet<PathBuf>,
    scroll: ScrollArea,
}

impl EventEmitter<ReferencesEvent> for ReferencesView {}

impl ReferencesView {
    pub fn new(theme: Theme) -> Self {
        Self {
            symbol: SharedString::default(),
            files: Vec::new(),
            encoding: Encoding::Utf16,
            folded: HashSet::new(),
            scroll: ScrollArea::new(theme.style.row_h),
        }
    }

    /// Shows a new search's results, from the top.
    pub fn set(&mut self, symbol: String, files: Vec<FileRefs>, encoding: Encoding, cx: &mut Context<Self>) {
        self.symbol = symbol.into();
        self.files = files;
        self.encoding = encoding;
        self.folded.clear();
        self.scroll = ScrollArea::new(cx.global::<Theme>().style.row_h);
        cx.notify();
    }

    fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.folded.remove(&path) {
            self.folded.insert(path);
        }
        cx.notify();
    }
}

impl Render for ReferencesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.scroll.tick(window, cx);
        let count: usize = self.files.iter().map(|f| f.lines.len()).sum();
        let summary = match (count, self.files.len()) {
            (0, _) => "No references".to_string(),
            (1, _) => "1 reference".to_string(),
            (n, 1) => format!("{n} references"),
            (n, f) => format!("{n} in {f} files"),
        };
        let header = div()
            .h(px(t.style.row_h))
            .px(px(metrics::GAP))
            .flex()
            .items_center()
            .gap(px(space::S8))
            .text_size(px(fonts::BODY - 1.))
            .text_color(t.text_faint)
            .when(!self.symbol.is_empty(), |d| {
                d.child(div().flex_none().font_family(t.style.font_code).text_color(t.text).child(self.symbol.clone()))
            })
            .child(div().min_w_0().truncate().child(summary));
        let row = |id: ElementId| {
            div()
                .id(id)
                .h(px(t.style.row_h))
                .mx(px(t.style.row_inset))
                .px(px(metrics::GAP - t.style.row_inset))
                .rounded(px(t.style.row_radius))
                .flex()
                .items_center()
                .gap(px(space::S8))
                .cursor_pointer()
                .hover(|d| d.bg(t.card_hover))
        };
        let mark = HighlightStyle {
            color: Some(t.text),
            font_weight: Some(FontWeight::SEMIBOLD),
            background_color: Some(t.accent_fill),
            ..Default::default()
        };
        let mut rows = Vec::new();
        let mut ix = 0u64;
        for file in &self.files {
            let folded = self.folded.contains(&file.path);
            let (dir, name) = match file.shown.rsplit_once('/') {
                Some((dir, name)) => (dir.to_string(), name.to_string()),
                None => (String::new(), file.shown.clone()),
            };
            let path = file.path.clone();
            rows.push(
                row(ElementId::NamedInteger("ref-file".into(), ix))
                    .child(
                        div()
                            .w(px(space::S10))
                            .flex_none()
                            .text_size(px(fonts::MICRO))
                            .text_color(t.text_faint)
                            .child(if folded { "▸" } else { "▾" }),
                    )
                    .child(div().flex_none().text_color(t.text).child(name))
                    .child(div().flex_1().min_w_0().truncate().text_color(t.text_faint).child(dir))
                    .child(div().flex_none().text_color(t.text_faint).child(file.lines.len().to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                    .into_any_element(),
            );
            ix += 1;
            if folded {
                continue;
            }
            for line in &file.lines {
                let (path, at, encoding) = (file.path.clone(), line.at, self.encoding);
                let text = SharedString::from(line.text.clone());
                let styled = if line.mark.is_empty() {
                    StyledText::new(text)
                } else {
                    StyledText::new(text).with_highlights([(line.mark.clone(), mark)])
                };
                rows.push(
                    row(ElementId::NamedInteger("ref-line".into(), ix))
                        .pl(px(metrics::GAP - t.style.row_inset + space::S10 + space::S8))
                        .child(
                            div()
                                .flex_none()
                                .min_w(px(space::S10 * 3.))
                                .text_color(t.text_faint)
                                .child((line.at.line + 1).to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .font_family(t.style.font_code)
                                .text_color(t.text_muted)
                                .child(styled),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ReferencesEvent::Open { path: path.clone(), at, encoding })
                        }))
                        .into_any_element(),
                );
                ix += 1;
            }
        }
        self.scroll
            .render(
                "references",
                window,
                div()
                    .py(px(t.style.row_inset))
                    .flex()
                    .flex_col()
                    .child(header)
                    .when(self.files.is_empty() && self.symbol.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(metrics::GAP))
                                .text_color(t.text_faint)
                                .child("Find References (Shift F12) on a symbol lists its uses here"),
                        )
                    })
                    .children(rows),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yaat_lsp::Range as LspRange;

    fn loc(path: &str, line: u32, start: u32, end: u32) -> Location {
        let p = |character| Position { line, character };
        Location { path: PathBuf::from(path), range: LspRange { start: p(start), end: p(end) } }
    }

    #[test]
    fn references_group_by_file_in_order_with_their_lines() {
        let a = "fn é() {}\n    let x = é();\n";
        let found = [loc("/p/b.rs", 0, 0, 1), loc("/p/a.rs", 1, 12, 13), loc("/p/a.rs", 0, 3, 4), loc("/p/a.rs", 0, 3, 4)];
        let files = group(&found, Path::new("/p"), Encoding::Utf16, |path| match path.to_str() {
            Some("/p/a.rs") => Some(a.to_string()),
            _ => None,
        });
        assert_eq!(files.iter().map(|f| f.shown.as_str()).collect::<Vec<_>>(), ["a.rs", "b.rs"]);
        let a = &files[0].lines;
        assert_eq!(a.len(), 2, "the duplicate is dropped");
        assert_eq!((a[0].text.as_str(), &a[0].text[a[0].mark.clone()]), ("fn é() {}", "é"));
        // The indent is trimmed and the mark moves with it.
        assert_eq!((a[1].text.as_str(), &a[1].text[a[1].mark.clone()]), ("let x = é();", "é"));
        // A file that cannot be read keeps its places, without text.
        assert_eq!(files[1].lines[0].text, "");
        assert!(files[1].lines[0].mark.is_empty());
    }
}

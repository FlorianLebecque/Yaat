//! The Problems tab: every problem the project's language servers report,
//! grouped by file, errors first. A row opens its place; a file's header
//! folds its rows away. It follows the servers as they report.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use gpui::{Context, ElementId, EventEmitter, ScrollEvent, Subscription, Window, div, prelude::*, px};
use yaat_lsp::{Diagnostic, Encoding, Position, Severity};
use yaat_ui::{
    Theme,
    components::ScrollArea,
    theme::{fonts, metrics, space},
};

use crate::{editor::severity_color, lang::lsp::Lsp};

/// One file's problems, worst first then in order.
#[derive(Clone, Debug, PartialEq)]
pub struct FileProblems {
    pub path: PathBuf,
    /// Relative to the project root when inside it.
    pub shown: String,
    pub encoding: Encoding,
    pub problems: Vec<Diagnostic>,
}

/// Files with errors first, then by path; in each, errors first, then by place.
pub fn group(all: Vec<(&Path, Encoding, &[Diagnostic])>, root: &Path) -> Vec<FileProblems> {
    let mut files: Vec<FileProblems> = all
        .into_iter()
        .map(|(path, encoding, problems)| {
            let mut problems = problems.to_vec();
            problems.sort_by_key(|d| (d.severity, d.range.start));
            let shown = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
            FileProblems { path: path.to_path_buf(), shown, encoding, problems }
        })
        .collect();
    files.sort_by(|a, b| (worst(a), &a.shown).cmp(&(worst(b), &b.shown)));
    files
}

/// Who found a problem, and its code: `rustc(E0433)`.
fn by(d: &Diagnostic) -> Option<String> {
    match (&d.source, &d.code) {
        (Some(s), Some(c)) => Some(format!("{s}({c})")),
        (s, c) => s.clone().or_else(|| c.clone()),
    }
}

fn worst(f: &FileProblems) -> Severity {
    f.problems.iter().map(|d| d.severity).min().unwrap_or(Severity::Hint)
}

pub enum ProblemsEvent {
    Open { path: PathBuf, at: Position, encoding: Encoding },
}

pub struct ProblemsView {
    root: PathBuf,
    folded: HashSet<PathBuf>,
    scroll: ScrollArea,
    _observe: Option<Subscription>,
}

impl EventEmitter<ProblemsEvent> for ProblemsView {}

impl ProblemsView {
    pub fn new(root: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let observe = Lsp::global(cx).map(|lsp| cx.observe(&lsp, |_, _, cx| cx.notify()));
        Self { root, folded: HashSet::new(), scroll: ScrollArea::new(theme.style.row_h), _observe: observe }
    }

    fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.folded.remove(&path) {
            self.folded.insert(path);
        }
        cx.notify();
    }
}

impl Render for ProblemsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.scroll.tick(window, cx);
        let files = match Lsp::global(cx) {
            Some(lsp) => group(lsp.read(cx).all_diagnostics(), &self.root),
            None => Vec::new(),
        };
        let (errors, warnings) = Lsp::global(cx).map_or((0, 0), |lsp| lsp.read(cx).counts());
        let count = |n: usize, one: &str| match n {
            1 => format!("1 {one}"),
            n => format!("{n} {one}s"),
        };
        let others: usize = files.iter().map(|f| f.problems.len()).sum::<usize>() - errors - warnings;
        let summary = match (errors, warnings, others) {
            (0, 0, 0) => "No problems".to_string(),
            _ => [(errors, "error"), (warnings, "warning"), (others, "note")]
                .into_iter()
                .filter(|(n, _)| *n > 0)
                .map(|(n, one)| count(n, one))
                .collect::<Vec<_>>()
                .join(", "),
        };
        let header = div()
            .h(px(t.style.row_h))
            .px(px(metrics::GAP))
            .flex()
            .items_center()
            .text_size(px(fonts::BODY - 1.))
            .text_color(t.text_faint)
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
        let mut rows = Vec::new();
        let mut ix = 0u64;
        for file in &files {
            let folded = self.folded.contains(&file.path);
            let (dir, name) = match file.shown.rsplit_once('/') {
                Some((dir, name)) => (dir.to_string(), name.to_string()),
                None => (String::new(), file.shown.clone()),
            };
            let path = file.path.clone();
            rows.push(
                row(ElementId::NamedInteger("problem-file".into(), ix))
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
                    .child(div().flex_none().text_color(t.text_faint).child(file.problems.len().to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                    .into_any_element(),
            );
            ix += 1;
            if folded {
                continue;
            }
            for d in &file.problems {
                let (path, at, encoding) = (file.path.clone(), d.range.start, file.encoding);
                // The first line: the rest is in the hover card.
                let message = d.message.lines().next().unwrap_or_default().to_string();
                rows.push(
                    row(ElementId::NamedInteger("problem".into(), ix))
                        .pl(px(metrics::GAP - t.style.row_inset + space::S10 + space::S8))
                        .child(div().flex_none().size(px(metrics::DOT)).rounded_full().bg(severity_color(&t, d.severity)))
                        .child(div().flex_1().min_w_0().truncate().text_color(t.text_muted).child(message))
                        .children(by(d).map(|s| div().flex_none().text_color(t.text_faint).child(s)))
                        .child(
                            div()
                                .flex_none()
                                .text_color(t.text_faint)
                                .child(format!("{}:{}", at.line + 1, at.character + 1)),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(ProblemsEvent::Open { path: path.clone(), at, encoding })
                        }))
                        .into_any_element(),
                );
                ix += 1;
            }
        }
        self.scroll
            .render("problems", window, div().py(px(t.style.row_inset)).flex().flex_col().child(header).children(rows))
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
    use yaat_lsp::Range;

    fn problem(severity: Severity, line: u32) -> Diagnostic {
        let p = Position { line, character: 0 };
        Diagnostic { range: Range { start: p, end: p }, severity, message: format!("{severity:?} {line}"), source: None, code: None, href: None, raw: serde_json::Value::Null }
    }

    #[test]
    fn files_with_errors_come_first_and_errors_lead_each_file() {
        let a = [problem(Severity::Warning, 1)];
        let b = [problem(Severity::Warning, 0), problem(Severity::Error, 9), problem(Severity::Error, 2)];
        let all = vec![(Path::new("/p/a.rs"), Encoding::Utf8, &a[..]), (Path::new("/p/src/b.rs"), Encoding::Utf8, &b[..])];
        let files = group(all, Path::new("/p"));
        assert_eq!(files.iter().map(|f| f.shown.as_str()).collect::<Vec<_>>(), ["src/b.rs", "a.rs"]);
        let lines: Vec<(Severity, u32)> = files[0].problems.iter().map(|d| (d.severity, d.range.start.line)).collect();
        assert_eq!(lines, [(Severity::Error, 2), (Severity::Error, 9), (Severity::Warning, 0)]);
    }
}

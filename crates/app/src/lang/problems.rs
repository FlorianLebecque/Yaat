//! The Problems tab: every problem the project's language servers report,
//! grouped by file, errors first. A row opens its place; a file's header
//! folds its rows away. It follows the servers as they report.

use std::path::{Path, PathBuf};

use gpui::{Context, ElementId, EventEmitter, ScrollEvent, Subscription, Window, div, prelude::*, px};
use yaat_lsp::{Diagnostic, Encoding, Position, Severity};
use yaat_ui::{
    Theme,
    components::{FileGroups, ScrollArea, line, list_summary},
    theme::{fonts, metrics},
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
    groups: FileGroups,
    scroll: ScrollArea,
    _observe: Option<Subscription>,
}

impl EventEmitter<ProblemsEvent> for ProblemsView {}
impl crate::shell::tab::Tab for ProblemsView {}

impl ProblemsView {
    pub fn new(root: PathBuf, theme: Theme, cx: &mut Context<Self>) -> Self {
        let observe = Lsp::global(cx).map(|lsp| cx.observe(&lsp, |_, _, cx| cx.notify()));
        Self { root, groups: FileGroups::default(), scroll: ScrollArea::new(theme.style.row_h), _observe: observe }
    }

    fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.groups.toggle(&path, cx);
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
        let header = list_summary(&t).child(line(summary));
        let mut rows = Vec::new();
        let mut ix = 0u64;
        for file in &files {
            let path = file.path.clone();
            rows.push(
                self.groups
                    .header(&t, ElementId::NamedInteger("problem-file".into(), ix), &file.path, &file.shown, file.problems.len())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(path.clone(), cx)))
                    .into_any_element(),
            );
            ix += 1;
            if !self.groups.is_open(&file.path) {
                continue;
            }
            for d in &file.problems {
                let (path, at, encoding) = (file.path.clone(), d.range.start, file.encoding);
                // The first line: the rest is in the hover card.
                let message = d.message.lines().next().unwrap_or_default().to_string();
                rows.push(
                    self.groups
                        .row(&t, ElementId::NamedInteger("problem".into(), ix), &file.path)
                        .child(div().flex_none().size(px(metrics::DOT)).rounded_full().bg(severity_color(&t, d.severity)))
                        .child(line(message).flex_1().text_color(t.text_muted))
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
        if self.groups.running() {
            window.request_animation_frame();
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

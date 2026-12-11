//! The transcript: each entry (prompts, replies, runs of steps, subagent
//! cards, edits, permission and question cards) and what runs now.

use yaat_ui::tracked::{label_text};
use gpui::{AnyElement, Context, ElementId, FontWeight, SharedString, div, prelude::*, px};
use yaat_agent::claude::ask;
use yaat_core::rendered::text_select::Break;
use yaat_ui::{
    components::{ButtonKind, ButtonSize, ChipTone, Surfaces, button, button_base, chip, disabled_button, line},
    motion::Enter,
    theme::{fonts, metrics, space},
};

use super::{
    AgentView, EntryKind, PermState, ToolState,
    events::REMEMBER,
    graph_modal::Modal,
    images,
    questions::{CHOICE_MARK, Choice, OtherField, SUBMIT_KEY, choice_row},
};
use crate::{
    render::markdown::{self, Markdown},
    render::text_select::Pieces,
    shell::registry,
};

impl AgentView {
    /// A run of tool calls between replies, as one quiet line: what runs now,
    /// or how many steps ran. Clicking it lists them. The replies are the
    /// conversation; the steps are how the agent got there.
    /// Shown in full, each step's name, summary and output are selectable `pieces`.
    fn render_steps(&self, steps: &[usize], pieces: Option<&Pieces>, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let id = self.entries[steps[0]].id;
        let open = self.expanded.contains(&id);
        let tools: Vec<_> = steps
            .iter()
            .filter_map(|&ix| match &self.entries[ix].kind {
                EntryKind::Tool { name, summary, state, output, .. } => Some((name, summary, *state, output)),
                _ => None,
            })
            .collect();
        let dot = |state: ToolState| {
            div().flex_none().size(px(metrics::DOT)).rounded_full().bg(match state {
                ToolState::Running => t.accent,
                ToolState::Done => t.text_faint,
                ToolState::Failed => t.warning,
            })
        };
        // What the steps returned to see (screenshots, images read) shows whether or not they are.
        let returned: Vec<_> = steps
            .iter()
            .flat_map(|&ix| match &self.entries[ix].kind {
                EntryKind::Tool { images, .. } => images.clone(),
                _ => Vec::new(),
            })
            .collect();
        let running = tools.iter().rev().find(|x| x.2 == ToolState::Running);
        let failed = tools.iter().any(|x| x.2 == ToolState::Failed);
        let (state, label, detail): (ToolState, String, String) = match running {
            Some((name, summary, ..)) => (ToolState::Running, name.to_string(), summary.to_string()),
            None => {
                let mut names: Vec<&str> = Vec::new();
                for (name, ..) in &tools {
                    if !names.contains(&name.as_ref()) {
                        names.push(name);
                    }
                }
                let n = tools.len();
                let state = if failed { ToolState::Failed } else { ToolState::Done };
                (state, format!("{n} step{}", if n == 1 { "" } else { "s" }), names.join(", "))
            }
        };
        // `pieces`: the row's text selects (the steps shown in full; the run's own row is a button).
        let row = |state, name: String, summary: String, pieces: Option<&Pieces>| {
            div()
                .flex()
                .items_center()
                .gap(px(space::S6))
                .min_w_0()
                .child(dot(state))
                .child(div().flex_none().text_color(t.text_muted).child(selectable_text(pieces, name, Break::Block)))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(t.style.font_code)
                        .text_color(t.text_faint)
                        .child(selectable_text(pieces, summary, Break::Cell)),
                )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(space::S4))
            .text_size(px(fonts::SECONDARY))
            .child(
                row(state, label, detail, None)
                    .id(ElementId::NamedInteger("steps".into(), id))
                    .px(px(space::S6))
                    .py(px(space::S4))
                    .mx(px(-space::S6))
                    .rounded(px(t.style.inner_radius()))
                    .cursor_pointer()
                    .hover(|d| d.bg(t.card_hover))
                    .child(div().flex_1())
                    .child(div().flex_none().text_color(t.text_faint).child(if open { "Hide" } else { "Show" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.expanded.remove(&id) {
                            this.expanded.insert(id);
                        }
                        this.measure = true;
                        cx.notify();
                    })),
            )
            .when(open, |d| {
                d.child(div().flex().flex_col().gap(px(space::S4)).pl(px(metrics::DOT + space::S6)).children(tools.iter().enumerate().map(|(i, (name, summary, state, output))| {
                    // A file's step opens it (a drag across it selects instead).
                    let file = matches!(name.as_ref(), "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | REMEMBER);
                    let (link, root, select) = (summary.to_string(), self.root.clone(), pieces.map(|p| p.selectable().clone()));
                    // A memory by its name: its path is long and alike for all.
                    let summary = match name.as_ref() {
                        REMEMBER => std::path::Path::new(summary.as_ref()).file_stem().map_or(summary.to_string(), |s| s.to_string_lossy().into_owned()),
                        _ => summary.to_string(),
                    };
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(row(*state, name.to_string(), summary, pieces).id(ElementId::NamedInteger(format!("step-{i}").into(), id)).when(file, |r| {
                            r.cursor_pointer()
                                .hover(|d| d.text_color(t.accent))
                                .on_click(move |_, window, cx| {
                                    if !select.as_ref().is_some_and(|s| s.has_selection()) {
                                        markdown::open_link(&link, Some(&root), window, cx);
                                    }
                                })
                        }))
                        .when_some((*output).clone(), |d, out| {
                            d.child(
                                div()
                                    .pl(px(metrics::DOT + space::S6))
                                    .truncate()
                                    .font_family(t.style.font_code)
                                    .text_color(t.text_faint)
                                    .child(selectable_text(pieces, out, Break::Line)),
                            )
                        })
                })))
            })
            .when(!returned.is_empty(), |d| {
                d.child(div().pl(px(metrics::DOT + space::S6)).child(images::thumbnails(&returned, "returned", id, &t)))
            })
            .into_any_element()
    }

    /// The entries `shown` (indices, in order); consecutive tool calls draw as one
    /// run of steps. A subagent's call is its own card (its steps live in its transcript).
    /// `selectable`: the tab's own transcript, whose text selects.
    pub(super) fn render_transcript(&self, shown: Vec<usize>, selectable: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let step = |ix: usize| matches!(self.entries[ix].kind, EntryKind::Tool { .. }) && self.subagent_at(ix).is_none();
        let mut out = Vec::new();
        let mut i = 0;
        while i < shown.len() {
            let mut end = i + 1;
            if step(shown[i]) {
                while end < shown.len() && step(shown[end]) {
                    end += 1;
                }
            }
            out.push(self.render_entry(shown[i], &shown[i..end], selectable, cx));
            i = end;
        }
        out
    }

    /// One entry; a tool call stands for its run of `steps` (entry indices).
    fn render_entry(&self, ix: usize, steps: &[usize], selectable: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let e = &self.entries[ix];
        let pieces = selectable.then(|| self.select.group(e.id));
        let body: AnyElement = match &e.kind {
            EntryKind::User(text, files, shown) => div()
                .ml(px(space::S24 + space::S8))
                .p(px(metrics::GAP))
                .flex()
                .flex_col()
                .gap(px(space::S6))
                .rounded(px(t.style.row_radius))
                .bg(t.card)
                .text_color(t.text)
                .when(!shown.is_empty(), |d| d.child(images::thumbnails(shown, "sent", e.id, &t)))
                .when(!files.is_empty(), |d| d.child(self.render_files(files.iter().cloned(), None, cx)))
                .when(!text.is_empty(), |d| d.child(selectable_text(pieces.as_ref(), text.clone(), Break::Block)))
                .into_any_element(),
            // Laid out whole, unrevealed text hidden: lines don't reflow as words surface.
            EntryKind::Assistant { text, doc, reveal } => markdown::render(
                &Markdown {
                    src: text,
                    doc,
                    theme: t,
                    size: fonts::BODY,
                    reveal: Some(*reveal),
                    id: format!("reply-{}", e.id).into(),
                    select: pieces.as_ref(),
                    base: Some(&self.root),
                },
                cx,
            ),
            EntryKind::Notice(text) => div()
                .text_size(px(fonts::SECONDARY))
                .text_color(t.text_faint)
                .child(selectable_text(pieces.as_ref(), text.clone(), Break::Block))
                .into_any_element(),
            // A subagent's call: one card for all its work, which lives in its transcript.
            EntryKind::Tool { .. } if let Some(ti) = self.subagent_at(ix) => {
                let node = self.task_node(&self.tasks[ti]);
                let dot = node.state.color(t);
                let at = self.node_of(ti);
                div()
                    .id(ElementId::NamedInteger("subagent-card".into(), e.id))
                    .flex()
                    .flex_col()
                    .gap(px(space::S4))
                    .px(px(space::S10))
                    .py(px(space::S8))
                    .clickable_card(&t)
                    .text_size(px(fonts::SECONDARY))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_modal(Modal::Graph, at, window, cx)))
                    // In the graph's pages, its own page grows out of it.
                    .relative()
                    .children(
                        at.zip(self.drill.as_ref().filter(|_| self.modal == Some(Modal::Graph)))
                            .map(|(node, drill)| drill.card(node)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space::S6))
                            .child(div().flex_none().size(px(metrics::DOT)).rounded_full().bg(dot))
                            .child(line(node.kind).text_color(t.text_faint))
                            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(t.text).child(node.title))
                            .child(div().flex_1())
                            .children(node.stats.map(|s| div().flex_none().text_color(t.text_faint).child(s)))
                            .child(div().flex_none().text_color(t.text_muted).child("Open")),
                    )
                    .children(node.detail.map(|d| {
                        let first = d.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
                        div().pl(px(metrics::DOT + space::S6)).truncate().text_color(t.text_muted).child(first)
                    }))
                    .into_any_element()
            }
            EntryKind::Tool { .. } => self.render_steps(steps, pieces.as_ref(), cx),
            EntryKind::Edit { path, added, removed } => div()
                .flex()
                .items_center()
                .gap(px(space::S8))
                .px(px(space::S8))
                .py(px(space::S6))
                .rounded(px(t.style.row_radius))
                .bg(t.accent_fill)
                .text_size(px(fonts::SECONDARY))
                .child(div().text_color(t.text).font_weight(FontWeight::MEDIUM).child("Edited"))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(t.style.font_code)
                        .text_color(t.text_muted)
                        .child(selectable_text(pieces.as_ref(), path.clone(), Break::Block)),
                )
                .child(div().flex_1())
                .child(div().text_color(t.text_muted).child(format!("+{added} −{removed}")))
                .into_any_element(),
            EntryKind::Questions { questions, others, cursor, focus, state, .. } => {
                let pending = *state == PermState::Pending;
                let complete = questions.iter().all(|q| q.answer().is_some());
                // The keys work, and the cursor shows, while the card has the focus.
                let keyed = pending && self.asking == Some(ix);
                let status = match state {
                    PermState::Pending => None,
                    PermState::Denied => Some("Declined"),
                    PermState::Withdrawn => Some("Withdrawn"),
                    _ => Some("Answered"),
                };
                div()
                    .key_context("AgentQuestions")
                    .track_focus(focus)
                    .flex()
                    .flex_col()
                    .gap(px(space::S16))
                    .p(px(metrics::GAP + space::S2))
                    .min_w_0()
                    .card_waiting(&t, pending)
                    // The keys answer it: its edge says so.
                    .when(keyed, |d| d.border_color(t.accent))
                    .text_size(px(fonts::SECONDARY))
                    // One block per question: its chip, the question, then its options as rows.
                    .children(questions.iter().zip(others).enumerate().map(|(qi, (q, other))| {
                        let title = div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(px(space::S6))
                            .when(!q.header.is_empty(), |d| {
                                d.child(
                                    chip(&t, ChipTone::Neutral)
                                        .text_size(px(fonts::CAPTION))
                                        .font_family(t.style.font_label)
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text_muted)
                                        .child(label_text(&t, &q.header)),
                                )
                            })
                            .child(
                                div()
                                    .w_full()
                                    .text_size(px(fonts::BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .child(q.question.clone()),
                            );
                        if !pending {
                            let answer = q.answer().unwrap_or_else(|| "–".into());
                            return div().flex().flex_col().gap(px(space::S4)).child(title).child(div().w_full().text_color(t.text_muted).child(answer));
                        }
                        // The options, then "Other"; with the keys, each numbered.
                        let rows = (0..q.rows()).map(|row| {
                            let (label, description, picked) = match q.options.get(row) {
                                Some((label, description)) => {
                                    let description = (!description.is_empty() && description != label).then(|| description.clone().into());
                                    (label.clone().into(), description, q.picked[row])
                                }
                                None => ("Other".into(), Some("Your own answer".into()), q.other.is_some()),
                            };
                            let at = ask::Cursor { question: qi, row };
                            let state = Choice { multi: q.multi, picked, cursor: keyed && *cursor == at, number: (keyed && row < 5).then_some(row + 1) };
                            let focus = focus.clone();
                            choice_row(&t, format!("q-{}-{qi}-{row}", e.id), state, label, description).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    window.focus(&focus, cx);
                                    this.select(ix, at, window, cx);
                                },
                            ))
                        });
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(space::S10))
                            .child(title)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(space::S4))
                                    .children(rows)
                                    // The free answer, under "Other" and in line with the labels.
                                    .when_some(other.as_ref(), |d, OtherField { editor, .. }| {
                                        d.child(
                                            div()
                                                .ml(px(space::S10 + CHOICE_MARK + space::S10))
                                                .px(px(metrics::GAP))
                                                .rounded(px(t.style.inner_radius()))
                                                .bg(t.card)
                                                .border(px(t.style.border_width))
                                                .border_color(t.accent_fill_strong)
                                                .child(editor.clone()),
                                        )
                                    }),
                            )
                    }))
                    .when_some(status, |d, s| d.child(div().text_color(t.text_faint).child(s)))
                    .when(pending, |d| {
                        let answered = questions.iter().filter(|q| q.answer().is_some()).count();
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(px(space::S6))
                                // Disabled until every question has an answer.
                                .child(
                                    {
                                        let id = ElementId::NamedInteger("q-submit".into(), e.id);
                                        if complete {
                                            button_base(&t, id, ButtonKind::Primary, ButtonSize::Medium)
                                                .on_click(cx.listener(move |this, _, _, cx| this.send_answers(ix, cx)))
                                        } else {
                                            disabled_button(&t, id, ButtonSize::Medium)
                                        }
                                    }
                                    .child(div().font_family(t.style.font_label).child(label_text(&t, "Submit")))
                                    .child(div().text_color(t.text_faint).child(registry::pretty_keys(SUBMIT_KEY))),
                                )
                                .child(
                                    button(&t, ElementId::NamedInteger("q-decline".into(), e.id), ButtonKind::Filled, ButtonSize::Medium, "Decline")
                                        .on_click(cx.listener(move |this, _, _, cx| this.decline_questions(ix, cx))),
                                )
                                .when(!complete, |d| {
                                    d.child(
                                        div()
                                            .px(px(space::S6))
                                            .text_size(px(fonts::CAPTION))
                                            .text_color(t.text_faint)
                                            .child(format!("{answered} of {} answered", questions.len())),
                                    )
                                }),
                        )
                    })
                    .into_any_element()
            }
            EntryKind::Permission { request_id, tool, summary, always, state } => {
                let pending = *state == PermState::Pending;
                // `key`: its binding in AgentModule, shown as a hint.
                let button = |id: &'static str, label: &'static str, key: &str, primary: bool, answer: PermState| {
                    let request_id = request_id.clone();
                    let kind = if primary { ButtonKind::Primary } else { ButtonKind::Filled };
                    button_base(&t, ElementId::NamedInteger(id.into(), e.id), kind, ButtonSize::Medium)
                        .child(div().font_family(t.style.font_label).child(label_text(&t, label)))
                        .child(div().text_color(t.text_faint).child(registry::pretty_keys(key)))
                        .on_click(cx.listener(move |this, _, _, cx| this.answer(request_id.clone(), answer, cx)))
                };
                let status = match state {
                    PermState::Pending => None,
                    PermState::Allowed => Some("Allowed"),
                    PermState::AlwaysAllowed => Some("Always allowed"),
                    PermState::Denied => Some("Denied"),
                    PermState::Withdrawn => Some("Withdrawn"),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::S8))
                    .p(px(metrics::GAP))
                    .card_waiting(&t, pending)
                    .text_size(px(fonts::SECONDARY))
                    .child(
                        div()
                            .flex()
                            .gap(px(space::S6))
                            .child(line(format!("Allow {tool}?")).text_color(t.text).font_weight(FontWeight::MEDIUM))
                            .when_some(status, |d, s| d.child(div().flex_1()).child(div().flex_none().text_color(t.text_faint).child(s))),
                    )
                    .child(
                        div()
                            .font_family(t.style.font_code)
                            .text_color(t.text_muted)
                            .child(selectable_text(pieces.as_ref(), summary.clone(), Break::Block)),
                    )
                    .when(pending, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(space::S6))
                                .child(button("allow", "Allow", "alt-y", true, PermState::Allowed))
                                .when(!always.is_empty(), |d| d.child(button("always", "Always", "alt-a", false, PermState::AlwaysAllowed)))
                                .child(button("deny", "Deny", "alt-n", false, PermState::Denied))
                                // What "Always" saves.
                                .when(!always.is_empty(), |d| {
                                    d.child(div().min_w_0().truncate().font_family(t.style.font_code).text_color(t.text_faint).child(always.clone()))
                                }),
                        )
                    })
                    .into_any_element()
            }
        };
        div()
            .when(e.parent.is_some(), |d| d.ml(px(space::S10)).pl(px(space::S10)).border_l_1().border_color(t.hairline))
            .child(body)
            .rise_in(ElementId::NamedInteger("entry-in".into(), e.id), space::S4)
            .into_any_element()
    }

    /// While a turn runs: what the agent is doing and for how long, under the last entry.
    pub(super) fn render_activity(&self) -> Option<impl IntoElement> {
        if !self.busy {
            return None;
        }
        let t = self.theme;
        let waiting = self.entries.iter().any(|e| matches!(e.kind, EntryKind::Permission { state: PermState::Pending, .. }));
        let label = if waiting { "Waiting for you".into() } else { self.activity.clone() };
        let secs = self.busy_since.map_or(0, |s| s.elapsed().as_secs());
        let elapsed = if secs < 60 { format!("{secs}s") } else { format!("{}m {:02}s", secs / 60, secs % 60) };
        const DOT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 6 6"><circle cx="3" cy="3" r="3"/></svg>"#;
        let dot = gpui::svg().data(DOT).flex_none().size(px(metrics::DOT)).text_color(if waiting { t.warning } else { t.accent });
        // Working breathes; waiting on the user holds still. The breath runs in the
        // GPU scene (drawn once, then only moved): no view re-renders for it.
        let dot = if waiting {
            dot
        } else {
            dot.with_timed_transformation(
                gpui::TimedTransformation::new(std::time::Duration::from_millis(1400))
                    .from(gpui::Transformation::alpha(0.3))
                    .to(gpui::Transformation::alpha(1.))
                    .with_alpha_easing(gpui::Easing::EaseInOut)
                    .alternate()
                    .with_max_fps(30.),
            )
        };
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(space::S6))
                .text_size(px(fonts::SECONDARY))
                .child(dot)
                .child(line(label).text_color(t.text_muted))
                .child(div().flex_none().text_color(t.text_faint).child(elapsed)),
        )
    }
}

/// `text` as a selectable piece when the transcript selects, else as it is.
fn selectable_text(pieces: Option<&Pieces>, text: impl Into<SharedString>, brk: Break) -> AnyElement {
    match pieces {
        Some(p) => p.text(text, brk),
        None => text.into().into_any_element(),
    }
}

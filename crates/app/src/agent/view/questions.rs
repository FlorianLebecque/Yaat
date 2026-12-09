//! Answering permission requests and Claude's AskUserQuestion cards: their
//! keys, choices and "Other" fields, and the answers sent back.

use gpui::{Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};
use yaat_agent::{PermissionDecision, claude::ask};
use yaat_ui::{
    Theme,
    components::{MarkKind, check_mark},
    theme::{fonts, space},
};

use super::{AgentView, EntryKind, PermState};
use crate::editor::{Editor, EditorEvent};

/// A choice's label line height: its mark is centred on the first line.
const CHOICE_LINE: f32 = 20.;
/// A choice's radio mark or checkbox.
pub(super) const CHOICE_MARK: f32 = 14.;
/// Sends a question card's answers, from anywhere in it (an Other field too).
pub(super) const SUBMIT_KEY: &str = "ctrl-enter";

/// How a choice row shows.
pub(super) struct Choice {
    /// A checkbox, not a radio mark.
    pub(super) multi: bool,
    pub(super) picked: bool,
    /// The keyboard is on it.
    pub(super) cursor: bool,
    /// The number key that picks it, while the card has the keys.
    pub(super) number: Option<usize>,
}

/// One of a question's choices as a row: a radio mark (or a checkbox for a
/// multiple choice), the label, and its description underneath, both wrapping.
pub(super) fn choice_row(t: &Theme, id: String, choice: Choice, label: SharedString, description: Option<SharedString>) -> gpui::Stateful<gpui::Div> {
    let Choice { multi, picked, cursor, number } = choice;
    let mark = check_mark(t, if multi { MarkKind::Check } else { MarkKind::Radio }, picked, CHOICE_MARK);
    div()
        .id(SharedString::from(id))
        .flex()
        .items_start()
        .gap(px(space::S10))
        .px(px(space::S10))
        .py(px(space::S6))
        .rounded(px(t.style.inner_radius()))
        .border(px(t.style.border_width))
        .border_color(if picked { t.accent } else if cursor { t.text_faint } else { t.hairline })
        .bg(match (picked, cursor) {
            (true, true) => t.accent_fill_strong,
            (true, false) => t.accent_fill,
            (false, true) => t.card_hover,
            (false, false) => t.card,
        })
        .cursor_pointer()
        .when(!picked, |d| d.hover(|d| d.bg(t.card_hover)))
        .child(div().flex_none().h(px(CHOICE_LINE)).flex().items_center().child(mark))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().w_full().line_height(px(CHOICE_LINE)).text_color(t.text).child(label))
                .children(description.map(|d| div().w_full().text_size(px(fonts::CAPTION)).text_color(t.text_muted).child(d))),
        )
        .children(number.map(|n| {
            div().flex_none().line_height(px(CHOICE_LINE)).text_size(px(fonts::CAPTION)).text_color(t.text_faint).child(n.to_string())
        }))
}

/// What a key does in a focused AskUserQuestion card.
#[derive(Clone, Copy)]
pub(super) enum QuestionKey {
    /// Up or down a row, on through the questions.
    Step(isize),
    /// Tab: the next question (`true`: the previous one).
    Question(bool),
    /// Space or Enter: the row under the cursor.
    Select,
    /// A number: that row of the current question.
    Row(usize),
    /// Escape: back to the prompt.
    Leave,
}

/// A question's free-text answer: its field, whose text is copied into the
/// question as it changes, and its subscriptions.
pub(super) struct OtherField {
    pub(super) editor: Entity<Editor>,
    _subs: [Subscription; 2],
}

impl AgentView {
    /// `answer` is `Allowed`, `AlwaysAllowed` or `Denied`.
    pub(super) fn answer(&mut self, request_id: String, answer: PermState, cx: &mut Context<Self>) {
        let Some(session) = &self.session else { return };
        let decision = match answer {
            PermState::Denied => PermissionDecision::Deny { message: "The user declined this in Yaat.".into() },
            a => PermissionDecision::Allow { updated_input: None, always: a == PermState::AlwaysAllowed },
        };
        if session.respond_permission(&request_id, decision).is_ok()
            && let Some(&ix) = self.permissions.get(&request_id)
            && let EntryKind::Permission { state, .. } = &mut self.entries[ix].kind
        {
            *state = answer;
        }
        cx.notify();
    }

    /// A key in a focused AskUserQuestion card.
    pub(super) fn question_key(&mut self, ix: usize, key: QuestionKey, window: &mut Window, cx: &mut Context<Self>) {
        let EntryKind::Questions { questions, cursor, state: PermState::Pending, .. } = &mut self.entries[ix].kind else { return };
        let at = *cursor;
        match key {
            QuestionKey::Step(delta) => *cursor = at.step(questions, delta),
            QuestionKey::Question(back) => *cursor = at.next_question(questions, back),
            QuestionKey::Select => self.select(ix, at, window, cx),
            QuestionKey::Row(row) => self.select(ix, ask::Cursor { row, ..at }, window, cx),
            QuestionKey::Leave => window.focus(&self.prompt.read(cx).focus_handle(), cx),
        }
        cx.notify();
    }

    /// A pending AskUserQuestion: its questions and their "Other" fields.
    fn questions_mut(&mut self, ix: usize) -> Option<(&mut Vec<ask::Question>, &mut Vec<Option<OtherField>>)> {
        match &mut self.entries[ix].kind {
            EntryKind::Questions { questions, others, state: PermState::Pending, .. } => Some((questions, others)),
            _ => None,
        }
    }

    /// Selects a question's row (see `ask::Question::select`) and puts the cursor
    /// there. "Other" opens a text field for a free answer, focused.
    pub(super) fn select(&mut self, ix: usize, at: ask::Cursor, window: &mut Window, cx: &mut Context<Self>) {
        let theme = self.theme;
        let EntryKind::Questions { questions, others, cursor, state: PermState::Pending, .. } = &mut self.entries[ix].kind else { return };
        let Some(question) = questions.get_mut(at.question) else { return };
        if at.row >= question.rows() {
            return;
        }
        *cursor = at;
        let q = at.question;
        if !question.select(at.row) {
            if question.other.is_none() {
                others[q] = None;
            }
            cx.notify();
            return;
        }
        // TODO(#40): a single-line field, once the editor has that mode.
        let editor = cx.new(|cx| Editor::new_prompt(theme, cx).with_placeholder("Type your answer"));
        // Enter sends, Escape goes back to the choices.
        let submit = cx.subscribe_in(&editor, window, move |this, _, event, window, cx| match event {
            EditorEvent::Submit => this.send_answers(ix, cx),
            EditorEvent::Cancel => {
                if let EntryKind::Questions { focus, .. } = &this.entries[ix].kind {
                    window.focus(focus, cx);
                }
            }
            _ => {}
        });
        // The text goes into the question as it is typed, so the card knows when it is complete.
        let typed = cx.observe(&editor, move |this, editor, cx| {
            let text = editor.read(cx).text(cx);
            if let Some(other) = this.questions_mut(ix).and_then(|(qs, _)| qs.get_mut(q)).and_then(|q| q.other.as_mut())
                && *other != text
            {
                *other = text;
                cx.notify();
            }
        });
        window.focus(&editor.read(cx).focus_handle(), cx);
        if let Some((_, others)) = self.questions_mut(ix) {
            others[q] = Some(OtherField { editor, _subs: [submit, typed] });
        }
        cx.notify();
    }

    /// Sends the answers once every question has one.
    pub(super) fn send_answers(&mut self, ix: usize, cx: &mut Context<Self>) {
        let EntryKind::Questions { request_id, input, questions, state: PermState::Pending, .. } = &self.entries[ix].kind else { return };
        let Some(input) = ask::answered(input, questions) else { return };
        let request_id = request_id.clone();
        let Some(session) = &self.session else { return };
        if session.respond_permission(&request_id, PermissionDecision::Allow { updated_input: Some(input), always: false }).is_ok()
            && let EntryKind::Questions { state, .. } = &mut self.entries[ix].kind
        {
            *state = PermState::Allowed;
        }
        cx.notify();
    }

    pub(super) fn decline_questions(&mut self, ix: usize, cx: &mut Context<Self>) {
        let EntryKind::Questions { request_id, state: PermState::Pending, .. } = &self.entries[ix].kind else { return };
        let request_id = request_id.clone();
        let Some(session) = &self.session else { return };
        let decision = PermissionDecision::Deny { message: "The user declined to answer.".into() };
        if session.respond_permission(&request_id, decision).is_ok()
            && let EntryKind::Questions { state, .. } = &mut self.entries[ix].kind
        {
            *state = PermState::Denied;
        }
        cx.notify();
    }

    /// Answers the waiting request when it is the only one: with several (subagents
    /// asking at once) a key could answer one scrolled out of sight, so they take
    /// a click. "Always" falls back to a plain allow when the request offers no rule.
    pub(super) fn answer_only(&mut self, answer: PermState, cx: &mut Context<Self>) {
        let mut pending = self.entries.iter().filter_map(|e| match &e.kind {
            EntryKind::Permission { request_id, always, state: PermState::Pending, .. } => {
                Some((request_id.clone(), always.is_empty()))
            }
            _ => None,
        });
        if let (Some((request_id, no_rule)), None) = (pending.next(), pending.next()) {
            let answer = if answer == PermState::AlwaysAllowed && no_rule { PermState::Allowed } else { answer };
            self.answer(request_id, answer, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn question_keys_leave_text_fields_alone() {
        use gpui::{KeyBindingContextPredicate, KeyContext};
        let p = KeyBindingContextPredicate::parse("AgentQuestions && !TextEdit").unwrap();
        let cx = |s: &str| KeyContext::parse(s).unwrap();
        assert!(p.depth_of(&[cx("Agent"), cx("AgentQuestions")]).is_some());
        assert!(p.depth_of(&[cx("Agent"), cx("AgentQuestions"), cx("TextEdit")]).is_none(), "an Other field");
    }
}

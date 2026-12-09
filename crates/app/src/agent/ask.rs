//! Claude's AskUserQuestion, GPUI-free: its questions, what the user picked,
//! and the answers sent back. The agent tab draws it and owns the "Other" fields;
//! their text is copied in here as it changes.

use serde_json::Value;

pub struct Question {
    pub question: String,
    /// A short chip (12 characters at most).
    pub header: String,
    pub multi: bool,
    /// Label and description.
    pub options: Vec<(String, String)>,
    pub picked: Vec<bool>,
    /// The free-text answer: `Some` while "Other" is picked.
    pub other: Option<String>,
}

impl Question {
    pub fn parse(q: &Value) -> Self {
        let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let options: Vec<_> = q["options"].as_array().into_iter().flatten().map(|o| (s(&o["label"]), s(&o["description"]))).collect();
        Self {
            question: s(&q["question"]),
            header: s(&q["header"]),
            multi: q["multiSelect"].as_bool().unwrap_or(false),
            picked: vec![false; options.len()],
            options,
            other: None,
        }
    }

    /// Its rows: the options, then "Other".
    pub fn rows(&self) -> usize {
        self.options.len() + 1
    }

    /// Selects a row: picks the option, or picks or drops "Other". True when
    /// "Other" was just picked (its field wants the focus).
    pub fn select(&mut self, row: usize) -> bool {
        if row == self.options.len() {
            return self.toggle_other();
        }
        self.pick(row);
        false
    }

    /// Picks an option: the only one for a single choice, toggled for a multi.
    pub fn pick(&mut self, opt: usize) {
        if opt >= self.options.len() {
            return;
        }
        if self.multi {
            self.picked[opt] = !self.picked[opt];
        } else {
            self.picked.iter_mut().enumerate().for_each(|(i, p)| *p = i == opt);
            self.other = None;
        }
    }

    /// Picks or drops "Other"; a single choice drops the options. True when picked.
    pub fn toggle_other(&mut self) -> bool {
        if self.other.take().is_some() {
            return false;
        }
        if !self.multi {
            self.picked.iter_mut().for_each(|p| *p = false);
        }
        self.other = Some(String::new());
        true
    }

    /// The answer as Claude Code expects it: the picked labels (and the
    /// "Other" text) joined by ", "; `None` while nothing is chosen.
    pub fn answer(&self) -> Option<String> {
        let mut parts: Vec<String> =
            self.options.iter().zip(&self.picked).filter(|(_, p)| **p).map(|((l, _), _)| l.clone()).collect();
        if let Some(text) = self.other.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            parts.push(text.to_string());
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// Where the keyboard is in a card: a question, and one of its rows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cursor {
    pub question: usize,
    pub row: usize,
}

impl Cursor {
    /// `delta` rows on, through the questions in turn; stops at the first and last row.
    pub fn step(self, questions: &[Question], delta: isize) -> Self {
        let total: usize = questions.iter().map(Question::rows).sum();
        let before: usize = questions[..self.question.min(questions.len())].iter().map(Question::rows).sum();
        let mut at = (before + self.row).saturating_add_signed(delta).min(total.saturating_sub(1));
        for (question, q) in questions.iter().enumerate() {
            if at < q.rows() {
                return Self { question, row: at };
            }
            at -= q.rows();
        }
        self
    }

    /// The next question (the previous one when `back`), round the ends; on
    /// its first picked row, or its first.
    pub fn next_question(self, questions: &[Question], back: bool) -> Self {
        let n = questions.len();
        if n == 0 {
            return self;
        }
        let question = if back { (self.question + n - 1) % n } else { (self.question + 1) % n };
        let q = &questions[question];
        let row = q.picked.iter().position(|p| *p).or(q.other.is_some().then_some(q.options.len())).unwrap_or(0);
        Self { question, row }
    }
}

/// The questions of one request's `input`.
pub fn parse(input: &Value) -> Vec<Question> {
    input["questions"].as_array().into_iter().flatten().map(Question::parse).collect()
}

/// `input` with `answers` (question text to answer) added, the way the call is
/// allowed; `None` until every question has an answer.
pub fn answered(input: &Value, questions: &[Question]) -> Option<Value> {
    let answers = questions
        .iter()
        .map(|q| Some((q.question.clone(), Value::String(q.answer()?))))
        .collect::<Option<serde_json::Map<_, _>>>()?;
    let mut input = input.clone();
    input["answers"] = Value::Object(answers);
    Some(input)
}

#[cfg(test)]
mod tests;

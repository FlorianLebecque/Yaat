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
mod tests {
    use super::*;
    use serde_json::json;

    fn input() -> Value {
        json!({"questions": [
            {"question": "Which colour?", "header": "Colour", "multiSelect": false,
             "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue", "description": "Cold"}]},
            {"question": "Which sizes?", "header": "Sizes", "multiSelect": true,
             "options": [{"label": "S", "description": ""}, {"label": "M", "description": ""}, {"label": "L", "description": ""}]},
        ]})
    }

    #[test]
    fn single_choice_keeps_one() {
        let mut qs = parse(&input());
        let q = &mut qs[0];
        assert_eq!((q.header.as_str(), q.multi, q.options.len()), ("Colour", false, 2));
        assert_eq!(q.answer(), None);
        q.pick(0);
        q.pick(1);
        assert_eq!(q.answer().as_deref(), Some("Blue"));
        assert!(q.toggle_other(), "other drops the option");
        assert_eq!(q.answer(), None, "an empty other is no answer");
        q.other = Some("  Green ".into());
        assert_eq!(q.answer().as_deref(), Some("Green"));
        q.pick(0);
        assert_eq!((q.other.is_none(), q.answer().as_deref()), (true, Some("Red")));
    }

    #[test]
    fn multi_choice_joins() {
        let mut qs = parse(&input());
        let q = &mut qs[1];
        q.pick(2);
        q.pick(0);
        q.pick(5);
        assert_eq!(q.answer().as_deref(), Some("S, L"));
        q.toggle_other();
        q.other = Some("XL".into());
        assert_eq!(q.answer().as_deref(), Some("S, L, XL"), "other adds to the options");
        assert!(!q.toggle_other());
        q.pick(0);
        assert_eq!(q.answer().as_deref(), Some("L"));
    }

    #[test]
    fn answers_once_complete() {
        let input = input();
        let mut qs = parse(&input);
        qs[0].pick(1);
        assert_eq!(answered(&input, &qs), None);
        qs[1].pick(1);
        let out = answered(&input, &qs).unwrap();
        assert_eq!(out["answers"], json!({"Which colour?": "Blue", "Which sizes?": "M"}));
        assert_eq!(out["questions"], input["questions"], "the input is kept");
    }
}

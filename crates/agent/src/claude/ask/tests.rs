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
fn select_reaches_other() {
    let mut qs = parse(&input());
    let q = &mut qs[0];
    assert!(!q.select(1));
    assert!(q.select(2), "the row after the options is Other");
    assert_eq!((q.picked.clone(), q.other.is_some()), (vec![false, false], true));
    assert!(!q.select(2), "selected again, it drops");
    assert_eq!(q.other, None);
}

#[test]
fn cursor_walks_rows_and_questions() {
    let mut qs = parse(&input());
    // Rows: 3 in the first question (2 options and Other), 4 in the second.
    let c = Cursor::default();
    assert_eq!(c.step(&qs, -1), c, "stops at the first row");
    assert_eq!(c.step(&qs, 2), Cursor { question: 0, row: 2 });
    assert_eq!(c.step(&qs, 3), Cursor { question: 1, row: 0 }, "on into the next question");
    assert_eq!(Cursor { question: 1, row: 0 }.step(&qs, -1), Cursor { question: 0, row: 2 });
    assert_eq!(c.step(&qs, 99), Cursor { question: 1, row: 3 }, "stops at the last row");
    assert_eq!(c.next_question(&qs, false), Cursor { question: 1, row: 0 });
    assert_eq!(c.next_question(&qs, true), Cursor { question: 1, row: 0 }, "round the ends");
    qs[1].pick(2);
    assert_eq!(c.next_question(&qs, false), Cursor { question: 1, row: 2 }, "lands on the picked row");
    qs[0].toggle_other();
    assert_eq!(Cursor { question: 1, row: 0 }.next_question(&qs, false), Cursor { question: 0, row: 2 });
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

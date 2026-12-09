use super::*;

#[test]
fn tab_goes_to_the_next_stop_from_each_caret() {
    let (mut b, mut st) = parse("ab|\nabcd|\n\tx|\n[sel]");
    st.tab_to_stop(&mut b, Author::User, 4, false).unwrap();
    // From column 2, 4, 5 (after a tab) and over a selection at 0.
    assert_eq!(show(&b, &st), "ab  |\nabcd    |\n\tx   |\n    |");
    let (mut b, mut st) = parse("  |x");
    st.tab_to_stop(&mut b, Author::User, 4, true).unwrap();
    assert_eq!(show(&b, &st), "  \t|x");
    assert_eq!(display_column("a\tb", 4), 5);
}

/// Text with `|` marking carets and `[`..`]` selections (anchor at `[`).
fn parse(marked: &str) -> (Buffer, EditState) {
    let mut text = String::new();
    let mut sels = Vec::new();
    let mut open = None;
    for c in marked.chars() {
        match c {
            '|' => sels.push(Selection::caret(text.len())),
            '[' => open = Some(text.len()),
            ']' => sels.push(Selection::new(open.take().unwrap(), text.len())),
            c => text.push(c),
        }
    }
    let b = Buffer::new(&text);
    let mut st = EditState::new(&b);
    st.set_selections(&b, sels);
    (b, st)
}

fn show(b: &Buffer, st: &EditState) -> String {
    let text = b.text();
    let mut out = String::new();
    let mut marks: Vec<(usize, char)> = Vec::new();
    for s in st.selections() {
        if s.is_empty() {
            marks.push((s.head, '|'));
        } else {
            marks.push((s.anchor, '['));
            marks.push((s.head, ']'));
        }
    }
    marks.sort_by_key(|m| m.0);
    let mut i = 0;
    for (ix, c) in text.char_indices() {
        while i < marks.len() && marks[i].0 == ix {
            out.push(marks[i].1);
            i += 1;
        }
        out.push(c);
    }
    while i < marks.len() {
        out.push(marks[i].1);
        i += 1;
    }
    out
}

fn moved(marked: &str, m: Motion, extend: bool) -> String {
    let (b, mut st) = parse(marked);
    st.motion(&b, m, extend);
    show(&b, &st)
}

#[test]
fn carets_are_added_and_removed() {
    let (b, mut st) = parse("ab|c\nxyz\nq");
    assert_eq!(st.add_caret_vertical(&b, true), Some(6));
    assert_eq!(show(&b, &st), "ab|c\nxy|z\nq");
    // The last line is shorter: the caret keeps its goal column.
    st.add_caret_vertical(&b, true);
    assert_eq!(show(&b, &st), "ab|c\nxy|z\nq|");
    assert_eq!(st.add_caret_vertical(&b, true), None, "no line below");
    assert_eq!(st.add_caret_vertical(&b, false), None, "no line above");
    st.toggle_caret(&b, 0);
    assert_eq!(show(&b, &st), "|ab|c\nxy|z\nq|");
    st.toggle_caret(&b, 6);
    assert_eq!(show(&b, &st), "|ab|c\nxyz\nq|");
    // Typing goes to every caret.
    let mut b = b;
    st.insert(&mut b, Author::User, "-").unwrap();
    assert_eq!(show(&b, &st), "-|ab-|c\nxyz\nq-|");
}

#[test]
fn next_and_all_occurrences() {
    let (b, mut st) = parse("let a|b = ab + ab;");
    st.select_next_occurrence(&b);
    assert_eq!(show(&b, &st), "let [ab] = ab + ab;");
    st.select_next_occurrence(&b);
    assert_eq!(show(&b, &st), "let [ab] = [ab] + ab;");
    st.select_next_occurrence(&b);
    st.select_next_occurrence(&b);
    assert_eq!(show(&b, &st), "let [ab] = [ab] + [ab];", "wraps, then finds nothing new");

    // Wrapping from the last occurrence back to the first.
    let (b, mut st) = parse("ab ab [ab]");
    st.select_next_occurrence(&b);
    assert_eq!(show(&b, &st), "[ab] ab [ab]");

    let (b, mut st) = parse("x = y|y + yy");
    st.select_all_occurrences(&b);
    assert_eq!(show(&b, &st), "x = [yy] + [yy]");
}

#[test]
fn paste_spreads_lines_over_carets() {
    let (mut b, mut st) = parse("|a\n|b\n|c");
    st.insert_each(&mut b, Author::User, &["1", "2", "3"]).unwrap();
    assert_eq!(show(&b, &st), "1|a\n2|b\n3|c");
    st.insert_each(&mut b, Author::User, &["x", "y"]).unwrap();
    assert_eq!(b.text(), "1x\nya\n2x\nyb\n3x\nyc");
}

#[test]
fn carets_step_over_folds() {
    let folded = |text: &str| {
        let (b, mut st) = parse(text);
        st.set_folded(vec![1..3]);
        (b, st)
    };
    let (b, mut st) = folded("a|b {\nc\nd\n}\ne");
    st.motion(&b, Motion::Down, false);
    assert_eq!(show(&b, &st), "ab {\nc\nd\n}|\ne", "Down skips the folded lines");
    st.motion(&b, Motion::Up, false);
    assert_eq!(show(&b, &st), "a|b {\nc\nd\n}\ne", "Up comes back over them");
    let (b, mut st) = folded("ab {|\nc\nd\n}\ne");
    st.motion(&b, Motion::Right, false);
    assert_eq!(show(&b, &st), "ab {\nc\nd\n|}\ne", "Right goes on past the fold");
    st.motion(&b, Motion::Left, false);
    assert_eq!(show(&b, &st), "ab {|\nc\nd\n}\ne", "Left goes back to the fold's line");
    let (b, mut st) = parse("a|b\nc\nd");
    st.set_folded(vec![1..3]);
    st.motion(&b, Motion::DocEnd, false);
    assert_eq!(show(&b, &st), "ab|\nc\nd", "a fold to the end keeps the caret on its line");
}

#[test]
fn char_and_line_motions() {
    assert_eq!(moved("ab|c", Motion::Left, false), "a|bc");
    assert_eq!(moved("|abc", Motion::Left, false), "|abc");
    assert_eq!(moved("aé|b", Motion::Left, false), "a|éb");
    assert_eq!(moved("a[bc]d", Motion::Left, false), "a|bcd", "Left collapses a selection to its start");
    assert_eq!(moved("    fo|o", Motion::LineStart, false), "    |foo");
    assert_eq!(moved("    |foo", Motion::LineStart, false), "|    foo");
    assert_eq!(moved("a|b\ncd", Motion::LineEnd, false), "ab|\ncd");
    assert_eq!(moved("a|b\r\ncd", Motion::LineEnd, false), "ab|\r\ncd");
}

#[test]
fn vertical_motion_keeps_the_goal_column() {
    let (b, mut st) = parse("abcd|ef\nx\nabcdefgh");
    st.motion(&b, Motion::Down, false);
    assert_eq!(show(&b, &st), "abcdef\nx|\nabcdefgh");
    st.motion(&b, Motion::Down, false);
    assert_eq!(show(&b, &st), "abcdef\nx\nabcd|efgh", "back to column 4");
    st.motion(&b, Motion::Down, false);
    assert_eq!(show(&b, &st), "abcdef\nx\nabcdefgh|", "past the last line: the end");
    assert_eq!(moved("ab|c\nd", Motion::Up, false), "|abc\nd");
}

#[test]
fn word_motion() {
    assert_eq!(moved("|foo_bar  baz", Motion::WordRight, false), "foo_bar|  baz");
    assert_eq!(moved("foo_bar|  baz", Motion::WordRight, false), "foo_bar  baz|");
    assert_eq!(moved("a.b(|c)", Motion::WordLeft, false), "a.b|(c)");
    assert_eq!(moved("foo  |bar", Motion::WordLeft, false), "|foo  bar");
    assert_eq!(moved("ab\n|cd", Motion::WordLeft, false), "ab|\ncd");
}

#[test]
fn shift_extends() {
    assert_eq!(moved("a|bc", Motion::Right, true), "a[b]c");
    assert_eq!(moved("a[b]c", Motion::Right, true), "a[bc]");
    assert_eq!(moved("|ab\ncd", Motion::Down, true), "[ab\n]cd");
}

#[test]
fn insert_replaces_selections_and_moves_carets() {
    let (mut b, mut st) = parse("a|b [cd] e|");
    st.insert(&mut b, Author::User, "XY").unwrap();
    assert_eq!(show(&b, &st), "aXY|b XY| eXY|");
}

#[test]
fn deletes() {
    let del = |marked: &str, what: Delete| {
        let (mut b, mut st) = parse(marked);
        st.delete(&mut b, Author::User, what).unwrap();
        show(&b, &st)
    };
    assert_eq!(del("ab|c", Delete::Back), "a|c");
    assert_eq!(del("|abc", Delete::Back), "|abc");
    assert_eq!(del("aé|c", Delete::Back), "a|c");
    assert_eq!(del("a|bc", Delete::Forward), "a|c");
    assert_eq!(del("a[bc]d", Delete::Back), "a|d");
    assert_eq!(del("foo bar|", Delete::WordBack), "foo |");
    assert_eq!(del("  foo |bar", Delete::LineBack), "|bar");
    assert_eq!(del("ab\n|cd", Delete::LineBack), "ab|cd");
    assert_eq!(del("a|b|c", Delete::Back), "|c", "two carets, adjacent deletes merge");
}

#[test]
fn selections_follow_changes_by_others() {
    let (mut b, mut st) = parse("hello |world");
    // An agent inserts before the caret.
    b.edit(Author::Agent("s1".into()), [Change::insert(0, ">> ")]).unwrap();
    st.sync(&b);
    assert_eq!(show(&b, &st), ">> hello |world");
    // And deletes the word under it.
    b.edit(Author::Agent("s1".into()), [Change::delete(9..14)]).unwrap();
    st.sync(&b);
    assert_eq!(show(&b, &st), ">> hello |");
}

fn typed(st: &mut EditState, b: &mut Buffer, text: &str) {
    for ch in text.chars() {
        st.insert(b, Author::User, &ch.to_string()).unwrap();
    }
}

#[test]
fn typing_undoes_by_word() {
    let (mut b, mut st) = parse("|");
    typed(&mut st, &mut b, "hello world");
    assert_eq!(show(&b, &st), "hello world|");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(show(&b, &st), "hello |", "the second word goes first");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(show(&b, &st), "|");
    st.redo(&mut b, &Author::User).unwrap();
    st.redo(&mut b, &Author::User).unwrap();
    assert_eq!(b.text(), "hello world");
}

#[test]
fn moving_the_caret_or_a_newline_ends_the_step() {
    let (mut b, mut st) = parse("|");
    typed(&mut st, &mut b, "ab");
    st.motion(&b, Motion::Left, false);
    typed(&mut st, &mut b, "X");
    assert_eq!(b.text(), "aXb");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(show(&b, &st), "a|b");
    typed(&mut st, &mut b, "1\n2");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(b.text(), "a1\nb", "the text after the newline is its own step");
}

#[test]
fn backspaces_in_a_row_undo_together() {
    let (mut b, mut st) = parse("abcdef|");
    for _ in 0..3 {
        st.delete(&mut b, Author::User, Delete::Back).unwrap();
    }
    assert_eq!(show(&b, &st), "abc|");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(b.text(), "abcdef");
}

#[test]
fn an_agent_edit_ends_the_typing_step() {
    let (mut b, mut st) = parse("|");
    typed(&mut st, &mut b, "ab");
    b.edit(Author::Agent("s1".into()), [Change::insert(0, "> ")]).unwrap();
    typed(&mut st, &mut b, "cd");
    assert_eq!(b.text(), "> abcd");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(b.text(), "> ab", "the agent's edit split the user's typing");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(b.text(), "> ", "and leaves the agent's edit alone");
}

#[test]
fn double_and_triple_click_selections() {
    let (b, mut st) = parse("let foo_bar = 1;\nnext");
    st.select_word(&b, 6);
    assert_eq!(show(&b, &st), "let [foo_bar] = 1;\nnext");
    st.select_word(&b, 16);
    assert_eq!(show(&b, &st), "let foo_bar = 1[;]\nnext", "at a line's end: the character before");
    st.select_line(&b, 2);
    assert_eq!(show(&b, &st), "[let foo_bar = 1;\n]next");
}

#[test]
fn overlapping_selections_merge() {
    let (b, mut st) = parse("a|b|c");
    st.motion(&b, Motion::Left, false);
    st.motion(&b, Motion::Left, false);
    assert_eq!(st.selections().len(), 1);
    assert_eq!(show(&b, &st), "|abc");
}

#[test]
fn indent_outdent_and_comment_lines() {
    let (mut b, mut st) = parse("[a\n\n  b\n]c");
    st.indent(&mut b, Author::User, "    ").unwrap();
    assert_eq!(b.text(), "    a\n\n      b\nc");
    st.outdent(&mut b, Author::User, 4).unwrap();
    st.outdent(&mut b, Author::User, 4).unwrap();
    assert_eq!(b.text(), "a\n\nb\nc");
    st.undo(&mut b, &Author::User).unwrap();
    assert_eq!(b.text(), "a\n\n  b\nc");

    let (mut b, mut st) = parse("  a|\n    b\n");
    st.toggle_comment(&mut b, Author::User, "//").unwrap();
    assert_eq!(show(&b, &st), "  // a|\n    b\n");
    let (mut b, mut st) = parse("  [a\n    b]\n");
    st.toggle_comment(&mut b, Author::User, "//").unwrap();
    assert_eq!(b.text(), "  // a\n  //   b\n");
    st.toggle_comment(&mut b, Author::User, "//").unwrap();
    assert_eq!(b.text(), "  a\n    b\n");
}

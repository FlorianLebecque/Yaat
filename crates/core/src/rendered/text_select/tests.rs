use super::*;

fn id(group: u64, index: u32) -> PieceId {
    PieceId { group, index }
}

fn pos(group: u64, index: u32, offset: usize) -> Pos {
    Pos { piece: id(group, index), offset }
}

fn piece(group: u64, index: u32, text: &str, brk: Break) -> Piece<&str> {
    Piece { id: id(group, index), text, brk, lead: None }
}

#[test]
fn positions_order_by_group_then_piece_then_offset() {
    assert!(pos(1, 9, 50) < pos(2, 0, 0), "a later message comes after");
    assert!(pos(1, 2, 50) < pos(1, 3, 0));
    assert!(pos(1, 2, 3) < pos(1, 2, 4));
    let backwards = Selection { anchor: pos(1, 3, 2), head: pos(1, 1, 5) };
    assert_eq!((backwards.start(), backwards.end()), (pos(1, 1, 5), pos(1, 3, 2)));
}

#[test]
fn within_clips_to_each_piece() {
    let sel = Selection { anchor: pos(0, 1, 3), head: pos(0, 3, 2) };
    assert_eq!(sel.within(id(0, 0), 10), None);
    assert_eq!(sel.within(id(0, 1), 10), Some((3..10, true)));
    assert_eq!(sel.within(id(0, 2), 4), Some((0..4, true)), "a piece in between is whole");
    assert_eq!(sel.within(id(0, 3), 10), Some((0..2, false)));
    assert_eq!(sel.within(id(0, 4), 10), None);
    assert_eq!(Selection::caret(pos(0, 1, 3)).within(id(0, 1), 10), None, "a caret covers nothing");
    // Offsets past a shorter text (the text changed) are clamped.
    assert_eq!(sel.within(id(0, 1), 2), Some((2..2, true)));
}

#[test]
fn copied_text_joins_pieces_by_their_breaks() {
    let pieces = [
        piece(0, 0, "Title", Break::Block),
        piece(0, 1, "Some text.", Break::Block),
        piece(0, 2, "fn a() {", Break::Block),
        piece(0, 3, "}", Break::Line),
        Piece { lead: Some("- ".into()), ..piece(0, 4, "one", Break::Block) },
        Piece { lead: Some("- ".into()), ..piece(0, 5, "two", Break::Line) },
        piece(0, 6, "a", Break::Block),
        piece(0, 7, "b", Break::Cell),
        piece(1, 0, "Next message", Break::Block),
    ];
    let all = select_all(&pieces).unwrap();
    assert_eq!(copy_text(&pieces, &all), "Title\n\nSome text.\n\nfn a() {\n}\n\n- one\n- two\n\na\tb\n\nNext message");
    // Mid-piece ends; a marker only leads an item whose start is taken.
    let part = Selection { anchor: pos(0, 1, 5), head: pos(0, 4, 2) };
    assert_eq!(copy_text(&pieces, &part), "text.\n\nfn a() {\n}\n\n- on");
    let inside = Selection { anchor: pos(0, 4, 1), head: pos(0, 5, 3) };
    assert_eq!(copy_text(&pieces, &inside), "ne\n- two");
    let from_start = Selection { anchor: pos(0, 5, 0), head: pos(0, 5, 3) };
    assert_eq!(copy_text(&pieces, &from_start), "- two");
}

#[test]
fn words_and_drags_by_unit() {
    let text = "let x = foo_bar(1);\nnext";
    assert_eq!(&text[word_at(text, 9)], "foo_bar");
    assert_eq!(&text[word_at(text, 8)], "foo_bar", "at a word's start");
    assert_eq!(&text[word_at(text, 15)], "(", "punctuation runs");
    assert_eq!(&text[word_at(text, 19)], ");", "before a line break: the run before");
    assert_eq!(word_at("", 0), 0..0);
    assert_eq!(&"héllo wörld"[word_at("héllo wörld", 2)], "héllo", "inside a character");

    let at = pos(0, 0, 9);
    let word = unit_at(text, at, Unit::Word);
    assert_eq!(word, (pos(0, 0, 8), pos(0, 0, 15)));
    assert_eq!(unit_at(text, at, Unit::Piece), (pos(0, 0, 0), pos(0, 0, text.len())));
    // Dragging back from a word keeps the whole word, anchored at its end.
    let back = extend(word, unit_at(text, pos(0, 0, 1), Unit::Word));
    assert_eq!(back, Selection { anchor: pos(0, 0, 15), head: pos(0, 0, 0) });
    let on = extend(word, unit_at(text, pos(0, 1, 2), Unit::Char));
    assert_eq!(on, Selection { anchor: pos(0, 0, 8), head: pos(0, 1, 2) });
}

#[test]
fn rows_paint_their_part_and_past_line_breaks() {
    // "aaaa bbbb\ncc": a soft wrap after "aaaa ", a line break after "bbbb".
    let rows = [Row { range: 0..5, hard: false }, Row { range: 5..9, hard: true }, Row { range: 10..12, hard: true }];
    assert_eq!(row_spans(&rows, 2..7, false), vec![(0, 2..5, false), (1, 5..7, false)]);
    assert_eq!(row_spans(&rows, 7..11, false), vec![(1, 7..9, true), (2, 10..11, false)], "takes the line break");
    assert_eq!(row_spans(&rows, 5..7, false), vec![(1, 5..7, false)], "starting at a wrap: nothing on the row before");
    assert_eq!(row_spans(&rows, 10..12, true), vec![(2, 10..12, true)], "runs on into the next piece");
    // An empty piece (a blank code line) inside a selection shows its break.
    assert_eq!(row_spans(&[Row { range: 0..0, hard: true }], 0..0, true), vec![(0, 0..0, true)]);
}

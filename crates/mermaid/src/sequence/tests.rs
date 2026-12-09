use super::*;
use crate::{Diagram, parse as parse_any};

pub(crate) fn seq(src: &str) -> Sequence {
    match parse_any(src) {
        Diagram::Sequence(s) => s,
        other => panic!("not a sequence diagram: {other:?}"),
    }
}

fn messages(s: &Sequence) -> Vec<&Message> {
    s.items
        .iter()
        .filter_map(|i| match i {
            Item::Message(m) => Some(m),
            _ => None,
        })
        .collect()
}

#[test]
fn participants_in_order_of_appearance() {
    let s = seq("sequenceDiagram
            participant Alice
            actor Bob as Bob <br>the builder
            participant J as John
            Alice->>John: Hello John, how are you?
            Carl->>J: Hi");
    let names: Vec<(&str, &str, bool)> = s.participants.iter().map(|p| (p.id.as_str(), p.label.as_str(), p.actor)).collect();
    assert_eq!(
        names,
        [("Alice", "Alice", false), ("Bob", "Bob\nthe builder", true), ("J", "John", false), ("John", "John", false), ("Carl", "Carl", false)]
    );
    assert!(s.errors.is_empty(), "{:?}", s.errors);
}

#[test]
fn every_arrow() {
    let s = seq("sequenceDiagram
            A->B: solid none
            A-->B: dotted none
            A->>B: solid arrow
            A-->>B: dotted arrow
            A-xB: solid cross
            A--xB: dotted cross
            A-)B: solid open
            A--)B: dotted open");
    let kinds: Vec<(bool, Head, &str)> = messages(&s).iter().map(|m| (m.dotted, m.head, m.text.as_str())).collect();
    use Head::*;
    assert_eq!(
        kinds,
        [
            (false, None, "solid none"),
            (true, None, "dotted none"),
            (false, Arrow, "solid arrow"),
            (true, Arrow, "dotted arrow"),
            (false, Cross, "solid cross"),
            (true, Cross, "dotted cross"),
            (false, Open, "solid open"),
            (true, Open, "dotted open"),
        ]
    );
    assert_eq!(s.participants.len(), 2);
}

#[test]
fn activations() {
    let s = seq("sequenceDiagram
            Alice->>John: Hello John, how are you?
            activate John
            John-->>Alice: Great!
            deactivate John
            Alice->>+John: Hello John, how are you?
            Alice->>+John: John, can you hear me?
            John-->>-Alice: Hi Alice, I can hear you!
            John-->>-Alice: I feel great!");
    assert_eq!(s.items[1], Item::Activate(1));
    assert_eq!(s.items[3], Item::Deactivate(1));
    let m = messages(&s);
    assert!(m[2].activate && !m[2].deactivate && m[2].to == 1);
    assert!(m[4].deactivate && m[4].from == 1 && m[4].to == 0);
    assert_eq!(m[4].text, "Hi Alice, I can hear you!");
}

#[test]
fn notes() {
    let s = seq("sequenceDiagram
            participant John
            Note right of John: Text in note
            Note left of John: Left<br/>two lines
            Alice->John: Hello John, how are you?
            Note over Alice,John: A typical interaction
            note over John: alone");
    let notes: Vec<&Note> = s.items.iter().filter_map(|i| if let Item::Note(n) = i { Some(n) } else { None }).collect();
    assert_eq!(notes[0].place, NotePlace::RightOf(0));
    assert_eq!(notes[1], &Note { place: NotePlace::LeftOf(0), text: "Left\ntwo lines".into() });
    assert_eq!(notes[2].place, NotePlace::Over(1, 0));
    assert_eq!(notes[3].place, NotePlace::Over(0, 0));
}

#[test]
fn blocks_nest_with_their_sections() {
    let s = seq("sequenceDiagram
            Alice->>Bob: Hello Bob, how are you?
            alt is sick
                Bob->>Alice: Not so good :(
            else is well
                Bob->>Alice: Feeling fresh like a daisy
            end
            opt Extra response
                Bob->>Alice: Thanks for asking
            end
            loop Every minute
                par Alice to Bob
                    Alice->>Bob: Hello guys!
                and Alice to John
                    Alice->>John: Hello guys!
                end
            end
            critical Establish a connection to the DB
                Service-->DB: connect
            option Network timeout
                Service-->Service: Log error
            end
            break when the booking process fails
                API-->Consumer: show failure
            end
            rect rgb(191, 223, 255)
                Alice->>Bob: in a rect
            end");
    assert!(s.errors.is_empty(), "{:?}", s.errors);
    let shape: Vec<String> = s
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Start { kind, label } => Some(format!("{}[{label}]", kind.keyword())),
            Item::Divider { label } => Some(format!("|{label}")),
            Item::End => Some("end".into()),
            _ => None,
        })
        .collect();
    assert_eq!(
        shape,
        [
            "alt[is sick]",
            "|is well",
            "end",
            "opt[Extra response]",
            "end",
            "loop[Every minute]",
            "par[Alice to Bob]",
            "|Alice to John",
            "end",
            "end",
            "critical[Establish a connection to the DB]",
            "|Network timeout",
            "end",
            "break[when the booking process fails]",
            "end",
            "rect[rgb(191, 223, 255)]",
            "end",
        ]
    );
    assert_eq!(messages(&s)[1].text, "Not so good :(");
}

#[test]
fn autonumber() {
    let s = seq("sequenceDiagram
            A->>B: none
            autonumber
            A->>B: one
            B-->>A: two
            autonumber 10 5
            A->>B: ten
            A->>B: fifteen
            autonumber off
            A->>B: none");
    let numbers: Vec<Option<u32>> = messages(&s).iter().map(|m| m.number).collect();
    assert_eq!(numbers, [None, Some(1), Some(2), Some(10), Some(15), None]);
}

#[test]
fn ignored_statements_and_errors() {
    let s = seq("sequenceDiagram
            title: A title
            %% a comment
            box Purple Alice & John
            participant A
            participant J
            end
            A->>J: Hello
            else nothing
            end
            what is this
            Note nowhere: x
            loop never closed
            A->>J: inside");
    let lines: Vec<usize> = s.errors.iter().map(|e| e.line).collect();
    assert_eq!(lines, [9, 10, 11, 12, 14], "{:?}", s.errors);
    assert_eq!(s.participants.len(), 2);
    assert_eq!(s.items.last(), Some(&Item::End));
}

#[test]
fn dashes_in_names_and_colons_in_text() {
    let s = seq("sequenceDiagram\nweb-server->>db-1: SELECT a: b\nA->>B");
    assert_eq!(s.participants[0].id, "web-server");
    assert_eq!(s.participants[1].id, "db-1");
    assert_eq!(messages(&s)[0].text, "SELECT a: b");
    assert_eq!(messages(&s)[1].text, "");
}

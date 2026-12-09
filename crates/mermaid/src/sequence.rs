//! Mermaid sequence diagrams (`sequenceDiagram`): participants, messages,
//! notes, activations and blocks (`loop`, `alt`, `opt`, `par`, `critical`,
//! `break`, `rect`), kept as one list of items in source order, which is the
//! order of the diagram's rows.
//!
//! Read past without error: `box … end` (participant grouping is not
//! drawn), `create` (the participant is declared as usual), `destroy`,
//! `title`, `accTitle`, `accDescr`, `link`, `links`, `properties`, `details`.

use crate::{ParseError, text};

pub mod layout;

#[derive(Clone, Debug, PartialEq)]
pub struct Participant {
    pub id: String,
    /// The id unless `participant A as Alice` names it.
    pub label: String,
    /// Declared with `actor`: drawn as a figure, not a box.
    pub actor: bool,
}

/// A message's arrowhead.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Head {
    /// `->`, `-->`
    None,
    /// `->>`, `-->>`
    #[default]
    Arrow,
    /// `-x`, `--x`
    Cross,
    /// `-)`, `--)`: an open arrowhead, for async messages.
    Open,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub from: usize,
    pub to: usize,
    /// `--`: a dotted line (replies, by convention).
    pub dotted: bool,
    pub head: Head,
    pub text: String,
    /// `A->>+B`: activates the target from this message on.
    pub activate: bool,
    /// `B-->>-A`: deactivates the sender at this message.
    pub deactivate: bool,
    /// Its number when `autonumber` is on.
    pub number: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotePlace {
    LeftOf(usize),
    RightOf(usize),
    /// Over one participant (both the same) or spanning two.
    Over(usize, usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub place: NotePlace,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Loop,
    Alt,
    Opt,
    Par,
    Critical,
    Break,
    /// `rect rgb(…)`: a background highlight; its label is the colour.
    Rect,
}

impl BlockKind {
    /// The keyword that opens the block, as drawn in its corner tag.
    pub fn keyword(self) -> &'static str {
        match self {
            BlockKind::Loop => "loop",
            BlockKind::Alt => "alt",
            BlockKind::Opt => "opt",
            BlockKind::Par => "par",
            BlockKind::Critical => "critical",
            BlockKind::Break => "break",
            BlockKind::Rect => "rect",
        }
    }

    /// The keyword dividing the block into sections, if it has sections.
    fn divider(self) -> Option<&'static str> {
        match self {
            BlockKind::Alt => Some("else"),
            BlockKind::Par => Some("and"),
            BlockKind::Critical => Some("option"),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Message(Message),
    Note(Note),
    Activate(usize),
    Deactivate(usize),
    /// A block opens; the items up to its matching `End` are inside.
    Start { kind: BlockKind, label: String },
    /// `else`, `and` or `option`: a new section of the open block.
    Divider { label: String },
    End,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sequence {
    /// In order of declaration or first mention.
    pub participants: Vec<Participant>,
    pub items: Vec<Item>,
    pub errors: Vec<ParseError>,
}

/// Arrows, longest first so `-->>` is not read as `-->`.
const ARROWS: &[(&str, bool, Head)] = &[
    ("-->>", true, Head::Arrow),
    ("--x", true, Head::Cross),
    ("--)", true, Head::Open),
    ("-->", true, Head::None),
    ("->>", false, Head::Arrow),
    ("-x", false, Head::Cross),
    ("-)", false, Head::Open),
    ("->", false, Head::None),
];

/// What `end` closes.
#[derive(Clone, Copy, PartialEq)]
enum Open {
    Block(BlockKind),
    Box,
}

#[derive(Default)]
struct Builder {
    seq: Sequence,
    open: Vec<Open>,
    /// The next message number and the step, while `autonumber` is on.
    number: Option<(u32, u32)>,
}

/// Parses `lines` (from `crate::statements`), the first being the
/// `sequenceDiagram` header.
pub(crate) fn parse(lines: &[(usize, &str)]) -> Sequence {
    let mut b = Builder::default();
    for &(line, src) in &lines[1..] {
        if let Err(message) = b.statement(src) {
            b.seq.errors.push(ParseError { line, message });
        }
    }
    if !b.open.is_empty() {
        let line = lines.last().map_or(0, |l| l.0);
        b.seq.errors.push(ParseError { line, message: "a block without its `end`".into() });
        for open in b.open.drain(..) {
            if let Open::Block(_) = open {
                b.seq.items.push(Item::End);
            }
        }
    }
    b.seq
}

impl Builder {
    fn statement(&mut self, src: &str) -> Result<(), String> {
        let (word, rest) = src.split_once(char::is_whitespace).map_or((src, ""), |(w, r)| (w, r.trim()));
        let block = |kind| Item::Start { kind, label: text(rest) };
        let lower = word.to_ascii_lowercase();
        let item = match lower.as_str() {
            "participant" | "actor" => {
                self.declare(rest, word.eq_ignore_ascii_case("actor"))?;
                return Ok(());
            }
            "create" => return self.statement(rest),
            "activate" => Item::Activate(self.participant(rest)?),
            "deactivate" => Item::Deactivate(self.participant(rest)?),
            "note" => Item::Note(self.note(rest)?),
            "autonumber" => {
                self.autonumber(rest)?;
                return Ok(());
            }
            "loop" => block(BlockKind::Loop),
            "alt" => block(BlockKind::Alt),
            "opt" => block(BlockKind::Opt),
            "par" => block(BlockKind::Par),
            "critical" => block(BlockKind::Critical),
            "break" => block(BlockKind::Break),
            "rect" => block(BlockKind::Rect),
            "box" => {
                self.open.push(Open::Box);
                return Ok(());
            }
            "else" | "and" | "option" => {
                let kind = match self.open.last() {
                    Some(Open::Block(kind)) => *kind,
                    _ => return Err(format!("`{word}` outside a block")),
                };
                if kind.divider() != Some(lower.as_str()) {
                    return Err(format!("`{word}` inside a `{}` block", kind.keyword()));
                }
                Item::Divider { label: text(rest) }
            }
            "end" => match self.open.pop() {
                Some(Open::Block(_)) => Item::End,
                Some(Open::Box) => return Ok(()),
                None => return Err("`end` without a block".into()),
            },
            "destroy" | "title" | "link" | "links" | "properties" | "details" => return Ok(()),
            w if w.starts_with("acctitle") || w.starts_with("accdescr") || w.starts_with("title:") => return Ok(()),
            _ => Item::Message(self.message(src)?),
        };
        if let Item::Start { kind, .. } = item {
            self.open.push(Open::Block(kind));
        }
        self.seq.items.push(item);
        Ok(())
    }

    /// `A`, `A as Alice`; declaring an already mentioned participant
    /// relabels it.
    fn declare(&mut self, rest: &str, actor: bool) -> Result<(), String> {
        let (id, label) = match rest.split_once(" as ") {
            Some((id, label)) => (id.trim(), Some(text(label))),
            None => (rest, None),
        };
        let id = id.split("@{").next().unwrap_or(id).trim();
        let i = self.participant(id)?;
        let p = &mut self.seq.participants[i];
        p.actor = actor;
        if let Some(label) = label {
            p.label = label;
        }
        Ok(())
    }

    /// The participant named `id`, added on first mention.
    fn participant(&mut self, id: &str) -> Result<usize, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("a participant name is missing".into());
        }
        let ps = &mut self.seq.participants;
        Ok(ps.iter().position(|p| p.id == id).unwrap_or_else(|| {
            ps.push(Participant { id: id.to_string(), label: text(id), actor: false });
            ps.len() - 1
        }))
    }

    /// `left of A: t`, `right of A: t`, `over A: t`, `over A,B: t`.
    fn note(&mut self, rest: &str) -> Result<Note, String> {
        let (place, note) = rest.split_once(':').ok_or("a note needs `: text`")?;
        let lower = place.to_ascii_lowercase();
        let words: Vec<&str> = lower.split_whitespace().collect();
        let at = |n: usize| place.split_whitespace().skip(n).collect::<Vec<_>>().join(" ");
        let place = match words[..] {
            ["left", "of", ..] => NotePlace::LeftOf(self.participant(&at(2))?),
            ["right", "of", ..] => NotePlace::RightOf(self.participant(&at(2))?),
            ["over", ..] => {
                let who = at(1);
                match who.split_once(',') {
                    Some((a, b)) => NotePlace::Over(self.participant(a)?, self.participant(b)?),
                    None => {
                        let a = self.participant(&who)?;
                        NotePlace::Over(a, a)
                    }
                }
            }
            _ => return Err("a note is `left of`, `right of` or `over` a participant".into()),
        };
        Ok(Note { place, text: text(note) })
    }

    /// `autonumber`, `autonumber 10`, `autonumber 10 5`, `autonumber off`.
    fn autonumber(&mut self, rest: &str) -> Result<(), String> {
        if rest == "off" {
            self.number = None;
            return Ok(());
        }
        let mut args = rest.split_whitespace().map(|a| a.parse::<u32>().map_err(|_| format!("`autonumber {rest}`: expected numbers")));
        let start = args.next().transpose()?.unwrap_or(1);
        let step = args.next().transpose()?.unwrap_or(1);
        self.number = Some((start, step));
        Ok(())
    }

    /// `A->>+B: text`: the first arrow after a non-empty sender.
    fn message(&mut self, src: &str) -> Result<Message, String> {
        let (from, arrow, rest) = src
            .char_indices()
            .filter(|&(i, c)| c == '-' && i > 0)
            .find_map(|(i, _)| ARROWS.iter().find(|(a, ..)| src[i..].starts_with(a)).map(|a| (&src[..i], a, &src[i + a.0.len()..])))
            .ok_or_else(|| format!("not a message, note or keyword: `{src}`"))?;
        let &(_, dotted, head) = arrow;
        let (to, msg) = rest.split_once(':').unwrap_or((rest, ""));
        let to = to.trim_start();
        let (activate, deactivate, to) = match to.chars().next() {
            Some('+') => (true, false, &to[1..]),
            Some('-') => (false, true, &to[1..]),
            _ => (false, false, to),
        };
        let from = self.participant(from)?;
        let to = self.participant(to)?;
        let number = self.number.map(|(n, step)| {
            self.number = Some((n + step, step));
            n
        });
        Ok(Message { from, to, dotted, head, text: text(msg), activate, deactivate, number })
    }
}

#[cfg(test)]
mod tests;

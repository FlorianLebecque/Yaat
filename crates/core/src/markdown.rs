//! Markdown as blocks of styled text, for one renderer shared by `.md`
//! preview tabs and agent replies (Stele: project/yaat/architecture/
//! markdown-and-mermaid). Parsed by pulldown-cmark (CommonMark plus tables,
//! strikethrough and task lists).
//!
//! Inline text is flattened into one string per block with styled runs over
//! it, which is what a text renderer draws in one pass. Each run keeps the
//! source range it came from, so a streamed reply can fade text in by its
//! position in the source.

use std::{iter::Peekable, ops::Range};

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser as Cmark, Tag, TagEnd};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Doc {
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Heading { level: u8, text: Inline },
    Paragraph(Inline),
    /// A fenced or indented code block. `source` spans the whole block,
    /// fences included.
    Code { lang: Option<String>, code: String, source: Range<usize> },
    /// `start` is the first number of an ordered list, None for bullets.
    List { start: Option<u64>, items: Vec<Item> },
    Quote(Vec<Block>),
    Table { align: Vec<Align>, head: Vec<Inline>, rows: Vec<Vec<Inline>> },
    Rule,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Item {
    /// Some for a task item: whether it is checked.
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

/// Text with styled runs. Runs cover the text in order, without gaps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Inline {
    pub text: String,
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Byte range in `Inline::text`.
    pub range: Range<usize>,
    pub style: Style,
    /// The link target, for link text.
    pub link: Option<String>,
    /// The run is an image's alt text, `link` its source.
    pub image: bool,
    /// Where the run came from in the Markdown source.
    pub source: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
}

impl Inline {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn push(&mut self, text: &str, style: Style, link: Option<(String, bool)>, source: Range<usize>) {
        if text.is_empty() {
            return;
        }
        let start = self.text.len();
        self.text.push_str(text);
        let (link, image) = link.map_or((None, false), |(l, image)| (Some(l), image));
        self.runs.push(Run { range: start..self.text.len(), style, link, image, source });
    }

    /// The source offset of a byte of `text`: where it came from, for
    /// fading text in by source position. Approximate inside a run whose
    /// source has markup (a code span's backticks, a link's brackets).
    pub fn source_of(&self, at: usize) -> usize {
        match self.runs.iter().find(|r| r.range.contains(&at)) {
            Some(r) => (r.source.start + (at - r.range.start)).min(r.source.end),
            None => self.runs.last().map_or(0, |r| r.source.end),
        }
    }
}

pub fn parse(src: &str) -> Doc {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut p = Parser { events: Cmark::new_ext(src, options).into_offset_iter().peekable(), task: None };
    Doc { blocks: p.blocks(None) }
}

struct Parser<'a, I: Iterator<Item = (Event<'a>, Range<usize>)>> {
    events: Peekable<I>,
    /// A task marker seen at the start of the current list item.
    task: Option<bool>,
}

/// Events that open a block: inline collection stops before them.
fn opens_block(e: &Event) -> bool {
    matches!(
        e,
        Event::Start(
            Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::BlockQuote(_)
                | Tag::CodeBlock(_)
                | Tag::HtmlBlock
                | Tag::List(_)
                | Tag::Item
                | Tag::Table(_)
        ) | Event::Rule
    )
}

impl<'a, I: Iterator<Item = (Event<'a>, Range<usize>)>> Parser<'a, I> {
    /// Blocks up to (and including) the end tag `until`, or to the end.
    fn blocks(&mut self, until: Option<TagEnd>) -> Vec<Block> {
        let mut out = Vec::new();
        while let Some((event, range)) = self.events.peek().cloned() {
            match event {
                Event::End(end) if Some(end) == until => {
                    self.events.next();
                    break;
                }
                Event::End(_) => {
                    // An end we did not open (unsupported container): skip it.
                    self.events.next();
                }
                Event::Start(Tag::Paragraph) => {
                    self.events.next();
                    out.push(Block::Paragraph(self.inline(Some(TagEnd::Paragraph))));
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    self.events.next();
                    out.push(Block::Heading { level: level as u8, text: self.inline(Some(TagEnd::Heading(level))) });
                }
                Event::Start(Tag::BlockQuote(kind)) => {
                    self.events.next();
                    out.push(Block::Quote(self.blocks(Some(TagEnd::BlockQuote(kind)))));
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    self.events.next();
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next().filter(|l| !l.is_empty()).map(str::to_string)
                        }
                        CodeBlockKind::Indented => None,
                    };
                    let mut code = String::new();
                    for (e, _) in self.events.by_ref() {
                        match e {
                            Event::Text(t) => code.push_str(&t),
                            Event::End(TagEnd::CodeBlock) => break,
                            _ => {}
                        }
                    }
                    out.push(Block::Code { lang, code, source: range });
                }
                Event::Start(Tag::HtmlBlock) => {
                    self.events.next();
                    let mut text = Inline::default();
                    for (e, r) in self.events.by_ref() {
                        match e {
                            Event::Html(t) | Event::Text(t) => text.push(t.trim_end(), Style::default(), None, r),
                            Event::End(TagEnd::HtmlBlock) => break,
                            _ => {}
                        }
                    }
                    if !text.is_empty() {
                        out.push(Block::Paragraph(text));
                    }
                }
                Event::Start(Tag::List(start)) => {
                    self.events.next();
                    let ordered = start.is_some();
                    let mut items = Vec::new();
                    while let Some((e, _)) = self.events.next() {
                        match e {
                            Event::Start(Tag::Item) => {
                                self.task = None;
                                let blocks = self.blocks(Some(TagEnd::Item));
                                items.push(Item { task: self.task.take(), blocks });
                            }
                            Event::End(TagEnd::List(o)) if o == ordered => break,
                            _ => {}
                        }
                    }
                    out.push(Block::List { start, items });
                }
                Event::Start(Tag::Table(align)) => {
                    self.events.next();
                    out.push(self.table(align));
                }
                Event::Rule => {
                    self.events.next();
                    out.push(Block::Rule);
                }
                Event::TaskListMarker(done) => {
                    self.events.next();
                    self.task = Some(done);
                }
                // Inline content straight in a container (a tight list item):
                // an implicit paragraph.
                _ => {
                    let text = self.inline(None);
                    if !text.is_empty() {
                        out.push(Block::Paragraph(text));
                    }
                }
            }
        }
        out
    }

    /// Inline content up to the end tag `until` (consumed), or, when None,
    /// up to the next block or end tag (not consumed).
    fn inline(&mut self, until: Option<TagEnd>) -> Inline {
        let mut out = Inline::default();
        let mut style = Style::default();
        let mut links: Vec<(String, bool)> = Vec::new();
        while let Some((event, range)) = self.events.peek().cloned() {
            if let Event::End(end) = &event {
                if Some(*end) == until {
                    self.events.next();
                    break;
                }
                if until.is_none() && !is_inline_end(end) {
                    break;
                }
            }
            if until.is_none() && opens_block(&event) {
                break;
            }
            self.events.next();
            let link = links.last().cloned();
            match event {
                Event::Text(t) => out.push(&t, style, link, range),
                Event::Code(t) => out.push(&t, Style { code: true, ..style }, link, range),
                Event::InlineHtml(t) | Event::Html(t) => out.push(&t, style, link, range),
                Event::InlineMath(t) | Event::DisplayMath(t) => out.push(&t, Style { code: true, ..style }, link, range),
                Event::SoftBreak => out.push(" ", style, link, range),
                Event::HardBreak => out.push("\n", style, link, range),
                Event::FootnoteReference(t) => out.push(&format!("[{t}]"), style, link, range),
                Event::TaskListMarker(done) => self.task = Some(done),
                Event::Start(Tag::Emphasis) => style.emphasis = true,
                Event::End(TagEnd::Emphasis) => style.emphasis = false,
                Event::Start(Tag::Strong) => style.strong = true,
                Event::End(TagEnd::Strong) => style.strong = false,
                Event::Start(Tag::Strikethrough) => style.strike = true,
                Event::End(TagEnd::Strikethrough) => style.strike = false,
                // An image's alt text, linked to the image, for the renderer to draw it.
                Event::Start(Tag::Link { dest_url, .. }) => links.push((dest_url.to_string(), false)),
                Event::Start(Tag::Image { dest_url, .. }) => links.push((dest_url.to_string(), true)),
                Event::End(TagEnd::Link) => {
                    links.pop();
                }
                // An image without alt text goes by its file name.
                Event::End(TagEnd::Image) => {
                    if let Some((src, image)) = links.pop()
                        && !out.runs.last().is_some_and(|r| r.image && r.link.as_ref() == Some(&src))
                    {
                        let name = src.rsplit('/').next().unwrap_or(&src).to_string();
                        out.push(&name, style, Some((src, image)), range);
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn table(&mut self, align: Vec<Alignment>) -> Block {
        let align = align
            .into_iter()
            .map(|a| match a {
                Alignment::None => Align::None,
                Alignment::Left => Align::Left,
                Alignment::Center => Align::Center,
                Alignment::Right => Align::Right,
            })
            .collect();
        let (mut head, mut rows) = (Vec::new(), Vec::new());
        let mut row: Vec<Inline> = Vec::new();
        while let Some((e, _)) = self.events.next() {
            match e {
                Event::Start(Tag::TableCell) => row.push(self.inline(Some(TagEnd::TableCell))),
                Event::End(TagEnd::TableHead) => head = std::mem::take(&mut row),
                Event::End(TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
                Event::End(TagEnd::Table) => break,
                _ => {}
            }
        }
        Block::Table { align, head, rows }
    }
}

fn is_inline_end(end: &TagEnd) -> bool {
    matches!(end, TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn para(b: &Block) -> &Inline {
        match b {
            Block::Paragraph(i) => i,
            other => panic!("not a paragraph: {other:?}"),
        }
    }

    #[test]
    fn images_mark_their_alt_text_or_file_name() {
        let doc = parse("![shot](a/shot.png) and ![](b/c.jpg)");
        let p = para(&doc.blocks[0]);
        assert_eq!(p.text, "shot and c.jpg");
        let images: Vec<_> = p.runs.iter().filter(|r| r.image).map(|r| r.link.as_deref().unwrap()).collect();
        assert_eq!(images, ["a/shot.png", "b/c.jpg"]);
    }

    #[test]
    fn inline_styles_flatten_with_source_ranges() {
        let src = "Some **bold**, *em*, `code` and [a link](https://x.y) ~~gone~~.";
        let doc = parse(src);
        let p = para(&doc.blocks[0]);
        assert_eq!(p.text, "Some bold, em, code and a link gone.");
        let styled = |s: &str| p.runs.iter().find(|r| &p.text[r.range.clone()] == s).unwrap().clone();
        assert!(styled("bold").style.strong);
        assert!(styled("em").style.emphasis);
        assert!(styled("code").style.code);
        assert!(styled("gone").style.strike);
        assert_eq!(styled("a link").link.as_deref(), Some("https://x.y"));
        assert_eq!(&src[styled("bold").source.clone()], "bold");
        assert_eq!(&src[styled("code").source.clone()], "`code`");
        // Runs cover the text in order.
        assert!(p.runs.windows(2).all(|w| w[0].range.end == w[1].range.start));
        assert_eq!(p.source_of(p.text.find("bold").unwrap()), src.find("bold").unwrap());
    }

    #[test]
    fn blocks() {
        let doc = parse("# Title\n\nText\nmore\n\n> quoted\n\n---\n\n```rust\nfn x() {}\n```\n");
        assert!(matches!(&doc.blocks[0], Block::Heading { level: 1, text } if text.text == "Title"));
        assert_eq!(para(&doc.blocks[1]).text, "Text more", "a soft break is a space");
        assert!(matches!(&doc.blocks[2], Block::Quote(b) if para(&b[0]).text == "quoted"));
        assert_eq!(doc.blocks[3], Block::Rule);
        match &doc.blocks[4] {
            Block::Code { lang, code, .. } => {
                assert_eq!(lang.as_deref(), Some("rust"));
                assert_eq!(code, "fn x() {}\n");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn lists_tight_loose_nested_and_tasks() {
        let doc = parse("- one\n- two\n  - nested\n\n3. three\n4. four\n\n- [ ] todo\n- [x] done\n");
        let Block::List { start: None, items } = &doc.blocks[0] else { panic!("{:?}", doc.blocks[0]) };
        assert_eq!(para(&items[0].blocks[0]).text, "one");
        assert!(matches!(&items[1].blocks[1], Block::List { items, .. } if para(&items[0].blocks[0]).text == "nested"));
        assert!(matches!(&doc.blocks[1], Block::List { start: Some(3), items } if items.len() == 2));
        let Block::List { items, .. } = &doc.blocks[2] else { panic!() };
        assert_eq!((items[0].task, items[1].task), (Some(false), Some(true)));
        assert_eq!(para(&items[0].blocks[0]).text, "todo");
    }

    #[test]
    fn tables() {
        let doc = parse("| a | **b** |\n|:--|--:|\n| 1 | 2 |\n| 3 | 4 |\n");
        let Block::Table { align, head, rows } = &doc.blocks[0] else { panic!("{:?}", doc.blocks[0]) };
        assert_eq!(align, &[Align::Left, Align::Right]);
        assert_eq!(head[1].text, "b");
        assert!(head[1].runs[0].style.strong);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].text, "3");
    }

    #[test]
    fn half_written_markdown_still_parses() {
        // A streamed reply stops anywhere.
        for src in ["**bold", "```rust\nfn", "| a |\n|--", "- [", "[link](http"] {
            let _ = parse(src);
        }
        assert_eq!(parse("```mermaid\ngraph TD\n").blocks.len(), 1);
    }
}

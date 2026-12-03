//! A snapshot of what the terminal shows: plain data the view draws.

use alacritty_terminal::{
    Term,
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{cell::Flags, color::Colors},
    vte::ansi::{Color, CursorShape, NamedColor},
};

/// A colour as the program asked for it. The 16 ANSI colours and the
/// defaults stay symbolic so the theme decides them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paint {
    /// The default text colour.
    Foreground,
    /// The default background: the panel shows through.
    Background,
    /// ANSI colours 0 to 15.
    Ansi(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    pub c: char,
    pub fg: Paint,
    pub bg: Paint,
    pub bold: bool,
    pub italic: bool,
    pub dim: bool,
    pub underline: bool,
    pub strike: bool,
    /// Takes two columns; the next cell is its spacer (`c` is `' '`).
    pub wide: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorStyle {
    Block,
    Beam,
    Underline,
    HollowBlock,
}

/// Selected cells as (row, column) pairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub start: (i32, usize),
    pub end: (i32, usize),
    /// A rectangle rather than a run of text.
    pub block: bool,
}

impl Selection {
    /// Whether the cell at `row`, `col` is selected.
    pub fn contains(&self, row: i32, col: usize) -> bool {
        if self.block {
            return (self.start.0..=self.end.0).contains(&row)
                && (self.start.1.min(self.end.1)..=self.start.1.max(self.end.1)).contains(&col);
        }
        (row, col) >= self.start && (row, col) <= self.end
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screen {
    /// One row per visible line, each `columns` cells wide; one more while
    /// scrolled back, the line just below the view.
    pub lines: Vec<Vec<Cell>>,
    /// Row and column, when the cursor is shown and in view.
    pub cursor: Option<(usize, usize, CursorStyle)>,
    /// Selected cells, from `start` to `end` inclusive, in rows of `lines`
    /// (negative: above the view).
    pub selection: Option<Selection>,
    /// Lines scrolled back into history (0: the live screen).
    pub display_offset: usize,
    /// Lines of history above the screen.
    pub history: usize,
}

impl Screen {
    pub(crate) fn of<T: EventListener>(term: &Term<T>) -> Self {
        let grid = term.grid();
        let (rows, columns) = (grid.screen_lines(), grid.columns());
        let offset = grid.display_offset();
        let colors = term.colors();
        // Scrolled back, the line under the screen shows while the view sits
        // between two lines.
        let shown = if offset > 0 { rows + 1 } else { rows };
        let lines = (0..shown)
            .map(|row| {
                let line = &grid[Line(row as i32 - offset as i32)];
                (0..columns)
                    .map(|col| cell(&line[Column(col)], colors))
                    .collect()
            })
            .collect();

        let content = term.renderable_content();
        let style = match content.cursor.shape {
            CursorShape::Block => Some(CursorStyle::Block),
            CursorShape::Beam => Some(CursorStyle::Beam),
            CursorShape::Underline => Some(CursorStyle::Underline),
            CursorShape::HollowBlock => Some(CursorStyle::HollowBlock),
            CursorShape::Hidden => None,
        };
        let point = content.cursor.point;
        let cursor = style.and_then(|style| {
            let row = usize::try_from(point.line.0 + offset as i32)
                .ok()
                .filter(|r| *r < rows)?;
            Some((row, point.column.0.min(columns.saturating_sub(1)), style))
        });
        let selection = content.selection.map(|range| {
            let at = |p: Point| (p.line.0 + offset as i32, p.column.0);
            Selection {
                start: at(range.start),
                end: at(range.end),
                block: range.is_block,
            }
        });

        Self {
            lines,
            cursor,
            selection,
            display_offset: offset,
            history: grid.history_size(),
        }
    }

    /// The visible text, one line per row, trailing blanks trimmed.
    pub fn text(&self) -> String {
        let mut out = String::new();
        for line in &self.lines {
            let row: String = line.iter().map(|c| c.c).collect();
            out.push_str(row.trim_end());
            out.push('\n');
        }
        out
    }
}

fn cell(cell: &alacritty_terminal::term::cell::Cell, colors: &Colors) -> Cell {
    let flags = cell.flags;
    let (mut fg, mut bg) = (paint(cell.fg, colors), paint(cell.bg, colors));
    if flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    let spacer = flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
    Cell {
        c: if spacer || flags.contains(Flags::HIDDEN) || cell.c == '\t' {
            ' '
        } else {
            cell.c
        },
        fg,
        bg,
        bold: flags.contains(Flags::BOLD),
        italic: flags.contains(Flags::ITALIC),
        dim: flags.contains(Flags::DIM) || is_dim(cell.fg),
        underline: flags.intersects(Flags::ALL_UNDERLINES),
        strike: flags.contains(Flags::STRIKEOUT),
        wide: flags.contains(Flags::WIDE_CHAR),
    }
}

fn is_dim(color: Color) -> bool {
    matches!(color, Color::Named(n) if (NamedColor::DimBlack as usize..=NamedColor::DimForeground as usize).contains(&(n as usize)) && n != NamedColor::BrightForeground)
}

fn paint(color: Color, colors: &Colors) -> Paint {
    let index = match color {
        Color::Spec(rgb) => return Paint::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => i as usize,
        Color::Named(named) => match named {
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground => {
                return override_or(colors, NamedColor::Foreground as usize, Paint::Foreground);
            }
            NamedColor::Background => {
                return override_or(colors, named as usize, Paint::Background);
            }
            NamedColor::Cursor => return Paint::Foreground,
            // Dim colours are the normal ones drawn dim.
            n if n as usize >= NamedColor::DimBlack as usize => {
                n as usize - NamedColor::DimBlack as usize
            }
            n => n as usize,
        },
    };
    let fallback = match index {
        0..16 => Paint::Ansi(index as u8),
        16..232 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Paint::Rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => {
            let v = (8 + (index - 232) * 10) as u8;
            Paint::Rgb(v, v, v)
        }
    };
    override_or(colors, index, fallback)
}

/// A program may redefine a colour (OSC 4, 10, 11).
fn override_or(colors: &Colors, index: usize, fallback: Paint) -> Paint {
    match colors[index] {
        Some(rgb) => Paint::Rgb(rgb.r, rgb.g, rgb.b),
        None => fallback,
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::term::color::Colors;

    use super::*;

    #[test]
    fn the_256_colour_cube_and_greys_resolve_to_rgb() {
        let colors = Colors::default();
        assert_eq!(paint(Color::Indexed(1), &colors), Paint::Ansi(1));
        assert_eq!(paint(Color::Indexed(16), &colors), Paint::Rgb(0, 0, 0));
        assert_eq!(
            paint(Color::Indexed(231), &colors),
            Paint::Rgb(255, 255, 255)
        );
        assert_eq!(paint(Color::Indexed(232), &colors), Paint::Rgb(8, 8, 8));
        assert_eq!(
            paint(Color::Named(NamedColor::BrightRed), &colors),
            Paint::Ansi(9)
        );
        assert_eq!(
            paint(Color::Named(NamedColor::DimGreen), &colors),
            Paint::Ansi(2)
        );
        assert!(is_dim(Color::Named(NamedColor::DimGreen)));
        assert!(!is_dim(Color::Named(NamedColor::Green)));
    }
}

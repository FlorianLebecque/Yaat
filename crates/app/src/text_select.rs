//! Selecting rendered text (Markdown, agent transcripts): the GPUI side of
//! `scroll_core::text_select`. Each piece of text is drawn through
//! `Pieces::piece`, which records its layout as it is laid out, so a point
//! maps to a position, and paints the part of the selection that falls on
//! it behind its glyphs, the way the editor paints its selections. The
//! selection's moving edge glides like the editor's caret.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, SharedString, TextLayout, Window, WrappedLineLayout, fill, point, px, size,
};
use scroll_core::text_select::{Break, Piece, PieceId, Row, Selection, row_spans};
use scroll_ui::{
    Theme,
    motion::{self, Glide},
};

use crate::{
    editor::{EditorSettings, motion_scale},
    registry,
};

/// A view's selectable text: the selection, and the pieces drawn last frame.
/// Shared by the view and the elements it draws.
#[derive(Clone)]
pub struct Selectable(Rc<RefCell<TextSelect>>);

pub struct TextSelect {
    pub selection: Option<Selection>,
    /// This frame's pieces, in document order.
    pieces: Vec<Drawn>,
    focus: FocusHandle,
    /// The selection's head edge: x in window pixels, y in content pixels
    /// (window y plus the scroll offset). None: it lands where it is next.
    head: Option<[Glide; 2]>,
    glide_frame: Option<Instant>,
    /// The scroll offset of the frame drawn last.
    offset: f32,
}

/// A piece as drawn: its text, its layout, and its bounds once laid out.
struct Drawn {
    piece: Piece<SharedString>,
    layout: TextLayout,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Selectable {
    pub fn new(cx: &mut App) -> Self {
        Self(Rc::new(RefCell::new(TextSelect {
            selection: None,
            pieces: Vec::new(),
            focus: cx.focus_handle(),
            head: None,
            glide_frame: None,
            offset: 0.,
        })))
    }

    /// Starts a frame scrolled to `offset` in a view `height` tall: glides
    /// the head toward where the last frame drew it, then forgets the last
    /// frame's pieces. Asks for frames while the head moves.
    pub fn begin_frame(&self, offset: f32, height: f32, window: &mut Window, cx: &App) {
        let mut s = self.0.borrow_mut();
        let target = s.selection.filter(|sel| !sel.is_empty()).and_then(|sel| {
            let d = s.pieces.iter().find(|d| d.piece.id == sel.head.piece)?;
            d.bounds.get()?;
            let p = d.layout.position_for_index(sel.head.offset.min(d.piece.text.len()))?;
            Some((p.x.as_f32(), p.y.as_f32() + s.offset))
        });
        let now = Instant::now();
        match target {
            None => {
                s.head = None;
                s.glide_frame = None;
            }
            Some(to) => {
                let scale = motion_scale(&registry::settings::<EditorSettings>(cx, None), cx);
                let dt = s.glide_frame.map_or(0., |t| (now - t).as_secs_f32().min(0.05));
                let g = s.head.get_or_insert_with(|| [Glide::new(to.0), Glide::new(to.1)]);
                if motion::glide_caret(g, to, dt, motion::CARET_TAU * scale, height, scale == 0.) {
                    s.glide_frame = Some(now);
                    window.request_animation_frame();
                } else {
                    s.glide_frame = None;
                }
            }
        }
        s.offset = offset;
        s.pieces.clear();
    }

    /// Hands out piece ids for `group` (a message, a document), in the
    /// order its pieces are drawn.
    pub fn group(&self, group: u64) -> Pieces {
        Pieces { select: self.clone(), group, next: Cell::new(0) }
    }
}

/// Piece ids for one group, handed out in drawing (document) order.
pub struct Pieces {
    select: Selectable,
    group: u64,
    next: Cell<u32>,
}

impl Pieces {
    /// `child`, the element that draws `text` with `layout` (a `StyledText`,
    /// or an `InteractiveText` around it), as a selectable piece. `brk`: how
    /// it joins the piece before it when copied; `lead`: what leads it then.
    pub fn piece(
        &self,
        text: SharedString,
        layout: TextLayout,
        brk: Break,
        lead: Option<String>,
        child: impl IntoElement,
    ) -> AnyElement {
        let id = PieceId { group: self.group, index: self.next.get() };
        self.next.set(id.index + 1);
        let bounds = Rc::new(Cell::new(None));
        self.select.0.borrow_mut().pieces.push(Drawn {
            piece: Piece { id, text, brk, lead },
            layout: layout.clone(),
            bounds: bounds.clone(),
        });
        PieceElement { child: child.into_any_element(), id, layout, bounds, select: self.select.clone() }
            .into_any_element()
    }
}

/// One visual row of a piece: its bytes and where it is drawn.
struct RowAt {
    row: Row,
    /// The logical line it is part of, and where that line starts in the piece.
    line: Arc<WrappedLineLayout>,
    line_start: usize,
    /// The row's first x in its unwrapped line, and its top within the piece.
    start_x: Pixels,
    y: Pixels,
}

impl RowAt {
    /// The x of byte `i` of the piece (on this row), from the piece's left.
    fn x(&self, i: usize) -> Pixels {
        self.line.unwrapped_layout.x_for_index(i - self.line_start) - self.start_x
    }
}

/// A laid-out piece's rows: each line of its text, split where it wraps.
fn rows(layout: &TextLayout) -> Vec<RowAt> {
    let line_h = layout.line_height();
    let mut out = Vec::new();
    let (mut line_start, mut y) = (0, px(0.));
    for line in layout.line_layouts() {
        let unwrapped = &line.unwrapped_layout;
        let wraps: Vec<usize> = line
            .wrap_boundaries()
            .iter()
            .map(|b| unwrapped.runs[b.run_ix].glyphs[b.glyph_ix].index)
            .collect();
        let mut from = 0;
        for (i, end) in wraps.iter().copied().chain([line.len()]).enumerate() {
            out.push(RowAt {
                row: Row { range: line_start + from..line_start + end, hard: i == wraps.len() },
                line: line.clone(),
                line_start,
                start_x: unwrapped.x_for_index(from),
                y,
            });
            from = end;
            y += line_h;
        }
        line_start += line.len() + 1;
    }
    out
}

/// A piece's text element, wrapped: records its bounds once laid out, and
/// paints the selection behind it.
struct PieceElement {
    child: AnyElement,
    id: PieceId,
    layout: TextLayout,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    select: Selectable,
}

impl Element for PieceElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.prepaint(window, cx);
        self.bounds.set(Some(bounds));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.paint_selection(bounds, window, cx);
        self.child.paint(window, cx);
    }
}

impl PieceElement {
    /// The selected part of this piece, row by row, as the editor draws a
    /// selection: one fill per row, half a space more where it takes a line
    /// break, the edge at the head following its glide once on its row.
    fn paint_selection(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &App) {
        let s = self.select.0.borrow();
        let len = self.layout.len();
        let Some(sel) = s.selection else { return };
        let Some((range, past_end)) = sel.within(self.id, len) else { return };
        let t = cx.global::<Theme>();
        let color = if s.focus.is_focused(window) { t.accent_fill_strong } else { t.accent_fill };
        let line_h = self.layout.line_height();
        let rows = rows(&self.layout);
        // The head's row: the first that reaches it, as `position_for_index` places it.
        let head_row = (sel.head.piece == self.id)
            .then(|| rows.iter().position(|r| sel.head.offset <= r.row.range.end))
            .flatten();
        let glide = s.head.filter(|g| (g[1].value - g[1].target).abs() < 0.5).map(|g| px(g[0].value) - bounds.left());
        for (i, span, past) in row_spans(&rows.iter().map(|r| r.row.clone()).collect::<Vec<_>>(), range, past_end) {
            let r = &rows[i];
            let (mut left, mut right) = (r.x(span.start), r.x(span.end));
            if let (Some(gx), true) = (glide, head_row == Some(i)) {
                if sel.head == sel.end() { right = gx } else { left = gx }
            }
            let right = right.max(left) + if past { r.line.font_size() * 0.3 } else { px(0.) };
            let origin = bounds.origin + point(left, r.y);
            window.paint_quad(fill(Bounds { origin, size: size(right - left, line_h) }, color));
        }
    }
}

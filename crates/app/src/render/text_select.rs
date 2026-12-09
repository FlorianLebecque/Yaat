//! Selecting rendered text (Markdown, agent transcripts): the GPUI side of
//! `yaat_core::rendered::text_select`. Each piece of text is drawn through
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
    AnyElement, App, Bounds, ClipboardItem, CursorStyle, DispatchPhase, Element, ElementId, EntityId, FocusHandle, GlobalElementId,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, Styled, StyledText, TextLayout, Window, WrappedLineLayout, canvas,
    fill, point, px, size,
};
use yaat_core::rendered::text_select::{
    Break, Piece, PieceId, Pos, Row, Selection, Unit, copy_text, extend, row_spans, select_all, unit_at,
};
use yaat_ui::{
    Theme,
    components::ScrollArea,
    motion::{self, Glide},
};

use crate::{
    editor::{EditorSettings, motion_scale},
    shell::registry::{self, Module, Registry},
};

/// The GPUI key context of selectable text that has the focus.
const KEY_CONTEXT: &str = "TextSelect";

pub struct TextSelectModule;

impl Module for TextSelectModule {
    fn register(&self, r: &mut Registry) {
        // On the text right-clicked, else the selectable text last pressed
        // (the keys reach these only while it has the focus).
        r.command("text.copy", "Copy", |w, _, cx| {
            if let Some(s) = w.text_target(cx) {
                s.copy(cx);
            }
        })
        .key("ctrl-c")
        .key_context(KEY_CONTEXT)
        .when("text.selection");
        r.command("text.select_all", "Select All", |w, window, cx| {
            if let Some(s) = w.text_target(cx) {
                s.select_all(window, cx);
            }
        })
        .key("ctrl-a")
        .key_context(KEY_CONTEXT)
        .when("text.selectable");
        r.menu_command("text", "text.copy").group("1_copy").order(0);
        r.menu_command("text", "text.select_all").group("1_copy").order(1);
    }
}

/// The selectable text pressed last: what Copy and Select All act on.
#[derive(Default)]
struct Active(Option<std::rc::Weak<RefCell<TextSelect>>>);

impl gpui::Global for Active {}

/// The selectable text pressed last, if its view is still there.
pub fn active(cx: &App) -> Option<Selectable> {
    cx.try_global::<Active>()?.0.as_ref()?.upgrade().map(Selectable)
}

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
    /// The button is held: the span the drag started from, and its unit.
    drag: Option<((Pos, Pos), Unit)>,
    /// Where the pointer is while dragging, and the selectable area's bounds.
    pointer: Point<Pixels>,
    area: Bounds<Pixels>,
    /// The last frame the view scrolled for a drag past its edge.
    edge_frame: Option<Instant>,
    /// The view that draws it, to redraw when it changes.
    view: Option<EntityId>,
}

/// Dragging past the top or bottom scrolls this many pixels a second for
/// each pixel past the edge...
const EDGE_SCROLL: f32 = 12.;
/// ...up to this many.
const EDGE_SCROLL_MAX: f32 = 3000.;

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
            drag: None,
            pointer: Point::default(),
            area: Bounds::default(),
            edge_frame: None,
            view: None,
        })))
    }

    /// The focus it takes once something is selected; track it, with
    /// `key_context`, on the element around the text.
    pub fn focus_handle(&self) -> FocusHandle {
        self.0.borrow().focus.clone()
    }

    pub fn key_context(&self) -> &'static str {
        KEY_CONTEXT
    }

    /// The view that draws it.
    pub fn view(&self) -> Option<EntityId> {
        self.0.borrow().view
    }

    /// Puts the selection, as plain text, on the clipboard.
    pub fn copy(&self, cx: &mut App) {
        let s = self.0.borrow();
        let Some(sel) = s.selection.filter(|s| !s.is_empty()) else { return };
        let text = copy_text(&s.pieces(), &sel);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Selects every piece drawn, and takes the focus.
    pub fn select_all(&self, window: &mut Window, cx: &mut App) {
        let (focus, view) = {
            let mut s = self.0.borrow_mut();
            s.selection = select_all(&s.pieces());
            (s.focus.clone(), s.view)
        };
        window.focus(&focus, cx);
        if let Some(view) = view {
            cx.notify(view);
        }
    }

    /// While a drag is held past the area's top or bottom, scrolls `scroll`
    /// toward it, faster the farther out, and carries the selection along.
    /// Call before `begin_frame`. Returns how far it scrolled (negative: up).
    pub fn edge_scroll(&self, scroll: &mut ScrollArea, window: &mut Window) -> f32 {
        let (pointer, area, dragging) = {
            let s = self.0.borrow();
            (s.pointer, s.area, s.drag.is_some())
        };
        let past = if pointer.y < area.top() {
            pointer.y - area.top()
        } else if pointer.y > area.bottom() {
            pointer.y - area.bottom()
        } else {
            px(0.)
        };
        let now = Instant::now();
        if !dragging || past == px(0.) {
            self.0.borrow_mut().edge_frame = None;
            return 0.;
        }
        // What is under the pointer now, as drawn, before the content moves.
        self.drag_to(pointer);
        let dt = self.0.borrow().edge_frame.map_or(1. / 60., |t| (now - t).as_secs_f32().min(0.05));
        self.0.borrow_mut().edge_frame = Some(now);
        let speed = (past.as_f32() * EDGE_SCROLL).clamp(-EDGE_SCROLL_MAX, EDGE_SCROLL_MAX);
        let before = scroll.scroll.offset();
        scroll.scroll.jump_to(before + speed * dt);
        window.request_animation_frame();
        scroll.scroll.offset() - before
    }

    /// Something is selected (not just a caret).
    pub fn has_selection(&self) -> bool {
        self.0.borrow().selection.is_some_and(|s| !s.is_empty())
    }

    /// The button went down at `p` (window coordinates), the `clicks`th
    /// time in a row: a selection starts there, of the word on a double
    /// click, of the whole piece (a paragraph, a code line) on a triple one.
    /// With `shift`, the selection there is extended to it instead.
    fn press(&self, p: Point<Pixels>, clicks: usize, shift: bool) {
        let mut s = self.0.borrow_mut();
        // The drag starts here: the last drag's pointer, maybe past an edge
        // (or the default, above the area), would scroll the view at once.
        s.pointer = p;
        let Some(at) = s.position_at(p) else {
            s.selection = None;
            return;
        };
        if let Some(sel) = s.selection.filter(|_| shift && clicks == 1) {
            s.selection = Some(Selection { anchor: sel.anchor, head: at });
            s.drag = Some(((sel.anchor, sel.anchor), Unit::Char));
            return;
        }
        let unit = match clicks {
            0 | 1 => Unit::Char,
            2 => Unit::Word,
            _ => Unit::Piece,
        };
        let from = match s.pieces.iter().find(|d| d.piece.id == at.piece) {
            Some(d) => unit_at(&d.piece.text, at, unit),
            None => (at, at),
        };
        s.selection = Some(Selection { anchor: from.0, head: from.1 });
        s.drag = Some((from, unit));
    }

    /// The pointer moved to `p` with the button held: the selection follows.
    /// Returns whether it changed.
    fn drag_to(&self, p: Point<Pixels>) -> bool {
        let mut s = self.0.borrow_mut();
        let Some((from, unit)) = s.drag else { return false };
        s.pointer = p;
        let Some(at) = s.position_at(p) else { return false };
        let to = match s.pieces.iter().find(|d| d.piece.id == at.piece) {
            Some(d) => unit_at(&d.piece.text, at, unit),
            None => (at, at),
        };
        let next = Some(extend(from, to));
        let changed = s.selection != next;
        s.selection = next;
        changed
    }

    /// Mouse handling over the selectable area: an element filling it (put
    /// it in the area, absolutely placed). Presses inside start selections;
    /// drags go on anywhere in the window. `view` is notified as it changes.
    pub fn mouse_layer(&self, view: EntityId) -> impl IntoElement {
        self.0.borrow_mut().view = Some(view);
        let this = self.clone();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                this.0.borrow_mut().area = bounds;
                let (down, moved, up) = (this.clone(), this.clone(), this);
                window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                        return;
                    }
                    cx.set_global(Active(Some(Rc::downgrade(&down.0))));
                    match e.button {
                        MouseButton::Left => down.press(e.position, e.click_count, e.modifiers.shift),
                        // A right click keeps the selection, for the context menu's Copy.
                        MouseButton::Right => {
                            let focus = down.focus_handle();
                            window.focus(&focus, cx);
                        }
                        _ => return,
                    }
                    cx.notify(view);
                });
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || moved.0.borrow().drag.is_none() {
                        return;
                    }
                    // Released outside the window: the drag is over.
                    if e.pressed_button != Some(MouseButton::Left) {
                        moved.0.borrow_mut().drag = None;
                    } else if moved.drag_to(e.position) || !moved.0.borrow().area.contains(&e.position) {
                        // Past the edge: the view scrolls toward it.
                        cx.notify(view);
                    }
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || up.0.borrow_mut().drag.take().is_none() {
                        return;
                    }
                    // Something selected takes the keys, for Copy.
                    if up.has_selection() {
                        let focus = up.0.borrow().focus.clone();
                        window.focus(&focus, cx);
                    }
                    cx.notify(view);
                });
            },
        )
        .absolute()
        .size_full()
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

impl TextSelect {
    /// The pieces drawn, in document order.
    fn pieces(&self) -> Vec<Piece<SharedString>> {
        let mut out: Vec<_> = self.pieces.iter().map(|d| d.piece.clone()).collect();
        out.sort_by_key(|p| p.id);
        out
    }

    /// The position under `p` (window coordinates), as last drawn: in the
    /// piece whose rows span its height (the nearest sideways); between
    /// pieces, the start of the next one down; past them all, the end.
    fn position_at(&self, p: Point<Pixels>) -> Option<Pos> {
        let drawn: Vec<(&Drawn, Bounds<Pixels>)> = self.pieces.iter().filter_map(|d| Some((d, d.bounds.get()?))).collect();
        let aside = |b: &Bounds<Pixels>| (b.left() - p.x).max(p.x - b.right()).max(px(0.)).as_f32();
        let level = drawn
            .iter()
            .filter(|(_, b)| b.top() <= p.y && p.y < b.bottom())
            .min_by(|a, b| aside(&a.1).total_cmp(&aside(&b.1)));
        if let Some((d, b)) = level {
            let at = point(p.x.clamp(b.left(), b.right()), p.y);
            let (Ok(offset) | Err(offset)) = d.layout.index_for_position(at);
            return Some(Pos { piece: d.piece.id, offset: offset.min(d.piece.text.len()) });
        }
        let below = drawn.iter().filter(|(_, b)| b.top() > p.y).min_by(|a, b| a.1.top().as_f32().total_cmp(&b.1.top().as_f32()));
        match below {
            Some((d, _)) => Some(Pos { piece: d.piece.id, offset: 0 }),
            None => drawn
                .iter()
                .max_by(|a, b| a.1.bottom().as_f32().total_cmp(&b.1.bottom().as_f32()))
                .map(|(d, _)| Pos { piece: d.piece.id, offset: d.piece.text.len() }),
        }
    }
}

/// Piece ids for one group, handed out in drawing (document) order.
pub struct Pieces {
    select: Selectable,
    group: u64,
    next: Cell<u32>,
}

impl Pieces {
    pub fn selectable(&self) -> &Selectable {
        &self.select
    }

    /// Plain text, in the surrounding style, as a selectable piece.
    pub fn text(&self, text: impl Into<SharedString>, brk: Break) -> AnyElement {
        let text = text.into();
        let styled = StyledText::new(text.clone());
        let layout = styled.layout().clone();
        self.piece(text, layout, brk, None, styled)
    }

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
    type PrepaintState = gpui::Hitbox;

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
    ) -> gpui::Hitbox {
        // Under the text's own hitbox: a link's pointing hand wins over the I-beam.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        self.bounds.set(Some(bounds));
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut gpui::Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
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

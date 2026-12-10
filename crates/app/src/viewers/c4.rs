//! The C4 diagram tab (Stele: project/yaat/architecture/c4-diagrams): a
//! viewer for `.c4` files that draws the LikeC4 workspace the file belongs
//! to, one view at a time. Yaat parses, computes and lays views out itself
//! (`yaat_c4`, Graphviz `dot`); this tab draws the result, pans and zooms,
//! switches views, drills into an element's own view, and reloads when a
//! source changes on disk.

mod scene;

use yaat_ui::tracked::{display_text};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Instant, SystemTime},
};

use gpui::{
    App, Bounds, ClickEvent, Context, Entity, FontWeight, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, NavigationDirection,
    PinchEvent, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Subscription, Window, canvas, div, prelude::*, px,
};
use yaat_c4::{
    Model,
    layout::{Layout, Rect},
    view::{ComputedView, relation},
};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, button, button_base, line, wrapped},
    motion,
    menu::{At, MenuEvent, MenuRow, MenuStack},
    theme::{fonts, metrics, space},
};

use crate::{
    shell::registry::{Module, Registry},
    viewers::ViewerHost,
    render::zoom::{self, Camera, Link, Rig},
};
use scene::{EdgeDraw, Line, Look, NodeDraw, Shape};

pub struct C4Module;

impl Module for C4Module {
    fn register(&self, r: &mut Registry) {
        r.viewer("c4", "C4 Diagram", &["c4", "likec4"], false, |host, cx| cx.new(|cx| C4View::new(host, cx)).into());
        yaat_c4::tools::register(r.mcp());
        r.mcp().instruct(
            "`c4_open` shows a LikeC4 view to the user, in a C4 tab beside yours. Once you have written or changed views and \
             `c4_check` finds no problems, open the main one with `c4_open` so the user sees the diagram.",
        );
        r.agent_tool(
            "c4_open",
            "Show a LikeC4 view to the user: Yaat draws it in a C4 tab beside the agent's. It follows later edits of the .c4 files.",
            serde_json::json!({
                "type": "object",
                "required": ["view"],
                "properties": {
                    "view": { "type": "string", "description": "The view's id, from c4_views." },
                    "path": { "type": "string", "description": "A .c4 file or a folder of the workspace; without it, every LikeC4 workspace in the project." }
                }
            }),
            |call, w, _, cx| {
                let id = call.str("view")?;
                let file = yaat_c4::tools::view_file(call, id)?;
                let view = w.open_in_viewer_beside(&file, "c4", cx).and_then(|v| v.downcast::<C4View>().ok());
                let view = view.ok_or_else(|| format!("Yaat could not open {} in a C4 tab", file.display()))?;
                view.update(cx, |v, cx| v.reveal(id.to_string(), cx));
                Ok(format!("Showing view {id} to the user."))
            },
        );
    }
}

/// Below this zoom, descriptions are left out; below `TITLE_ZOOM`, all text.
const DETAIL_ZOOM: f32 = 0.32;
const TITLE_ZOOM: f32 = 0.12;
const HEADER_H: f32 = 36.;
/// How strongly the view a drill-down came from shows around it.
const GHOST: f32 = 0.32;
/// Space around a view's diagram inside the card it was opened from.
const FRAME_PAD: f32 = 36.;
/// Pixels one wheel line scrolls.
const SCROLL_LINE: f32 = 20.;
/// The views menu: its width and the height it scrolls past.
/// Height the problem list scrolls past.
const PROBLEMS_MAX_H: f32 = 160.;

// Diagram text and its boxes, at zoom 1 (scaled by the zoom).
/// An edge label's padding, corner radius, text size and line height.
const EDGE_LABEL_PAD_X: f32 = 6.;
const EDGE_LABEL_PAD_Y: f32 = 2.;
const EDGE_LABEL_RADIUS: f32 = 4.;
const EDGE_LABEL_SIZE: f32 = 13.;
const EDGE_LABEL_LINE: f32 = 18.;
/// A boundary box's title size.
const BOX_TITLE_SIZE: f32 = 12.;
/// A card's row gap and side padding.
const CARD_GAP: f32 = 5.;
const CARD_PAD_X: f32 = 18.;
/// A card's title size and line height.
const CARD_TITLE_SIZE: f32 = 19.;
const CARD_TITLE_LINE: f32 = 23.;
/// A card's `[technology]` size.
const CARD_TECH_SIZE: f32 = 12.;
/// A card's description size and line height.
const CARD_DESC_SIZE: f32 = 13.5;
const CARD_DESC_LINE: f32 = 18.;
/// A card's "open view ›" size.
const CARD_LINK_SIZE: f32 = 11.;

struct Shown {
    view: ComputedView,
    layout: Layout,
}

type Stamp = Vec<(PathBuf, Option<SystemTime>)>;

fn stamp_of(dir: &Path) -> Stamp {
    yaat_c4::sources(dir)
        .into_iter()
        .map(|p| {
            let modified = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
            (p, modified)
        })
        .collect()
}

/// The view a file opens on: the first declared in it, else `index`, else
/// the workspace's first.
fn initial_view(model: &Model, file: &Path) -> Option<String> {
    model
        .views
        .iter()
        .find(|v| model.files.get(v.source.file).is_some_and(|f| f == file))
        .or_else(|| model.view("index"))
        .or_else(|| model.views.first())
        .map(|v| v.id.clone())
}

/// Where drill-down came from: the view's id, its resting camera, and the
/// element whose card was clicked (`None`: chosen from the Views menu).
type Back = zoom::Back<String, String>;

/// A view switch waiting for the new view's layout.
enum Pending {
    /// A card of `old` was clicked: zoom into it.
    Drill { old: Arc<Shown>, cam: Camera, card: Rect },
    /// Back to the view a drill-down came from: zoom out of the card `via`.
    Back { old: Arc<Shown>, cam: Camera, to: Option<Camera>, via: Option<String> },
    /// Any other switch: crossfade.
    Fade { old: Arc<Shown>, cam: Camera },
}

/// The view that was on screen, fading out over the new one.
struct Leaving {
    shown: Arc<Shown>,
    /// Locked to the new view's camera (`Link::outer`), else where it was.
    place: Result<Link, Camera>,
    /// Drawn over the new view: Back, where it shrinks into a card of it.
    above: bool,
    /// Its card a drill-down zooms into: no text while the new view grows
    /// out of it.
    card: Option<usize>,
}

/// What a view switch draws along with the camera.
#[derive(Default)]
struct Swap {
    leaving: Option<Leaving>,
    /// The new view's card that Back shrinks into: its text waits until the
    /// old view has gone.
    card: Option<usize>,
}

/// What the views list shows: each view's id and title, and the one shown.
type ViewsShown = (Vec<(String, String)>, Option<String>);

pub struct C4View {
    host: ViewerHost,
    theme: Theme,
    workspace: PathBuf,
    model: Option<Arc<Model>>,
    stamp: Stamp,
    /// The folders a source could be in, watched for changes.
    folders: Vec<PathBuf>,
    watch: Option<crate::shell::watch::Watch>,
    reloading: bool,
    /// Bumped by every reload: layouts of an older model are dropped.
    generation: u64,
    /// The view on screen (or being laid out).
    current: Option<String>,
    shown: Option<Arc<Shown>>,
    /// Laid-out views of this model, by id.
    cache: HashMap<String, Arc<Shown>>,
    /// Views being laid out ahead of a click.
    prefetching: HashSet<String>,
    /// Why the current view cannot be drawn.
    error: Option<String>,
    laying_out: bool,
    back: Vec<Back>,
    /// The camera and the view switch under way.
    rig: Rig<Swap>,
    pending: Option<Pending>,
    /// The canvas's window bounds, from its last paint.
    canvas: Rc<Cell<Bounds<Pixels>>>,
    pan_from: Option<Point<Pixels>>,
    panned: bool,
    /// The views list (the shared menu), and what its rows read: the views
    /// by id and title, and the one shown.
    views_menu: Entity<MenuStack>,
    views: Rc<RefCell<ViewsShown>>,
    _views_events: Subscription,
    problems_open: bool,
    hovered: Option<usize>,
}

/// The space a view's diagram fills inside the card it was opened from.
fn frame(layout: &Layout) -> Rect {
    Rect { x: -FRAME_PAD, y: -FRAME_PAD, w: layout.width + 2. * FRAME_PAD, h: layout.height + 2. * FRAME_PAD }
}

fn lay_out(model: &Model, id: &str) -> Result<Arc<Shown>, String> {
    let view = yaat_c4::view::compute(model, id).ok_or_else(|| format!("No view {id}."))?;
    let layout = yaat_c4::layout::layout(&view).map_err(|e| e.to_string())?;
    Ok(Arc::new(Shown { view, layout }))
}

impl C4View {
    pub fn new(host: ViewerHost, cx: &mut Context<Self>) -> Self {
        let workspace = yaat_c4::workspace_of(&host.path);
        let views: Rc<RefCell<ViewsShown>> = Rc::default();
        let rows = views.clone();
        let views_menu = cx.new(|cx| {
            MenuStack::new(
                move |_, _| {
                    let (list, current) = &*rows.borrow();
                    let row = |(id, title): &(String, String)| {
                        let mark = if current.as_ref() == Some(id) { format!("{id} ✓") } else { id.clone() };
                        MenuRow::new(title.clone()).keys(Some(mark))
                    };
                    vec![list.iter().map(row).collect()]
                },
                cx,
            )
        });
        let views_events = cx.subscribe(&views_menu, |this: &mut Self, _, event, cx| {
            if let MenuEvent::Chosen { row, .. } = event {
                let id = this.views.borrow().0.get(*row).map(|(id, _)| id.clone());
                if let Some(id) = id {
                    this.open(id, None, cx);
                }
            }
        });
        let mut this = Self {
            theme: host.theme,
            host,
            workspace,
            model: None,
            stamp: Vec::new(),
            folders: Vec::new(),
            watch: None,
            reloading: false,
            generation: 0,
            current: None,
            shown: None,
            cache: HashMap::new(),
            prefetching: HashSet::new(),
            error: None,
            laying_out: false,
            back: Vec::new(),
            rig: Rig::default(),
            pending: None,
            canvas: Rc::new(Cell::new(Bounds::default())),
            pan_from: None,
            panned: false,
            views_menu,
            views,
            _views_events: views_events,
            problems_open: false,
            hovered: None,
        };
        this.reload(cx);
        this.watch(cx);
        this
    }

    /// Reads every source of the workspace again and redraws the current
    /// view (or the file's first one), keeping the camera.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.reloading = true;
        let dir = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let (model, stamp, folders) = cx
                .background_executor()
                .spawn(async move { (yaat_c4::load(&dir), stamp_of(&dir), yaat_c4::folders(&dir)) })
                .await;
            this.update(cx, |this, cx| {
                this.reloading = false;
                this.stamp = stamp;
                this.set_folders(folders);
                this.generation += 1;
                this.cache.clear();
                this.prefetching.clear();
                let model = Arc::new(model);
                let id = this
                    .current
                    .clone()
                    .filter(|id| model.view(id).is_some())
                    .or_else(|| initial_view(&model, &this.host.path));
                this.model = Some(model);
                match id {
                    Some(id) => {
                        let same = this.current.as_ref() == Some(&id);
                        this.show(id, same, cx);
                    }
                    None => {
                        this.shown = None;
                        this.error = Some("This LikeC4 workspace has no views.".into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Watches the folders sources live in; on a change there, reloads when
    /// a source changed, appeared or went away, whoever wrote it.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let watch = crate::shell::watch::watch(cx, |this: &mut Self, _| this.folders.clone(), |this, cx| this.check(cx));
        self.watch = Some(watch);
    }

    /// Reads the sources' times (and the folders, a new one may hold the next
    /// source) off the UI thread; reloads when a source changed.
    fn check(&mut self, cx: &mut Context<Self>) {
        let dir = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let (stamp, folders) =
                cx.background_executor().spawn(async move { (stamp_of(&dir), yaat_c4::folders(&dir)) }).await;
            this.update(cx, |this, cx| {
                this.set_folders(folders);
                if !this.reloading && this.stamp != stamp {
                    this.reload(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn set_folders(&mut self, folders: Vec<PathBuf>) {
        if self.folders != folders {
            self.folders = folders;
            if let Some(watch) = &self.watch {
                watch.resync();
            }
        }
    }

    /// Shows view `id`: from the cache, else computed and laid out in the
    /// background while the old view stays. `keep_camera`: the same view
    /// again (a reload).
    fn show(&mut self, id: String, keep_camera: bool, cx: &mut Context<Self>) {
        self.current = Some(id.clone());
        self.views_menu.update(cx, |m, cx| m.close(cx));
        self.hovered = None;
        if let Some(shown) = self.cache.get(&id).cloned() {
            self.set_shown(Ok(shown), keep_camera, cx);
            return;
        }
        let Some(model) = self.model.clone() else { return };
        self.laying_out = true;
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let want = id.clone();
            let result = cx.background_executor().spawn(async move { lay_out(&model, &want) }).await;
            this.update(cx, |this, cx| {
                // A later choice or a reload wins over this one.
                if this.current.as_ref() != Some(&id) || this.generation != generation {
                    return;
                }
                this.laying_out = false;
                if let Ok(shown) = &result {
                    this.cache.insert(id, shown.clone());
                }
                this.set_shown(result, keep_camera, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn set_shown(&mut self, result: Result<Arc<Shown>, String>, keep_camera: bool, cx: &mut Context<Self>) {
        match result {
            Ok(shown) => {
                self.host.set_title(shown.view.title.clone(), cx);
                self.shown = Some(shown.clone());
                self.error = None;
                self.begin(shown, keep_camera);
                self.prefetch(cx);
            }
            Err(e) => {
                self.pending = None;
                self.shown = None;
                self.error = Some(e);
            }
        }
        cx.notify();
    }

    /// Places the camera for a view just shown and starts its transition.
    fn begin(&mut self, shown: Arc<Shown>, keep_camera: bool) {
        let size = self.canvas.get().size;
        let (w, h) = (size.width.as_f32(), size.height.as_f32());
        let pending = self.pending.take();
        if keep_camera && pending.is_none() {
            return;
        }
        if w <= 0. {
            self.rig.reset();
            return;
        }
        let fit = Camera::fit(shown.layout.width, shown.layout.height, w, h);
        let fade = |old, cam| Leaving { shown: old, place: Err(cam), above: false, card: None };
        let (start, target, duration, leaving, card) = match pending {
            Some(Pending::Drill { old, cam, card }) => {
                let i = old.layout.nodes.iter().position(|r| *r == card);
                let link = Link::card(card, frame(&shown.layout));
                let leaving = Leaving { shown: old, place: Ok(link), above: false, card: i };
                (Some(link.inner(cam)), fit, zoom::ZOOM_IN, Some(leaving), None)
            }
            Some(Pending::Back { old, cam, to, via }) => {
                let i = via.and_then(|fqn| shown.view.nodes.iter().position(|n| n.fqn == fqn));
                let to = to.unwrap_or(fit);
                match i {
                    Some(i) => {
                        let link = Link::card(shown.layout.nodes[i], frame(&old.layout));
                        let leaving = Leaving { shown: old, place: Ok(link.inverse()), above: true, card: None };
                        (Some(link.outer(cam)), to, zoom::ZOOM_OUT, Some(leaving), Some(i))
                    }
                    None => (None, to, zoom::CROSSFADE, Some(fade(old, cam)), None),
                }
            }
            Some(Pending::Fade { old, cam }) => (None, fit, zoom::CROSSFADE, Some(fade(old, cam)), None),
            None => (None, fit, motion::OPEN, None, None),
        };
        self.rig.start(start, target, duration, Swap { leaving, card }, Instant::now());
    }

    /// Lays out, in the background, the views a click here can open: the
    /// cards' own views and the one Back returns to (its ghost too).
    fn prefetch(&mut self, cx: &mut Context<Self>) {
        let (Some(model), Some(shown)) = (self.model.clone(), self.shown.clone()) else { return };
        let ids: Vec<String> = shown
            .view
            .nodes
            .iter()
            .filter_map(|n| n.navigate_to.clone())
            .chain(self.back.last().map(|b| b.view.clone()))
            .filter(|id| !self.cache.contains_key(id) && !self.prefetching.contains(id))
            .collect();
        for id in ids {
            self.prefetching.insert(id.clone());
            let (model, generation) = (model.clone(), self.generation);
            cx.spawn(async move |this, cx| {
                let want = id.clone();
                let result = cx.background_executor().spawn(async move { lay_out(&model, &want) }).await;
                this.update(cx, |this, cx| {
                    if this.generation != generation {
                        return;
                    }
                    this.prefetching.remove(&id);
                    if let Ok(shown) = result {
                        this.cache.insert(id, shown);
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// Opens view `id`, remembering where it came from. `via`: the node
    /// clicked in the current view, which the new view zooms out of.
    fn open(&mut self, id: String, via: Option<usize>, cx: &mut Context<Self>) {
        if let Some(current) = self.current.clone() {
            if current == id {
                return;
            }
            let fqn = via.and_then(|i| self.shown.as_ref().and_then(|s| s.view.nodes.get(i)).map(|n| n.fqn.clone()));
            self.back.push(Back { view: current, camera: self.rig.target, via: fqn });
        }
        if let (Some(old), Some(cam)) = (self.shown.clone(), self.rig.cam) {
            self.pending = Some(match via {
                Some(i) => Pending::Drill { card: old.layout.nodes[i], old, cam },
                None => Pending::Fade { old, cam },
            });
        }
        self.show(id, false, cx);
    }

    /// Shows view `id` as if chosen from the Views menu; before the model
    /// has loaded, it is the view shown first.
    pub(crate) fn reveal(&mut self, id: String, cx: &mut Context<Self>) {
        if self.model.is_some() {
            self.open(id, None, cx);
        } else {
            self.current = Some(id);
        }
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some(back) = self.back.pop() else { return };
        if let (Some(old), Some(cam)) = (self.shown.clone(), self.rig.cam) {
            self.pending = Some(Pending::Back { old, cam, to: back.camera, via: back.via });
        }
        self.show(back.view, false, cx);
    }

    /// The view a drill-down came from, the card clicked in it, and how this
    /// view sits in that card.
    fn ghost(&self, shown: &Shown) -> Option<(Arc<Shown>, usize, Link)> {
        let back = self.back.last()?;
        let fqn = back.via.as_ref()?;
        let parent = self.cache.get(&back.view)?;
        let i = parent.view.nodes.iter().position(|n| &n.fqn == fqn)?;
        Some((parent.clone(), i, Link::card(parent.layout.nodes[i], frame(&shown.layout))))
    }

    /// The canvas size and the cursor relative to it.
    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let b = self.canvas.get();
        ((position.x - b.origin.x).as_f32(), (position.y - b.origin.y).as_f32())
    }

    /// Zooms about `anchor` (the canvas centre if `None`). `at_once`: input
    /// that already moves smoothly (trackpad, pinch); else the camera glides.
    fn zoom_by(&mut self, factor: f32, anchor: Option<(f32, f32)>, at_once: bool, cx: &mut Context<Self>) {
        let b = self.canvas.get();
        let (ax, ay) = anchor.unwrap_or((b.size.width.as_f32() / 2., b.size.height.as_f32() / 2.));
        if self.rig.zoom_by(factor, ax, ay, at_once) {
            cx.notify();
        }
    }

    /// Pans by (dx, dy). `at_once`: a drag or a trackpad; else (wheel
    /// notches) the camera glides there.
    fn pan(&mut self, dx: f32, dy: f32, at_once: bool, cx: &mut Context<Self>) {
        if self.rig.pan(dx, dy, at_once) {
            cx.notify();
        }
    }

    fn fit(&mut self, cx: &mut Context<Self>) {
        self.rig.target = None;
        self.rig.steer();
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(SCROLL_LINE));
        let (dx, dy) = (delta.x.as_f32(), delta.y.as_f32());
        let smooth = matches!(event.delta, ScrollDelta::Pixels(_));
        if event.modifiers.control || event.modifiers.platform {
            let anchor = self.local(event.position);
            self.zoom_by((dy * 0.002).exp(), Some(anchor), smooth, cx);
        } else {
            self.pan(dx, dy, smooth, cx);
        }
    }

    fn on_pinch(&mut self, event: &PinchEvent, cx: &mut Context<Self>) {
        let anchor = self.local(event.position);
        self.zoom_by(1. + event.delta, Some(anchor), true, cx);
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent) {
        self.pan_from = Some(event.position);
        self.panned = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (Some(from), Some(MouseButton::Left)) = (self.pan_from, event.pressed_button) else {
            self.pan_from = None;
            return;
        };
        let (dx, dy) = ((event.position.x - from.x).as_f32(), (event.position.y - from.y).as_f32());
        if !self.panned && dx.abs() + dy.abs() < 4. {
            return;
        }
        self.panned = true;
        self.pan_from = Some(event.position);
        self.pan(dx, dy, true, cx);
    }

    fn end_pan(&mut self) {
        self.pan_from = None;
    }

    /// Advances the camera and the transition by one frame. Returns true
    /// while anything still moves.
    fn animate(&mut self) -> bool {
        let size = self.canvas.get().size;
        let fit = self
            .shown
            .as_ref()
            .filter(|_| size.width.as_f32() > 0.)
            .map(|s| Camera::fit(s.layout.width, s.layout.height, size.width.as_f32(), size.height.as_f32()));
        self.rig.step(Instant::now(), fit)
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let button = |id: &'static str, label: &'static str| button(&t, id, ButtonKind::Ghost, ButtonSize::Small, label);
        let title: SharedString = match (&self.shown, &self.current) {
            (Some(s), _) => s.view.title.clone().into(),
            (None, Some(id)) => id.clone().into(),
            _ => "".into(),
        };
        let problems = self.model.as_ref().map_or(0, |m| m.problems.len());
        div()
            .flex_none()
            .h(px(HEADER_H))
            .flex()
            .items_center()
            .gap(px(space::S6))
            .px(px(metrics::GAP))
            .border_b_1()
            .border_color(t.hairline)
            .font_family(t.style.font_ui)
            .text_size(px(fonts::SECONDARY))
            .when(!self.back.is_empty(), |d| {
                d.child(button("c4-back", "‹ Back").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.go_back(cx))))
            })
            .child(line(display_text(&t, title)).font_family(t.style.font_display).text_color(t.text).font_weight(FontWeight::MEDIUM))
            .when(self.laying_out || self.reloading, |d| d.child(div().text_color(t.text_faint).child("laying out…")))
            .child(div().flex_1())
            .when(problems > 0, |d| {
                let label = format!("{problems} problem{}", if problems == 1 { "" } else { "s" });
                d.child(
                    button_base(&t, "c4-problems", ButtonKind::Ghost, ButtonSize::Small)
                        .text_color(t.origin.agent)
                        .child(label)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.problems_open = !this.problems_open;
                            cx.notify();
                        })),
                )
            })
            .child(button("c4-views", "Views ▾").on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                let at = window.mouse_position();
                this.views_menu.update(cx, |m, cx| if m.is_open() { m.close(cx) } else { m.open("c4-views", At::Point(at), cx) });
            })))
            .child(button("c4-zoom-out", "−").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_by(1. / 1.25, None, false, cx))))
            .child(button("c4-fit", "Fit").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.fit(cx))))
            .child(button("c4-zoom-in", "+").on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.zoom_by(1.25, None, false, cx))))
    }

    fn render_problems(&self) -> impl IntoElement {
        let t = self.theme;
        let rows: Vec<String> = self
            .model
            .as_ref()
            .map(|m| {
                m.problems
                    .iter()
                    .map(|p| {
                        let file = m.files.get(p.source.file).map(|f| f.strip_prefix(&self.workspace).unwrap_or(f).display().to_string());
                        match file {
                            Some(f) => format!("{f}:{}  {}", p.source.line, p.message),
                            None => p.message.clone(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        div()
            .id("c4-problem-list")
            .flex_none()
            .max_h(px(PROBLEMS_MAX_H))
            .overflow_y_scroll()
            .px(px(metrics::GAP * 1.5))
            .py(px(space::S6))
            .border_t_1()
            .border_color(t.hairline)
            .font_family(t.style.font_code)
            .text_size(px(fonts::SECONDARY))
            .text_color(t.text_muted)
            .children(rows.into_iter().map(|r| div().child(r)))
    }

    /// What `scene::paint` draws for `shown` under camera `cam`.
    fn draws(&self, shown: &Shown, cam: Camera, interactive: bool, zone: Option<usize>) -> (Vec<NodeDraw>, Vec<EdgeDraw>) {
        let (view, layout) = (&shown.view, &shown.layout);
        let model = self.model.as_ref();
        let custom = model.map(|m| m.colors.clone()).unwrap_or_default();
        let nodes = view
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| NodeDraw {
                rect: cam.rect(layout.nodes[i]),
                shape: Shape::of(&n.style),
                color: scene::color(&self.theme, n.style.color.as_deref(), &custom, "primary"),
                compound: !n.children.is_empty(),
                compound_alpha: n.style.opacity.unwrap_or(15) as f32 / 100. * 0.4,
                hovered: interactive && self.hovered == Some(i),
                zone: zone == Some(i),
            })
            .collect();
        let edges = view
            .edges
            .iter()
            .zip(&layout.edges)
            .map(|(e, path)| {
                let style = &e.style;
                let first = e.relations.first().and_then(|r| model.map(|m| relation(m, *r).style.clone()));
                let style = if style.color.is_some() || style.line.is_some() { style.clone() } else { first.unwrap_or_default() };
                EdgeDraw {
                    points: path.points.iter().map(|&(x, y)| cam.point(x, y)).collect(),
                    tip: path.end_tip.map(|(x, y)| cam.point(x, y)),
                    color: scene::color(&self.theme, style.color.as_deref(), &custom, "gray"),
                    line: Line::of(&style),
                    head: style.head.as_deref() != Some("none"),
                }
            })
            .collect();
        (nodes, edges)
    }

    /// The diagram: the view a drill-down came from as a ghost, the view
    /// leaving during a switch, and the current one, painted on one canvas;
    /// text and click targets as elements over it.
    fn render_diagram(&mut self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let t = self.theme;
        let backing = Hsla { a: 1., ..t.editor };
        let cell = self.canvas.clone();
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            if cell.get() != bounds {
                cell.set(bounds);
                window.refresh();
            }
        };
        let mut out: Vec<gpui::AnyElement> = Vec::new();
        let (Some(shown), Some(cam)) = (self.shown.clone(), self.rig.cam) else {
            // Measure first; the camera fits on the next frame.
            out.push(canvas(measure, |_, _, _, _| {}).absolute().size_full().into_any_element());
            return out;
        };
        let p = self.rig.progress(Instant::now());
        // The new view fades in as it settles; the old one is gone by 60 %.
        let alpha_in = zoom::fade_in(p);
        let alpha_out = zoom::fade_out(p);

        let mut layers: Vec<(Vec<NodeDraw>, Vec<EdgeDraw>, f32, Look)> = Vec::new();
        if let Some((ghost, card, link)) = self.ghost(&shown) {
            let at = link.outer(cam);
            let (n, e) = self.draws(&ghost, at, false, Some(card));
            layers.push((n, e, at.zoom, Look { alpha: GHOST, ghost: true }));
        }
        let leaving = self.rig.transition.as_ref().and_then(|t| t.with.leaving.as_ref()).map(|l| {
            let at = match l.place {
                Ok(link) => link.outer(cam),
                Err(at) => at,
            };
            (l.shown.clone(), at, l.above, l.card)
        });
        let old_layer = leaving.as_ref().map(|(old, at, _, _)| {
            let (n, e) = self.draws(old, *at, false, None);
            (n, e, at.zoom, Look { alpha: alpha_out, ghost: false })
        });
        let (under, over) = if leaving.as_ref().is_some_and(|l| l.2) { (None, old_layer) } else { (old_layer, None) };
        layers.extend(under);
        let (n, e) = self.draws(&shown, cam, true, None);
        layers.push((n, e, cam.zoom, Look { alpha: alpha_in, ghost: false }));
        layers.extend(over);
        out.push(
            canvas(measure, move |bounds, _, window, _| {
                for (nodes, edges, zoom, look) in &layers {
                    scene::paint(nodes, edges, bounds.origin, *zoom, backing, *look, window);
                }
            })
            .absolute()
            .size_full()
            .into_any_element(),
        );
        // The card Back shrinks into shows its text once the old view has gone.
        let card = self.rig.transition.as_ref().and_then(|t| t.with.card).map(|i| (i, zoom::after_out(p)));
        let old_text = leaving.map(|(old, at, above, hide)| (above, self.render_text(&old, at, alpha_out, false, hide.map(|i| (i, 0.)), cx)));
        let new_text = self.render_text(&shown, cam, alpha_in, true, card, cx);
        match old_text {
            Some((true, old)) => out.extend(new_text.into_iter().chain(old)),
            Some((false, old)) => out.extend(old.into_iter().chain(new_text)),
            None => out.extend(new_text),
        }
        out
    }

    /// Edge labels and node text for `shown` under `cam`; with click and
    /// hover targets when `interactive`. `card`: one node whose text shows
    /// at its own strength (0 to 1, times `alpha`).
    fn render_text(
        &mut self,
        shown: &Shown,
        cam: Camera,
        alpha: f32,
        interactive: bool,
        card: Option<(usize, f32)>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let t = self.theme;
        let mut out: Vec<gpui::AnyElement> = Vec::new();
        let z = cam.zoom;
        if z < TITLE_ZOOM || alpha <= 0.01 {
            return out;
        }
        let (view, layout) = (&shown.view, &shown.layout);
        let custom = self.model.as_ref().map(|m| m.colors.clone()).unwrap_or_default();
        let colors: Vec<Hsla> = view.nodes.iter().map(|n| scene::color(&t, n.style.color.as_deref(), &custom, "primary")).collect();

        // Edge labels, centred on dot's label positions.
        for path in &layout.edges {
            let (Some((lx, ly)), false) = (path.label_at, path.label.is_empty()) else { continue };
            let (cx_, cy_) = cam.point(lx, ly);
            let (w, h) = (320. * z, (path.label.len() as f32 * 19. + 10.) * z);
            out.push(
                div()
                    .absolute()
                    .left(px(cx_ - w / 2.))
                    .top(px(cy_ - h / 2.))
                    .w(px(w))
                    .h(px(h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(alpha)
                    .child(
                        div()
                            .px(px(EDGE_LABEL_PAD_X * z))
                            .py(px(EDGE_LABEL_PAD_Y * z))
                            .rounded(px(EDGE_LABEL_RADIUS * z))
                            .bg(Hsla { a: 0.85, ..t.editor })
                            .text_size(px(EDGE_LABEL_SIZE * z))
                            .line_height(px(EDGE_LABEL_LINE * z))
                            .text_color(t.text_muted)
                            .flex()
                            .flex_col()
                            .items_center()
                            .children(path.label.iter().map(|l| div().whitespace_nowrap().child(l.clone()))),
                    )
                    .into_any_element(),
            );
        }

        for (i, n) in view.nodes.iter().enumerate() {
            let alpha = match card {
                Some((c, strength)) if c == i => alpha * strength,
                _ => alpha,
            };
            let r: Rect = cam.rect(layout.nodes[i]);
            let target = n.navigate_to.clone();
            let navigable = target.is_some();
            if !n.children.is_empty() {
                // A box: its title in the top-left corner.
                let title = div()
                    .absolute()
                    .left(px(r.x + 14. * z))
                    .top(px(r.y + 10. * z))
                    .text_size(px(BOX_TITLE_SIZE * z))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Hsla { a: 0.9, ..colors[i] })
                    .opacity(alpha)
                    .child(n.title.to_uppercase());
                out.push(if interactive && navigable {
                    let click = cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let (Some(id), false) = (target.clone(), this.panned) {
                            this.open(id, Some(i), cx);
                        }
                    });
                    title.id(("c4-box", i)).cursor_pointer().hover(|d| d.text_color(t.text)).on_click(click).into_any_element()
                } else {
                    title.into_any_element()
                });
                continue;
            }
            let inset = Shape::of(&n.style).top_inset();
            let card = div()
                .absolute()
                .left(px(r.x))
                .top(px(r.y))
                .w(px(r.w))
                .h(px(r.h))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(CARD_GAP * z))
                .px(px(CARD_PAD_X * z))
                .pt(px(inset * z))
                .overflow_hidden()
                .opacity(alpha)
                .child(
                    div()
                        .text_size(px(CARD_TITLE_SIZE * z))
                        .line_height(px(CARD_TITLE_LINE * z))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .text_center()
                        .line_clamp(2)
                        .child(n.title.clone()),
                )
                .when_some(n.technology.clone(), |d, tech| {
                    d.child(div().text_size(px(CARD_TECH_SIZE * z)).text_color(t.text_faint).text_center().child(format!("[{tech}]")))
                })
                .when(z >= DETAIL_ZOOM, |d| {
                    d.when_some(n.description.clone(), |d, desc| {
                        d.child(
                            div()
                                .text_size(px(CARD_DESC_SIZE * z))
                                .line_height(px(CARD_DESC_LINE * z))
                                .text_color(t.text_muted)
                                .text_center()
                                .line_clamp(4)
                                .child(desc.split_whitespace().collect::<Vec<_>>().join(" ")),
                        )
                    })
                })
                .when(navigable && z >= DETAIL_ZOOM, |d| {
                    d.child(div().text_size(px(CARD_LINK_SIZE * z)).text_color(t.text_muted).child("open view ›"))
                });
            if !interactive {
                out.push(card.into_any_element());
                continue;
            }
            let hover = cx.listener(move |this, hovered: &bool, _, cx| {
                let now = if *hovered { Some(i) } else { this.hovered.filter(|h| *h != i) };
                if this.hovered != now {
                    this.hovered = now;
                    cx.notify();
                }
            });
            let click = cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let (Some(id), false) = (target.clone(), this.panned) {
                    this.open(id, Some(i), cx);
                }
            });
            out.push(
                card.id(("c4-node", i)).on_hover(hover).when(navigable, |d| d.cursor_pointer().on_click(click)).into_any_element(),
            );
        }
        out
    }
}

impl Render for C4View {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // What the views list shows, as of now.
        *self.views.borrow_mut() = (
            self.model.as_ref().map(|m| m.views.iter().map(|v| (v.id.clone(), v.title.clone())).collect()).unwrap_or_default(),
            self.current.clone(),
        );
        self.theme = *cx.global::<Theme>();
        let t = self.theme;
        if self.animate() {
            window.request_animation_frame();
        }
        let message = match (&self.error, &self.shown) {
            (Some(e), _) => Some(e.clone()),
            (None, None) => Some("Reading the LikeC4 workspace…".into()),
            _ => None,
        };
        let diagram = self.render_diagram(cx);
        div()
            .id("c4-view")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(t.editor)
            .child(self.render_header(cx))
            .child(
                div()
                    .id("c4-canvas")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .overflow_hidden()
                    .font_family(t.style.font_ui)
                    .cursor_grab()
                    .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| this.on_scroll(e, cx)))
                    .on_pinch(cx.listener(|this, e: &PinchEvent, _, cx| this.on_pinch(e, cx)))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, _| this.on_mouse_down(e)))
                    .on_mouse_down(
                        MouseButton::Navigate(NavigationDirection::Back),
                        cx.listener(|this, _: &MouseDownEvent, _, cx| this.go_back(cx)),
                    )
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.on_mouse_move(e, cx)))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.end_pan()))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.end_pan()))
                    .children(diagram)
                    .when_some(message, |d, m| {
                        d.child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .p(px(metrics::GAP))
                                .text_size(px(fonts::BODY))
                                .text_color(t.text_muted)
                                .child(wrapped(m).flex_initial().text_center()),
                        )
                    }),
            )
            .when(self.problems_open, |d| d.child(self.render_problems()))
            .child(self.views_menu.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_on_the_files_first_view() {
        let dir = std::env::temp_dir().join(format!("yaat-c4view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.c4"), "model { x = el }\nviews { view index { include * } }").unwrap();
        std::fs::write(dir.join("b.c4"), "views { view second { include x } }").unwrap();
        let model = yaat_c4::load(&dir);
        assert_eq!(initial_view(&model, &dir.join("b.c4")).as_deref(), Some("second"));
        assert_eq!(initial_view(&model, &dir.join("other.c4")).as_deref(), Some("index"));
        let before = stamp_of(&dir);
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("b.c4"), "views { view second { include x } }\n").unwrap();
        assert_ne!(stamp_of(&dir), before, "a write changes the stamp");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

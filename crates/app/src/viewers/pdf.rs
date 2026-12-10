//! The PDF tab: a document's pages one under the other, as wide as the tab
//! times the zoom. A page is rasterized (by `yaat-pdf`) when it comes into
//! view, at the size it is drawn, and dropped once it is far out of view.

use std::{
    cell::Cell,
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

use gpui::{
    App, Bounds, Context, ImageSource, Pixels, RenderImage, ScrollEvent, SharedString, Task, Window, canvas, div, img,
    prelude::*, px,
};
use yaat_pdf::{Bitmap, Document};
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, ScrollArea, button, line},
    theme::{fonts, metrics, space},
};

use crate::shell::registry::{Module, Registry};

pub struct PdfModule;

impl Module for PdfModule {
    fn register(&self, r: &mut Registry) {
        r.viewer("pdf", "PDF", &["pdf"], true, |host, cx| cx.new(|cx| PdfView::new(host.path, cx)).into());
    }
}

enum Doc {
    Loading,
    Failed(SharedString),
    Ready(Arc<Document>),
}

/// A page as last rasterized.
struct Drawn {
    image: Arc<RenderImage>,
    /// Its width in device pixels.
    width: u32,
}

pub struct PdfView {
    doc: Doc,
    /// 1: the widest page fills the tab's width.
    zoom: f32,
    scroll: ScrollArea,
    /// How far the pages are scrolled sideways, when wider than the tab.
    left: f32,
    /// The pages' area, from the last paint.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    drawn: HashMap<usize, Drawn>,
    /// Pages being rasterized, at what width.
    drawing: HashMap<usize, (u32, Task<()>)>,
    /// Ctrl and a touchpad's scroll, gathered until it makes a zoom step.
    pinch: f32,
    _load: Task<()>,
}

const ZOOMS: [f32; 13] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1., 1.25, 1.5, 2., 2.5, 3., 4.];
/// Pages beyond those in view that stay drawn, each way.
const KEEP: usize = 2;
const PAGE_GAP: f32 = space::S12;
/// How far ctrl and scroll move for one zoom step (a wheel notch is further).
const PINCH_STEP: f32 = fonts::BODY * 2.;

/// Where each page sits at a zoom: points to pixels, and each page's top and size.
struct Layout {
    scale: f32,
    pages: Vec<(f32, f32, f32)>,
    width: f32,
    height: f32,
}

impl PdfView {
    fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let load = cx.spawn(async move |this, cx| {
            let doc = cx
                .background_spawn(async move { std::fs::read(&path).map_err(|e| e.to_string()).and_then(Document::open) })
                .await;
            this.update(cx, |this, cx| {
                this.doc = match doc {
                    Ok(d) if d.pages().is_empty() => Doc::Failed("This PDF has no pages.".into()),
                    Ok(d) => Doc::Ready(Arc::new(d)),
                    Err(e) => Doc::Failed(format!("This PDF cannot be read: {e}").into()),
                };
                cx.notify();
            })
            .ok();
        });
        Self {
            doc: Doc::Loading,
            zoom: 1.,
            scroll: ScrollArea::new(fonts::BODY * 3.),
            left: 0.,
            bounds: Rc::default(),
            drawn: HashMap::new(),
            drawing: HashMap::new(),
            pinch: 0.,
            _load: load,
        }
    }

    fn layout(&self, doc: &Document) -> Layout {
        let view_w = self.bounds.get().size.width.as_f32();
        let widest = doc.pages().iter().map(|p| p.width).fold(1., f32::max);
        let scale = ((view_w - 2. * PAGE_GAP).max(1.) / widest) * self.zoom;
        let mut y = PAGE_GAP;
        let pages = doc
            .pages()
            .iter()
            .map(|p| {
                let (w, h) = (p.width * scale, p.height * scale);
                let top = y;
                y += h + PAGE_GAP;
                (top, w, h)
            })
            .collect();
        Layout { scale, pages, width: widest * scale + 2. * PAGE_GAP, height: y }
    }

    /// The pages in view, first to last (empty before the first paint).
    fn in_view(&self, layout: &Layout) -> std::ops::Range<usize> {
        let (top, view_h) = (self.scroll.scroll.offset(), self.scroll.view_height());
        let first = layout.pages.iter().position(|&(y, _, h)| y + h >= top);
        let last = layout.pages.iter().rposition(|&(y, ..)| y <= top + view_h);
        match (first, last) {
            (Some(f), Some(l)) if f <= l && view_h > 0. => f..l + 1,
            _ => 0..0,
        }
    }

    /// Rasterizes the pages in view whose drawing is missing or off by more
    /// than a tenth of their width; drops those far out of view.
    fn draw_in_view(&mut self, doc: &Arc<Document>, layout: &Layout, window: &Window, cx: &mut Context<Self>) {
        let shown = self.in_view(layout);
        let keep = shown.start.saturating_sub(KEEP)..shown.end + KEEP;
        self.drawn.retain(|i, _| keep.contains(i));
        self.drawing.retain(|i, _| keep.contains(i));
        let ppp = layout.scale * window.scale_factor();
        for i in shown {
            let width = (layout.pages[i].1 * window.scale_factor()).round() as u32;
            let off = |w: u32| w.abs_diff(width) * 10 > width;
            if !self.drawn.get(&i).is_none_or(|d| off(d.width)) || !self.drawing.get(&i).is_none_or(|d| off(d.0)) {
                continue;
            }
            let doc = doc.clone();
            let task = cx.spawn(async move |this, cx| {
                let image = cx.background_spawn(async move { doc.render(i, ppp).map(render_image) }).await;
                this.update(cx, |this, cx| {
                    this.drawing.remove(&i);
                    if let Some(image) = image {
                        this.drawn.insert(i, Drawn { image, width });
                    }
                    cx.notify();
                })
                .ok();
            });
            self.drawing.insert(i, (width, task));
        }
    }

    /// Zooms to `zoom`, keeping the same place of the document in view.
    fn zoom_to(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let ratio = zoom / self.zoom;
        self.zoom = zoom;
        let y = self.scroll.scroll.offset();
        self.scroll.scroll.jump_to((y - PAGE_GAP).max(0.) * ratio + PAGE_GAP.min(y));
        self.left *= ratio;
        cx.notify();
    }

    fn step_zoom(&mut self, up: bool, cx: &mut Context<Self>) {
        let next = if up {
            ZOOMS.iter().copied().find(|&z| z > self.zoom + 0.001)
        } else {
            ZOOMS.iter().rev().copied().find(|&z| z < self.zoom - 0.001)
        };
        if let Some(z) = next {
            self.zoom_to(z, cx);
        }
    }

    fn toolbar(&self, page: usize, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(space::S4))
            .px(px(metrics::GAP))
            .h(px(t.style.row_h + 2. * space::S4))
            .border_b_1()
            .border_color(t.hairline)
            .text_size(px(fonts::SECONDARY))
            .child(line(format!("Page {page} of {count}")).text_color(t.text_muted))
            .child(div().flex_1())
            .child(button(&t, "pdf-zoom-out", ButtonKind::Ghost, ButtonSize::Small, "−").on_click(cx.listener(|this, _, _, cx| this.step_zoom(false, cx))))
            .child(line(format!("{:.0} %", self.zoom * 100.)).text_color(t.text_muted))
            .child(button(&t, "pdf-zoom-in", ButtonKind::Ghost, ButtonSize::Small, "+").on_click(cx.listener(|this, _, _, cx| this.step_zoom(true, cx))))
            .child(button(&t, "pdf-fit", ButtonKind::Ghost, ButtonSize::Small, "Fit width").on_click(cx.listener(|this, _, _, cx| this.zoom_to(1., cx))))
    }
}

/// A page's pixels as GPUI draws them (BGRA).
fn render_image(b: Bitmap) -> Arc<RenderImage> {
    let mut data = b.rgba;
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(b.width, b.height, data).expect("a page's pixels fill it");
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.scroll.tick(window, cx);
        let frame = div().size_full().flex().flex_col().bg(t.editor).font_family(t.style.font_ui).text_size(px(fonts::BODY));
        let doc = match &self.doc {
            Doc::Ready(doc) => doc.clone(),
            Doc::Loading => return frame,
            Doc::Failed(why) => {
                return frame.child(div().size_full().flex().items_center().justify_center().text_color(t.text_muted).child(why.clone()));
            }
        };
        let layout = self.layout(&doc);
        self.draw_in_view(&doc, &layout, window, cx);
        let view_w = self.bounds.get().size.width.as_f32();
        self.left = self.left.clamp(0., (layout.width - view_w).max(0.));
        // Narrower than the tab: centred; wider: scrolled sideways.
        let x0 = ((view_w - layout.width) / 2.).max(0.) + PAGE_GAP - self.left;
        let offset = self.scroll.scroll.offset();
        let page = layout.pages.iter().rposition(|&(y, ..)| y <= offset + self.scroll.view_height() / 3.).unwrap_or(0) + 1;

        let pages = layout.pages.iter().enumerate().map(|(i, &(y, w, h))| {
            div()
                .absolute()
                .left(px(x0))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .bg(gpui::white())
                .border_1()
                .border_color(t.hairline)
                .when_some(self.drawn.get(&i), |d, drawn| d.child(img(ImageSource::Render(drawn.image.clone())).size_full()))
        });
        let content = div().relative().w_full().h(px(layout.height)).children(pages.collect::<Vec<_>>());
        let cell = self.bounds.clone();
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            if cell.get() != bounds {
                cell.set(bounds);
                window.refresh();
            }
        };
        frame.child(self.toolbar(page, layout.pages.len(), cx)).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(canvas(measure, |_, _, _, _| {}).absolute().size_full())
                .child(
                    self.scroll
                        .render("pdf-pages", window, content)
                        .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                            if e.modifiers.control {
                                this.pinch += e.delta.pixel_delta(px(fonts::BODY)).y.as_f32();
                                if this.pinch.abs() >= PINCH_STEP {
                                    this.step_zoom(this.pinch > 0., cx);
                                    this.pinch = 0.;
                                }
                                return;
                            }
                            let dx = e.delta.pixel_delta(px(fonts::BODY)).x.as_f32();
                            if e.modifiers.shift {
                                this.left -= e.delta.pixel_delta(px(fonts::BODY)).y.as_f32();
                            } else {
                                this.left -= dx;
                                this.scroll.wheel(e);
                            }
                            cx.notify();
                        }))
                        .size_full(),
                ),
        )
    }
}

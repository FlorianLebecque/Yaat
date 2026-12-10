//! The image tab: the file drawn whole, scaled down to fit, centred. An SVG
//! is scaled to fit either way and rasterized again at the size it is drawn,
//! so it stays sharp.

use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use gpui::{
    App, Bounds, Context, ImageSource, ObjectFit, ParsedSvg, Pixels, RenderImage, StyledImage as _, Task, Window, canvas,
    div, img, prelude::*, px,
};
use yaat_ui::{Theme, theme::metrics};

use crate::{
    shell::registry::{Module, Registry},
    viewers::extension,
};

pub struct ImageModule;

impl Module for ImageModule {
    fn register(&self, r: &mut Registry) {
        r.viewer(
            "image",
            "Image",
            &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"],
            true,
            |host, cx| cx.new(|cx| ImageView::new(host.path, cx)).into(),
        );
    }
}

pub struct ImageView {
    path: PathBuf,
    svg: Option<Svg>,
}

/// An SVG parsed once, with its last rasterization.
struct Svg {
    parsed: Option<Arc<ParsedSvg>>,
    /// Its own size, in logical pixels.
    size: (f32, f32),
    image: Option<Arc<RenderImage>>,
    /// The width in device pixels `image` was rasterized at, or is being.
    width: u32,
    rendering: Option<Task<()>>,
    /// Where the image is drawn, from the last paint.
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// The largest side an SVG is rasterized at, in device pixels.
const SVG_MAX_SIDE: f32 = 8192.;

impl ImageView {
    fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let svg = (extension(&path).as_deref() == Some("svg")).then(|| Svg::read(&path, cx));
        Self { path, svg }
    }

    /// Starts rasterizing the SVG again when its drawn width, in device
    /// pixels, has moved more than a tenth from the last one.
    fn fit_svg(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(svg) = self.svg.as_mut() else { return };
        let Some(parsed) = svg.parsed.clone() else { return };
        let b = svg.bounds.get().size;
        let (w, h) = svg.size;
        if b.width <= px(0.) || w <= 0. || h <= 0. {
            return;
        }
        let fit = (b.width.as_f32() / w).min(b.height.as_f32() / h);
        let scale = (fit * window.scale_factor()).min(SVG_MAX_SIDE / w.max(h));
        let width = (w * scale).round() as u32;
        if svg.width.abs_diff(width) * 10 <= svg.width {
            return;
        }
        svg.width = width;
        // `render_parsed` draws at twice the scale factor it is given.
        let renderer = cx.svg_renderer();
        let job = cx.background_executor().spawn(async move { renderer.render_parsed(&parsed, scale / 2.).ok() });
        svg.rendering = Some(cx.spawn(async move |this, cx| {
            let image = job.await;
            this.update(cx, |this, cx| {
                if let Some(svg) = this.svg.as_mut() {
                    svg.rendering = None;
                    if image.is_some() {
                        svg.image = image;
                    }
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}

impl Svg {
    fn read(path: &Path, cx: &App) -> Self {
        let renderer = cx.svg_renderer();
        let parsed = std::fs::read(path).ok().and_then(|bytes| renderer.parse_svg(&bytes).ok()).map(Arc::new);
        // Drawn at its own size first, which also gives that size.
        let image = parsed.as_ref().and_then(|p| renderer.render_parsed(p, 1.).ok());
        let size = image.as_ref().map_or((0., 0.), |i| {
            let s = i.size(0);
            (s.width.0 as f32 / 2., s.height.0 as f32 / 2.)
        });
        Self { parsed, size, width: (size.0 * 2.) as u32, image, rendering: None, bounds: Rc::default() }
    }
}

impl Render for ImageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        self.fit_svg(window, cx);
        let unreadable = move || div().text_color(t.text_muted).child("This image cannot be read.").into_any_element();
        let frame = div().size_full().p(px(metrics::GAP * 2.)).flex().items_center().justify_center().bg(t.editor);
        let Some(svg) = &self.svg else {
            return frame.child(
                img(self.path.clone())
                    .max_w_full()
                    .max_h_full()
                    .object_fit(ObjectFit::ScaleDown)
                    .with_fallback(unreadable),
            );
        };
        let Some(image) = svg.image.clone() else { return frame.child(unreadable()) };
        let cell = svg.bounds.clone();
        let measure = move |bounds: Bounds<Pixels>, window: &mut Window, _: &mut App| {
            if cell.get() != bounds {
                cell.set(bounds);
                window.refresh();
            }
        };
        frame.child(
            div()
                .relative()
                .size_full()
                .child(canvas(measure, |_, _, _, _| {}).absolute().size_full())
                .child(img(ImageSource::Render(image)).size_full().object_fit(ObjectFit::Contain)),
        )
    }
}

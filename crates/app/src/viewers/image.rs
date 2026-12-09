//! The image tab: the file drawn whole, scaled down to fit, centred.

use std::path::PathBuf;

use gpui::{Context, ObjectFit, StyledImage as _, Window, div, img, prelude::*, px};
use yaat_ui::{Theme, theme::metrics};

use crate::shell::registry::{Module, Registry};

pub struct ImageModule;

impl Module for ImageModule {
    fn register(&self, r: &mut Registry) {
        r.viewer(
            "image",
            "Image",
            &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"],
            true,
            |host, cx| cx.new(|_| ImageView { path: host.path }).into(),
        );
    }
}

pub struct ImageView {
    path: PathBuf,
}

impl Render for ImageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.global::<Theme>();
        div()
            .size_full()
            .p(px(metrics::GAP * 2.))
            .flex()
            .items_center()
            .justify_center()
            .bg(t.editor)
            .child(
                img(self.path.clone())
                    .max_w_full()
                    .max_h_full()
                    .object_fit(ObjectFit::ScaleDown)
                    .with_fallback(move || {
                        div()
                            .text_color(t.text_muted)
                            .child("This image cannot be read.")
                            .into_any_element()
                    }),
            )
    }
}

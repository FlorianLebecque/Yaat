//! Images in the transcript: those sent with a prompt and those a tool
//! returned, drawn as thumbnails; a click opens one in the image tab.

use std::{path::PathBuf, sync::Arc};

use gpui::{App, ElementId, Image, ImageFormat, ObjectFit, StyledImage as _, Window, div, img, prelude::*, px};
use yaat_ui::{Theme, theme::space};

use crate::git::{self, Open};

/// The tallest a thumbnail draws.
const THUMB_MAX_H: f32 = 220.;

/// An agent's image as GPUI draws it; `None` for a format it cannot.
pub(super) fn image(i: &yaat_agent::Image) -> Option<Arc<Image>> {
    let format = ImageFormat::from_mime_type(&i.media_type)?;
    Some(Arc::new(Image::from_bytes(format, i.data.clone())))
}

/// A row of thumbnails, named `name` within entry `entry`.
pub(super) fn thumbnails(images: &[Arc<Image>], name: &str, entry: u64, t: &Theme) -> impl IntoElement {
    div().flex().flex_wrap().gap(px(space::S8)).children(images.iter().enumerate().map(|(i, image)| {
        let open = image.clone();
        div()
            .id(ElementId::NamedInteger(format!("{name}-{i}").into(), entry))
            .cursor_pointer()
            .on_click(move |_, window, cx| open_image(&open, window, cx))
            .child(
                img(image.clone())
                    .max_w_full()
                    .max_h(px(THUMB_MAX_H))
                    .object_fit(ObjectFit::ScaleDown)
                    .rounded(px(t.style.small_radius)),
            )
    }))
}

/// Opens `image` beside the agent: written once to a file named by its
/// content, which the image tab then shows.
fn open_image(image: &Image, window: &mut Window, cx: &mut App) {
    let ext = image.format.mime_type().trim_start_matches("image/").trim_end_matches("+xml");
    let dir = std::env::temp_dir().join("yaat-images");
    let path: PathBuf = dir.join(format!("{:016x}.{ext}", image.id));
    if !path.exists() && std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, &image.bytes)).is_err() {
        return;
    }
    git::open(Open::FileAt { path, line: None, column: None }, window, cx);
}

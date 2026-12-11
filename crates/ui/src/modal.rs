//! The modal: a scrim over the window and a raised panel with a header
//! (‹ Back, a title and a crumb, ×) over its content. Escape, the mouse's
//! back button and a click outside work as they should; it rises in as the
//! scrim fades, and sinks back out. The agent graph and the commands list
//! open in it (Stele `architecture/ui-patterns-are-primitives`).

use crate::tracked::{display_text};
use std::rc::Rc;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Div, ElementId, FocusHandle, FontWeight, MouseButton,
    NavigationDirection, Point, SharedString, Stateful, Window, anchored, deferred, div, prelude::*, px,
};

use crate::{
    Theme,
    components::{ButtonKind, ButtonSize, Surfaces, button, button_base, line},
    motion,
    theme::{fonts, metrics, space},
};

/// Runs when a modal closes (or goes back).
pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

/// What follows a modal's title: the page it shows. A page that can leave
/// the modal (as a tab) drags out by it.
pub struct Crumb {
    text: SharedString,
    drag: Option<Box<dyn FnOnce(Stateful<Div>) -> Stateful<Div>>>,
}

impl Crumb {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into(), drag: None }
    }

    /// Drags out: `drag` adds the drag (`on_drag`) to the crumb's element.
    pub fn draggable(self, drag: impl FnOnce(Stateful<Div>) -> Stateful<Div> + 'static) -> Self {
        Self { drag: Some(Box::new(drag)), ..self }
    }
}

/// How far the panel rises as it opens.
const RISE: f32 = 16.;

/// A modal's frame over the window: a scrim, and a panel with a header
/// (‹ Back when `on_back` is given, `title`, then `crumb`) over `content`.
/// A draggable crumb shows a grab cursor and a hover fill.
/// `on_back` runs on ‹ Back, Escape and the mouse's back button; `on_close`
/// on a click outside the panel, on ×, and on Escape when there is no way
/// back. It opens with emphDecel; `closing` plays it out with emphAccel over
/// `motion::CLOSE`, no longer taking the mouse (a drag out of it drops on
/// what is under it). `id` names its elements.
#[allow(clippy::too_many_arguments)]
pub fn modal(
    id: &str,
    title: &str,
    crumb: Option<Crumb>,
    content: AnyElement,
    on_back: Option<OnClose>,
    closing: bool,
    focus: &FocusHandle,
    theme: Theme,
    on_close: OnClose,
    window: &Window,
) -> AnyElement {
    let t = theme;
    let name = |part: &str| ElementId::from(SharedString::from(format!("{id}-{part}")));
    let viewport = window.viewport_size();
    let close = on_close.clone();
    let escape = on_back.clone().unwrap_or_else(|| on_close.clone());
    let back_button = on_back.clone().map(|back| {
        button(&t, name("back"), ButtonKind::Ghost, ButtonSize::Small, "‹ Back")
            .on_click(move |_, window, cx| back(window, cx))
    });
    let panel = div()
        .id(name("panel"))
        .track_focus(focus)
        .on_key_down(move |e, window, cx| {
            if e.keystroke.key == "escape" {
                escape(window, cx);
                cx.stop_propagation();
            }
        })
        // Clicks inside stay inside.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when_some(on_back, |d, back| {
            d.on_mouse_down(MouseButton::Navigate(NavigationDirection::Back), move |_, window, cx| back(window, cx))
        })
        .w(viewport.width * 0.85)
        .h(viewport.height * 0.8)
        .flex()
        .flex_col()
        .raised(&t)
        .font_family(t.style.font_ui)
        .text_size(px(fonts::BODY))
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .px(px(metrics::GAP * 1.5))
                .py(px(space::S10))
                .border_b_1()
                .border_color(t.hairline)
                .gap(px(space::S6))
                .children(back_button)
                .child(
                    line(display_text(&t, title.to_string()))
                        .font_family(t.style.font_display)
                        .text_color(t.text)
                        .font_weight(FontWeight::MEDIUM),
                )
                .when_some(crumb, |d, crumb| {
                    let text = line(crumb.text).text_color(t.text_muted);
                    let crumb = match crumb.drag {
                        Some(drag) => drag(
                            div()
                                .id(name("crumb"))
                                .min_w_0()
                                .px(px(space::S6))
                                .mx(px(-space::S6))
                                .rounded(px(t.style.row_radius))
                                .cursor_grab()
                                .hover(|d| d.bg(t.card_hover))
                                .child(text),
                        )
                        .into_any_element(),
                        None => text.into_any_element(),
                    };
                    d.child(div().flex_none().text_color(t.text_faint).child("›")).child(crumb)
                })
                .child(div().flex_1())
                .child(
                    button_base(&t, name("close"), ButtonKind::Ghost, ButtonSize::Small)
                        .child("×")
                        .on_click(move |_, window, cx| close(window, cx)),
                ),
        )
        .child(content)
        // Rises into place as the scrim fades in; sinks back as it closes.
        .with_animation(
            name(if closing { "panel-out" } else { "panel-in" }),
            Animation::new(if closing { motion::CLOSE } else { motion::OPEN })
                .with_easing(move |p| if closing { motion::emph_accel()(p) } else { motion::emph_decel()(p) }),
            move |d, p| {
                let shown = if closing { 1. - p } else { p };
                d.mt(px(RISE * (1. - shown)))
            },
        );

    deferred(
        anchored().position(Point::default()).child(
            div()
                .id(name("scrim"))
                .size_full()
                .w(viewport.width)
                .h(viewport.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(t.shadow)
                .when(!closing, |d| {
                    d.occlude().on_mouse_down(MouseButton::Left, move |_, window, cx| on_close(window, cx))
                })
                .child(panel)
                .with_animation(
                    name(if closing { "out" } else { "in" }),
                    Animation::new(if closing { motion::CLOSE } else { motion::OPEN })
                        .with_easing(move |p| if closing { motion::emph_accel()(p) } else { motion::emph_decel()(p) }),
                    move |d, p| d.opacity(if closing { 1. - p } else { p }),
                ),
        ),
    )
    .with_priority(2)
    .into_any_element()
}

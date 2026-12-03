//! Root view: title bar, file sidebar, editor surface, agent panel.

use std::path::{Path, PathBuf};

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, ElementId, FocusHandle, FontWeight,
    MouseButton, SharedString, Window, actions, div, prelude::*, px, relative, uniform_list,
};
use scroll_core::project::{self, Entry};
use scroll_ui::{
    Theme,
    components::glass,
    motion,
    theme::{fonts, metrics},
};

actions!(scroll, [ToggleSidebar, ToggleAgentPanel, Quit]);

const TITLEBAR_H: f32 = 40.;
const SIDEBAR_W: f32 = 250.;
const AGENT_W: f32 = 380.;
const LINE_H: f32 = 22.;
const ROW_H: f32 = 28.;

/// Open/close state of a side panel. The panel stays mounted while its exit
/// animation runs, then `mounted` drops.
#[derive(Default)]
struct Dock {
    open: bool,
    mounted: bool,
    /// Bumped on each toggle: restarts the animation, cancels a stale unmount.
    generation: usize,
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

struct OpenFile {
    path: PathBuf,
    lines: Vec<SharedString>,
}

pub struct Workspace {
    root: PathBuf,
    entries: Vec<Entry>,
    open: Option<OpenFile>,
    sidebar: Dock,
    agent: Dock,
    focus: FocusHandle,
    theme: Theme,
}

impl Workspace {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            entries: project::list_dir(&root),
            root,
            open: None,
            sidebar: Dock { open: true, mounted: true, generation: 0 },
            agent: Dock::default(),
            focus,
            theme: Theme::dark(),
        }
    }

    fn toggle(&mut self, which: fn(&mut Self) -> &mut Dock, cx: &mut Context<Self>) {
        let dock = which(self);
        dock.open = !dock.open;
        dock.generation += 1;
        dock.mounted = true;
        if !dock.open {
            let generation = dock.generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::CLOSE).await;
                this.update(cx, |this, cx| {
                    let dock = which(this);
                    if dock.generation == generation {
                        dock.mounted = false;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path.is_dir() {
            self.root = path;
            self.entries = project::list_dir(&self.root);
        } else {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| format!("Cannot open this file: {e}"));
            let lines = text.lines().map(|l| SharedString::from(l.to_string())).collect();
            self.open = Some(OpenFile { path, lines });
        }
        cx.notify();
    }

    /// Wraps a panel so it slides and fades: open with emphDecel over 260 ms,
    /// close with emphAccel over 150 ms. The panel keeps its width and is
    /// clipped, so its contents never reflow mid-animation.
    fn dock_slot(&self, id: &'static str, dock: &Dock, width: f32, side: Side, panel: AnyElement) -> AnyElement {
        let open = dock.open;
        let decel = motion::emph_decel();
        let accel = motion::emph_accel();
        let slot = width + metrics::GAP;
        div()
            .h_full()
            .flex_none()
            .overflow_hidden()
            .flex()
            .when(matches!(side, Side::Right), |d| d.justify_end())
            .child(
                div()
                    .w(px(width))
                    .h_full()
                    .flex_none()
                    .map(|d| match side {
                        Side::Left => d.mr(px(metrics::GAP)),
                        Side::Right => d.ml(px(metrics::GAP)),
                    })
                    .child(panel),
            )
            .with_animation(
                ElementId::NamedInteger(id.into(), dock.generation as u64),
                Animation::new(if open { motion::OPEN } else { motion::CLOSE })
                    .with_easing(move |t| if open { decel(t) } else { accel(t) }),
                move |d, p| {
                    let f = if open { p } else { 1. - p };
                    d.w(px(slot * f)).opacity(f)
                },
            )
            .into_any_element()
    }

    fn render_titlebar(&self) -> impl IntoElement {
        let t = self.theme;
        let title = match &self.open {
            Some(f) => f.path.strip_prefix(&self.root).unwrap_or(&f.path).display().to_string(),
            None => "Scroll".to_string(),
        };
        div()
            .id("titlebar")
            .h(px(TITLEBAR_H))
            .flex_none()
            .flex()
            .items_center()
            .px(px(metrics::GAP * 1.5))
            .gap(px(metrics::GAP))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(div().size(px(8.)).rounded_full().bg(t.accent))
            .child(
                div()
                    .text_size(px(fonts::BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_muted)
                    .child(title),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(fonts::SECONDARY))
                    .text_color(t.text_faint)
                    .child("Ctrl B files · Ctrl J agent"),
            )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let parent = self.root.parent().map(Path::to_path_buf);
        let row = |id: ElementId| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap_2()
                .h(px(ROW_H))
                .px(px(metrics::GAP))
                .mx(px(metrics::ROW_INSET))
                .rounded(px(metrics::ROW_RADIUS))
                .cursor_pointer()
                .text_size(px(fonts::BODY))
                .hover(|d| d.bg(t.card_hover))
        };

        let rows = self.entries.iter().enumerate().map(|(ix, e)| {
            let path = e.path.clone();
            let selected = self.open.as_ref().is_some_and(|f| f.path == e.path);
            row(ElementId::NamedInteger("entry".into(), ix as u64))
                .text_color(if e.is_dir { t.text } else { t.text_muted })
                .when(selected, |d| d.bg(t.accent_fill).text_color(t.text))
                .child(div().w(px(10.)).text_color(t.text_faint).child(if e.is_dir { "›" } else { "" }))
                .child(e.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.open_path(path.clone(), cx)))
        });

        glass(&t)
            .size_full()
            .flex()
            .flex_col()
            .py(px(metrics::ROW_INSET))
            .font_family(fonts::UI)
            .child(
                div()
                    .h(px(ROW_H + 8.))
                    .flex()
                    .items_center()
                    .px(px(metrics::GAP + metrics::ROW_INSET))
                    .text_size(px(fonts::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child(
                        self.root
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "/".into()),
                    ),
            )
            .child(
                div()
                    .id("sidebar-rows")
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_px()
                    .overflow_y_scroll()
                    .when_some(parent, |d, parent| {
                        d.child(
                            row("up".into())
                                .text_color(t.text_faint)
                                .child(div().w(px(10.)).child("‹"))
                                .child("Parent folder")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_path(parent.clone(), cx)
                                })),
                        )
                    })
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_editor(&self) -> impl IntoElement {
        let t = self.theme;
        let body = match &self.open {
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .font_family(fonts::UI)
                .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_muted).child("Scroll"))
                .child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child("Pick a file on the left"))
                .into_any_element(),
            Some(file) => {
                let lines = file.lines.clone();
                let digits = lines.len().max(1).ilog10() as f32 + 1.;
                let gutter_w = px(9. * digits + 28.);
                uniform_list("lines", lines.len(), move |range, _, _| {
                    range
                        .map(|ix| {
                            div()
                                .h(px(LINE_H))
                                .flex()
                                .items_center()
                                .child(
                                    div()
                                        .w(gutter_w)
                                        .flex_none()
                                        .pr(px(16.))
                                        .flex()
                                        .justify_end()
                                        .text_color(t.text_faint)
                                        .child(format!("{}", ix + 1)),
                                )
                                .child(div().text_color(t.text).child(lines[ix].clone()))
                        })
                        .collect()
                })
                .size_full()
                .py(px(metrics::GAP))
                .font_family(fonts::CODE)
                .text_size(px(fonts::CODE_SIZE))
                .into_any_element()
            }
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(metrics::PANEL_RADIUS))
            .overflow_hidden()
            .bg(t.editor)
            .border_1()
            .border_color(t.hairline)
            .shadow_md()
            .child(body)
    }

    fn render_agent_panel(&self) -> AnyElement {
        let t = self.theme;
        glass(&t)
            .size_full()
            .flex()
            .flex_col()
            .font_family(fonts::UI)
            .child(
                div()
                    .h(px(ROW_H + 12.))
                    .flex()
                    .items_center()
                    .px(px(metrics::GAP * 1.5))
                    .text_size(px(fonts::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child("Agent"),
            )
            .child(
                div()
                    .flex_1()
                    .px(px(metrics::GAP * 1.5))
                    .text_size(px(fonts::SECONDARY))
                    .text_color(t.text_faint)
                    .child("The ACP client goes here: streamed messages, tool calls, inline diffs."),
            )
            .child(
                div()
                    .m(px(metrics::GAP))
                    .p(px(metrics::GAP))
                    .rounded(px(metrics::ROW_RADIUS))
                    .bg(t.card)
                    .text_size(px(fonts::BODY))
                    .text_color(t.text_faint)
                    .child("Ask Claude"),
            )
            .into_any_element()
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let sidebar = self
            .sidebar
            .mounted
            .then(|| self.dock_slot("sidebar", &self.sidebar, SIDEBAR_W, Side::Left, self.render_sidebar(cx)));
        let agent = self
            .agent
            .mounted
            .then(|| self.dock_slot("agent", &self.agent, AGENT_W, Side::Right, self.render_agent_panel()));

        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle(|w| &mut w.sidebar, cx)))
            .on_action(cx.listener(|this, _: &ToggleAgentPanel, _, cx| this.toggle(|w| &mut w.agent, cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.backdrop)
            .text_color(t.text)
            .font_family(fonts::UI)
            .line_height(relative(1.4))
            .child(self.render_titlebar())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .px(px(metrics::GAP))
                    .pb(px(metrics::GAP))
                    .children(sidebar)
                    .child(self.render_editor())
                    .children(agent),
            )
    }
}

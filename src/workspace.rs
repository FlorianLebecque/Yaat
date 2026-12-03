//! Root view: title bar, file sidebar, editor surface, agent panel.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{
    Animation, AnimationExt as _, Context, ElementId, FocusHandle, FontWeight, MouseButton,
    SharedString, Window, actions, div, ease_out_quint, prelude::*, px, relative, uniform_list,
};

use crate::theme::{MONO_FONT, Theme, UI_FONT};

actions!(scroll, [ToggleSidebar, ToggleAgentPanel, Quit]);

const TITLEBAR_H: f32 = 38.;
const SIDEBAR_W: f32 = 240.;
const AGENT_W: f32 = 380.;
const LINE_H: f32 = 20.;
const PANEL_ANIM: Duration = Duration::from_millis(280);

struct Entry {
    name: SharedString,
    path: PathBuf,
    is_dir: bool,
}

struct OpenFile {
    path: PathBuf,
    lines: Vec<SharedString>,
}

pub struct Workspace {
    root: PathBuf,
    entries: Vec<Entry>,
    open: Option<OpenFile>,
    sidebar_open: bool,
    agent_open: bool,
    /// Bumped on each toggle so that panel's slide-in animation restarts.
    sidebar_gen: usize,
    agent_gen: usize,
    focus: FocusHandle,
    theme: Theme,
}

impl Workspace {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        Self {
            entries: read_dir_sorted(&root),
            root,
            open: None,
            sidebar_open: true,
            agent_open: false,
            sidebar_gen: 0,
            agent_gen: 0,
            focus,
            theme: Theme::dark(),
        }
    }

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if path.is_dir() {
            self.root = path;
            self.entries = read_dir_sorted(&self.root);
        } else {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| format!("<cannot open: {e}>"));
            let lines = text.lines().map(|l| SharedString::from(l.to_string())).collect();
            self.open = Some(OpenFile { path, lines });
        }
        cx.notify();
    }

    fn render_titlebar(&self, _cx: &mut Context<Self>) -> impl IntoElement {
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
            .px_4()
            .gap_3()
            .border_b_1()
            .border_color(t.border)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(div().size(px(10.)).rounded_full().bg(t.accent))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.text_muted)
                    .child(title),
            )
            .child(div().flex_1())
            .child(div().text_xs().text_color(t.text_faint).child("ctrl-b files · ctrl-j agent"))
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let parent = self.root.parent().map(Path::to_path_buf);
        let rows = self.entries.iter().enumerate().map(|(ix, e)| {
            let path = e.path.clone();
            let selected = self.open.as_ref().is_some_and(|f| f.path == e.path);
            div()
                .id(ElementId::NamedInteger("entry".into(), ix as u64))
                .flex()
                .items_center()
                .gap_2()
                .h(px(26.))
                .px_3()
                .mx_2()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .text_color(if e.is_dir { t.text } else { t.text_muted })
                .when(selected, |d| d.bg(t.selected).text_color(t.text))
                .hover(|d| d.bg(t.hover))
                .child(div().text_color(t.text_faint).child(if e.is_dir { "▸" } else { " " }))
                .child(e.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| this.open_path(path.clone(), cx)))
        });

        div()
            .id("sidebar")
            .w(px(SIDEBAR_W))
            .flex_none()
            .flex()
            .flex_col()
            .py_2()
            .gap_px()
            .bg(t.panel)
            .border_r_1()
            .border_color(t.border)
            .overflow_y_scroll()
            .font_family(UI_FONT)
            .child(
                div()
                    .px_5()
                    .pb_2()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_faint)
                    .child(
                        self.root
                            .file_name()
                            .map(|n| n.to_string_lossy().to_uppercase())
                            .unwrap_or_default(),
                    ),
            )
            .when_some(parent, |d, parent| {
                d.child(
                    div()
                        .id("up")
                        .h(px(26.))
                        .px_3()
                        .mx_2()
                        .rounded_md()
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_sm()
                        .text_color(t.text_faint)
                        .hover(|d| d.bg(t.hover))
                        .child("..")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_path(parent.clone(), cx)
                        })),
                )
            })
            .children(rows)
            .with_animation(
                ("sidebar-in", self.sidebar_gen),
                Animation::new(PANEL_ANIM).with_easing(ease_out_quint()),
                |d, p| d.w(px(SIDEBAR_W * p)).opacity(p),
            )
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
                .font_family(UI_FONT)
                .child(div().text_2xl().text_color(t.text_muted).child("Scroll"))
                .child(div().text_sm().text_color(t.text_faint).child("Pick a file on the left"))
                .into_any_element(),
            Some(file) => {
                let lines = file.lines.clone();
                let gutter_w = px(8. * (lines.len().max(1).ilog10() as f32 + 1.) + 24.);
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
                                        .pr_4()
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
                .py_2()
                .font_family(MONO_FONT)
                .text_size(px(13.))
                .into_any_element()
            }
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .m_2()
            .rounded_xl()
            .overflow_hidden()
            .bg(t.editor)
            .border_1()
            .border_color(t.border)
            .shadow_lg()
            .child(body)
    }

    fn render_agent_panel(&self) -> impl IntoElement {
        let t = self.theme;
        div()
            .w(px(AGENT_W))
            .flex_none()
            .flex()
            .flex_col()
            .bg(t.panel)
            .border_l_1()
            .border_color(t.border)
            .font_family(UI_FONT)
            .child(
                div()
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .px_4()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text)
                    .child("Agent"),
            )
            .child(
                div()
                    .flex_1()
                    .p_4()
                    .text_sm()
                    .text_color(t.text_faint)
                    .child("ACP client goes here: streaming messages, tool calls, inline diffs."),
            )
            .child(
                div()
                    .m_3()
                    .p_3()
                    .rounded_lg()
                    .bg(t.hover)
                    .border_1()
                    .border_color(t.border)
                    .text_sm()
                    .text_color(t.text_faint)
                    .child("Ask Claude…"),
            )
            .with_animation(
                ("agent-in", self.agent_gen),
                Animation::new(PANEL_ANIM).with_easing(ease_out_quint()),
                |d, p| d.w(px(AGENT_W * p)).opacity(p),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| {
                this.sidebar_open = !this.sidebar_open;
                this.sidebar_gen += 1;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleAgentPanel, _, cx| {
                this.agent_open = !this.agent_open;
                this.agent_gen += 1;
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.backdrop)
            .text_color(t.text)
            .font_family(UI_FONT)
            .line_height(relative(1.4))
            .child(self.render_titlebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(self.sidebar_open, |d| d.child(self.render_sidebar(cx)))
                    .child(self.render_editor())
                    .when(self.agent_open, |d| d.child(self.render_agent_panel())),
            )
    }
}

fn read_dir_sorted(dir: &Path) -> Vec<Entry> {
    let mut entries: Vec<Entry> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "target" {
                return None;
            }
            let path = e.path();
            Some(Entry { is_dir: path.is_dir(), name: name.into(), path })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    entries
}

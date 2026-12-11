//! The window's chrome around the panes: the title bar and its theme switch,
//! the activity bar, the status bar, and agent notifications, whose click
//! brings their tab back.

use yaat_ui::tracked::{label_text};
use gpui::{App, Context, ElementId, FontWeight, MouseButton, Window, div, prelude::*, px, relative};
use yaat_core::settings::Source;
use yaat_ui::{
    Theme,
    components::{ButtonKind, ButtonSize, button_base, icon_button, line, meter, tip},
    theme::{fonts, metrics, space},
};

use super::{Origin, TITLEBAR_H, Workspace};
use crate::{
    agent::view::AccountLimits,
    files::projects,
    shell::appearance::{self, ThemeChoice},
    shell::layout::{TabId, TabKind},
    shell::registry::{self, Registry, StatusCx, StatusItem, StatusSide},
};

/// The theme switch's disc.
const THEME_DISC: f32 = 10.;
/// The least space around the activity bar's buttons: flush, where no panel
/// gap pads them, they keep this much from the window edge and the hairlines.
const ACTIVITY_PAD: f32 = space::S4;
/// The titlebar's accent dot, centred over the activity bar.
const DOT: f32 = 8.;

/// Theme-dependent sizes of the workspace chrome, from `Theme::style`.
pub(super) trait Chrome {
    /// A tab strip's padding before its first tab and after its last.
    fn strip_pad(&self) -> f32;
    /// The activity bar's padding left of its buttons: the panel gap, at
    /// least `ACTIVITY_PAD`. On their right, `main`'s left padding (the panel
    /// gap) plus whatever is short of the same, so the buttons sit centred.
    fn activity_pad(&self) -> f32;
    /// The thickness of a resize handle's grab area: the gap it fills, or,
    /// flush, `metrics::HANDLE` centred on the hairline.
    fn handle_w(&self) -> f32;
}

impl Chrome for Theme {
    fn strip_pad(&self) -> f32 {
        self.style.row_inset + 1.
    }

    fn activity_pad(&self) -> f32 {
        self.style.panel_gap.max(ACTIVITY_PAD)
    }

    fn handle_w(&self) -> f32 {
        if self.style.flush() { metrics::HANDLE } else { self.style.panel_gap }
    }
}

/// An agent notification's tag: the workspace and the tab it brings back.
pub(crate) fn notification_tag(workspace: gpui::EntityId, tab: TabId) -> String {
    format!("agent-{}-{tab}", workspace.as_u64())
}

/// A click on an agent notification: its window comes forward, showing the tab.
pub fn on_notification_click(response: gpui::SystemNotificationResponse, cx: &mut App) {
    for handle in cx.windows() {
        let Some(handle) = handle.downcast::<Workspace>() else { continue };
        let _ = handle.update(cx, |this, window, cx| {
            let entity = cx.entity_id();
            let Some(&tab) = this.layout.tabs.keys().find(|&&tab| response.tag.as_ref() == notification_tag(entity, tab)) else {
                return;
            };
            window.activate_window();
            this.origin = Origin::User;
            this.activate_tab(tab, cx);
        });
    }
}

impl Workspace {
    /// The bar along the window's bottom: the items modules registered, each
    /// running its command when clicked.
    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mut items: Vec<StatusItem> = cx.global::<Registry>().status_items().to_vec();
        items.sort_by_key(|i| i.order);
        let status = StatusCx { root: &self.root, theme: t };
        let mut sides: [Vec<gpui::AnyElement>; 2] = Default::default();
        for item in items {
            let Some(content) = (item.render)(&status, cx) else { continue };
            let el = div()
                .id(ElementId::Name(item.id.clone()))
                .h_full()
                .min_w_0()
                .flex()
                .items_center()
                .px(px(space::S6))
                .rounded(px(t.style.row_radius))
                .child(line(content))
                .when_some(item.command, |d, command| {
                    d.cursor_pointer().hover(|d| d.bg(t.card_hover)).on_click(cx.listener(move |this, _, window, cx| {
                        if let Err(e) = registry::run(&command, Origin::User, this, window, cx) {
                            eprintln!("yaat: command {command}: {e:?}");
                        }
                    }))
                });
            let side = if item.side == StatusSide::Left { 0 } else { 1 };
            sides[side].push(el.into_any_element());
        }
        let [left, mut right] = sides;
        // The right side reads from the window's edge inward.
        right.reverse();
        div()
            .flex_none()
            .h(px(t.style.row_h))
            .flex()
            .items_center()
            .gap(px(space::S6))
            .px(px(t.style.panel_gap + space::S4))
            .text_size(px(fonts::CAPTION))
            .text_color(t.text_muted)
            .children(left)
            .child(div().flex_1())
            .children(right)
    }

    /// The strip of view icons at the window's left edge.
    pub(super) fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        // Lucide `folder`, `bot`, `brain`, `square-terminal`, `git-branch` and `folder-git-2` (ISC).
        const FILES: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/></svg>"#;
        const AGENTS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/></svg>"#;
        const MEMORY: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5a3 3 0 1 0-5.997.125 4 4 0 0 0-2.526 5.77 4 4 0 0 0 .556 6.588A4 4 0 1 0 12 18Z"/><path d="M12 5a3 3 0 1 1 5.997.125 4 4 0 0 1 2.526 5.77 4 4 0 0 1-.556 6.588A4 4 0 1 1 12 18Z"/><path d="M15 13a4.5 4.5 0 0 1-3-4 4.5 4.5 0 0 1-3 4"/><path d="M17.599 6.5a3 3 0 0 0 .399-1.375"/><path d="M6.003 5.125A3 3 0 0 0 6.401 6.5"/><path d="M3.477 10.896a4 4 0 0 1 .585-.396"/><path d="M19.938 10.5a4 4 0 0 1 .585.396"/><path d="M6 18a4 4 0 0 1-1.967-.516"/><path d="M19.967 17.484A4 4 0 0 1 18 18"/></svg>"#;
        const TERMINALS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2" ry="2"/></svg>"#;
        const PROJECTS: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M18 19a5 5 0 0 1-5-5v8"/><path d="M9 20H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H20a2 2 0 0 1 2 2v5"/><circle cx="13" cy="12" r="2"/><circle cx="20" cy="19" r="2"/></svg>"#;
        const GIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><line x1="6" x2="6" y1="3" y2="15"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/></svg>"#;
        let t = self.theme;
        let icons = [
            ("activity-files", FILES, TabKind::of(crate::files::tree::FILE_TREE)),
            ("activity-git", GIT, TabKind::of(crate::git::SOURCE_CONTROL)),
            ("activity-agents", AGENTS, TabKind::of(crate::agent::view::AGENTS)),
            ("activity-memory", MEMORY, TabKind::of(crate::files::tree::MEMORY)),
            ("activity-terminals", TERMINALS, TabKind::of(crate::terminal::view::TERMINALS)),
            ("activity-projects", PROJECTS, TabKind::of(crate::files::projects::PROJECTS)),
        ];
        let (gap, pad) = (t.style.panel_gap, t.activity_pad());
        div()
            .pl(px(pad))
            .pr(px(pad - gap))
            .pt(px(pad - gap))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(t.style.row_inset))
            // Flush, a `panel_border` wide rule parts the bar from the panels.
            .when(t.style.flush(), |d| d.border_r(px(t.style.panel_border)).border_color(t.hairline))
            .children(icons.into_iter().map(|(id, icon, kind)| {
                let lit = self.layout.find_tab(&kind).is_some_and(|tab| self.shown_in_left_dock(tab));
                icon_button(&t, id, icon, metrics::ICON_BUTTON, lit)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_view(kind.clone(), cx)))
            }))
    }

    pub(super) fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        // Each project's own colour, so windows tell apart at a glance.
        let tint = registry::settings::<projects::ProjectsSettings>(cx, None)
            .title_bar_tint
            .then(|| projects::title_tint(&self.root, t.is_dark, window.is_window_active()));
        let project = self.root.file_name().map_or_else(|| self.root.display().to_string(), |n| n.to_string_lossy().into_owned());
        let file = self.active_file(cx).map(|path| path.strip_prefix(&self.root).unwrap_or(&path).display().to_string());
        let title_color = tint.map_or(t.text_muted, |(_, fg)| fg);
        div()
            .id("titlebar")
            .h(px(TITLEBAR_H))
            .flex_none()
            .flex()
            .items_center()
            .pl(px(t.activity_pad() + (metrics::ICON_BUTTON - DOT) / 2.))
            .pr(px(metrics::GAP * 1.5))
            .gap(px(metrics::GAP))
            // Flush, a `panel_border` wide rule parts the bar from the panels below.
            .when(t.style.flush(), |d| d.border_b(px(t.style.panel_border)).border_color(t.hairline))
            .when_some(tint, |d, (bg, _)| d.bg(bg))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(div().size(px(DOT)).rounded_full().bg(t.accent))
            .child(self.render_menu_bar(cx))
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .font_family(t.style.font_display)
                    .text_size(px(fonts::BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(title_color)
                    // The project's name opens the Projects panel to switch.
                    .child(
                        button_base(&t, "titlebar-project", ButtonKind::Ghost, ButtonSize::Medium)
                            .flex_none()
                            .text_color(title_color)
                            .child(line(project))
                            .tooltip(tip("Switch Project… (Ctrl Alt P)"))
                            // Keep the window from starting a move under the button.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| this.show_projects(cx))),
                    )
                    .when_some(file, |d, file| {
                        d.child(div().flex_none().opacity(0.5).child("/")).child(line(file).ml(px(space::S6)))
                    }),
            )
            .child(div().flex_1())
            .children(cx.try_global::<AccountLimits>().map(|AccountLimits(l)| {
                let percent = |w: &Option<yaat_agent::LimitWindow>| w.as_ref().map(|w| w.utilization * 100.);
                div()
                    .flex()
                    .gap(px(space::S12))
                    .text_size(px(fonts::CAPTION))
                    .child(meter(&t, "5h", percent(&l.five_hour)))
                    .child(meter(&t, "Week", percent(&l.seven_day)))
            }))
            .child(self.render_theme_switch(cx))
            .map(|d| match self.settings_problems.first() {
                // A settings problem says so, and opens the file on click.
                Some(first) => d.child(
                    button_base(&t, "settings-problems", ButtonKind::Ghost, ButtonSize::Medium)
                        // A long problem shrinks to its line, not past the title bar.
                        .flex_shrink(1.)
                        .min_w_0()
                        .text_size(px(fonts::SECONDARY))
                        .child(div().flex_none().size(px(metrics::DOT)).rounded_full().bg(t.origin.system))
                        .child(line(match self.settings_problems.len() {
                            1 => first.clone(),
                            n => format!("{first} (+{} more)", n - 1),
                        }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.origin = Origin::User;
                            // Problems are fixed in the text.
                            this.open_settings(Source::User, true, cx);
                        })),
                ),
                None => d.child(
                    div()
                        .text_size(px(fonts::SECONDARY))
                        .text_color(t.text_faint)
                        .child("Ctrl B files · Ctrl J agent · Ctrl , settings · Ctrl W close"),
                ),
            })
    }

    /// The theme switch: a disc (hollow light, half system, full dark) and
    /// the current choice; a click moves to the next.
    fn render_theme_switch(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let choice = appearance::choice(cx);
        let fill = match choice {
            ThemeChoice::Light => 0.,
            ThemeChoice::System => 0.5,
            ThemeChoice::Dark => 1.,
        };
        button_base(&t, "theme-switch", ButtonKind::Ghost, ButtonSize::Medium)
            .text_size(px(fonts::SECONDARY))
            .child(
                div()
                    .size(px(THEME_DISC))
                    .rounded_full()
                    .border_1()
                    .border_color(t.text_muted)
                    .overflow_hidden()
                    .child(div().h_full().w(relative(fill)).bg(t.text_muted)),
            )
            .child(div().font_family(t.style.font_label).child(label_text(&t, choice.label())))
            // Keep the window from starting a move under the button.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                this.origin = Origin::User;
                this.cycle_theme(cx);
            }))
    }
}

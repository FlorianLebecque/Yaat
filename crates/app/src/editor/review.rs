//! Agent review in a file tab: keep or revert one hunk or all of them, and
//! the Keep / Revert bar above each hunk.

use gpui::{Context, div, prelude::*, px};
use yaat_ui::{
    components::{ButtonKind, ButtonSize, button},
    theme::{fonts, metrics, space},
};

use super::Editor;

impl Editor {
    fn keep(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hunks.get(hi).cloned() else { return };
        self.buffer.update(cx, |f, cx| {
            if f.buffer.keep_hunk(&h).is_ok() {
                cx.notify();
            }
        });
    }

    fn revert(&mut self, hi: usize, cx: &mut Context<Self>) {
        let Some(h) = self.hunks.get(hi).cloned() else { return };
        self.buffer.update(cx, |f, cx| {
            if f.buffer.revert_hunk(&h).is_ok() {
                if let Err(e) = f.save() {
                    eprintln!("scroll: cannot save {}: {e}", f.path.display());
                }
                cx.notify();
            }
        });
    }

    pub(super) fn keep_all(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            let sessions: Vec<String> = f.buffer.sessions_in_review().map(str::to_string).collect();
            for s in sessions {
                f.buffer.keep_all(&s);
            }
            cx.notify();
        });
    }

    pub(super) fn revert_all(&mut self, cx: &mut Context<Self>) {
        self.buffer.update(cx, |f, cx| {
            let sessions: Vec<String> = f.buffer.sessions_in_review().map(str::to_string).collect();
            for s in sessions {
                let _ = f.buffer.revert_all(&s);
            }
            if let Err(e) = f.save() {
                eprintln!("scroll: cannot save {}: {e}", f.path.display());
            }
            cx.notify();
        });
    }

    pub(super) fn render_bar(&self, hi: usize, cx: &mut Context<Self>) -> gpui::Div {
        let t = self.theme;
        let h = &self.hunks[hi];
        let button = |id: &'static str, label: &'static str| button(&t, (id, hi), ButtonKind::Filled, ButtonSize::Small, label);
        let removed = h.base_lines.len();
        let added = h.current_lines.len();
        div()
            .flex()
            .items_center()
            .gap(px(space::S6))
            .font_family(t.style.font_ui)
            .text_size(px(fonts::CAPTION))
            // Buttons first: a narrow pane clips the end of the row.
            .child(div().w(px(space::S4)).h(px(metrics::ICON)).rounded_full().bg(t.origin.agent))
            .child(button("keep", "Keep").on_click(cx.listener(move |this, _, _, cx| this.keep(hi, cx))))
            .child(button("revert", "Revert").on_click(cx.listener(move |this, _, _, cx| this.revert(hi, cx))))
            .child(div().whitespace_nowrap().text_color(t.text_muted).child(format!("Agent change  +{added} −{removed}")))
    }
}

//! The prompt box: its text field, attachments, the send/stop button,
//! slash command completions and recalling the prompts sent.

use std::path::PathBuf;

use gpui::{App, Context, ElementId, ExternalPaths, Hsla, SharedString, Window, div, prelude::*, px};
use yaat_agent::{Attachment, AttachmentContent, Image, SlashCommand};
use yaat_ui::{
    components::{ChipTone, IconShape, Surfaces, chip, icon_button_base, line, popover_row},
    theme::{fonts, metrics, space},
};

use super::{AgentView, EntryKind, SlashCommands};

/// How many completions show at once.
const SLASH_MAX: usize = 8;

/// The commands matching `query` (no slash), names starting with it first,
/// then names containing it; case-insensitive.
fn matching<'a>(commands: &'a [SlashCommand], query: &str) -> Vec<&'a SlashCommand> {
    let q = query.to_lowercase();
    let (mut starts, mut contains): (Vec<_>, Vec<_>) = commands
        .iter()
        .filter(|c| c.name.to_lowercase().contains(&q))
        .partition(|c| c.name.to_lowercase().starts_with(&q));
    starts.sort_by(|a, b| a.name.cmp(&b.name));
    contains.sort_by(|a, b| a.name.cmp(&b.name));
    starts.extend(contains);
    starts.truncate(SLASH_MAX);
    starts
}

/// A step through `len` sent prompts from `at` (`None`: the draft, past the
/// newest). `None` when the step goes nowhere.
fn recall_step(len: usize, at: Option<usize>, up: bool) -> Option<Option<usize>> {
    match (at, up) {
        (None, true) => len.checked_sub(1).map(Some),
        (Some(0), true) => None,
        (Some(i), true) => Some(Some(i - 1)),
        (Some(i), false) if i + 1 < len => Some(Some(i + 1)),
        (Some(_), false) => Some(None),
        (None, false) => None,
    }
}

// Lucide `paperclip` (ISC).
const ATTACH: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551"/></svg>"#;

/// The send arrow and the stop square as one closed outline on a 24 grid,
/// point for point, so one morphs into the other. The arrow retraces its tip
/// (tip, right wing, tip, base, tip, left wing); the square is the same six
/// points spread out (top middle, top right, bottom right, bottom middle,
/// bottom left, top left), so the wings rise into the top corners and the
/// tip slides down into the bottom ones.
const ARROW: [(f32, f32); 6] = [(12., 5.), (19., 12.), (12., 5.), (12., 19.), (12., 5.), (5., 12.)];
const SQUARE: [(f32, f32); 6] = [(12., 6.5), (17.5, 6.5), (17.5, 17.5), (12., 17.5), (6.5, 17.5), (6.5, 6.5)];

/// The send/stop shape at `t` (0: arrow, 1: square), `size` px wide: a
/// round-jointed outline, filling in as it becomes the square.
fn send_stop_icon(t: f32, size: f32, color: Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let s = size / 24.;
            let at = |i: usize| {
                let (a, b) = (ARROW[i], SQUARE[i]);
                bounds.origin + gpui::point(px((a.0 + (b.0 - a.0) * t) * s), px((a.1 + (b.1 - a.1) * t) * s))
            };
            let outline = |mut p: gpui::PathBuilder| {
                p.move_to(at(0));
                (1..6).for_each(|i| p.line_to(at(i)));
                p.close();
                p.build()
            };
            let stroke = gpui::StrokeOptions {
                line_width: 2. * s,
                line_cap: gpui::LineCap::Round,
                line_join: gpui::LineJoin::Round,
                ..Default::default()
            };
            if let Ok(path) = outline(gpui::PathBuilder::fill()) {
                window.paint_path(path, color.opacity(t));
            }
            if let Ok(path) = outline(gpui::PathBuilder::default().with_style(gpui::PathStyle::Stroke(stroke))) {
                window.paint_path(path, color);
            }
        },
    )
    .size(px(size))
}

impl AgentView {
    pub(super) fn attach_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        for path in paths {
            match load_attachment(path) {
                Some(a) => self.attachments.push(a),
                None => {
                    let text = format!("{} ", path.display());
                    self.prompt.update(cx, |p, cx| p.insert(&text, cx));
                }
            }
        }
        cx.notify();
    }

    pub(super) fn attach_image(&mut self, image: &gpui::Image, cx: &mut Context<Self>) {
        self.attachments.push(Attachment {
            name: "Pasted image".into(),
            content: AttachmentContent::Image(Image { media_type: image.format.mime_type().into(), data: image.bytes.clone() }),
        });
        cx.notify();
    }

    /// File chips: a prompt's attachments (removable), or the files a sent one carried.
    pub(super) fn render_files(&self, names: impl Iterator<Item = SharedString>, removable: Option<&str>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div().flex().flex_wrap().gap(px(space::S4)).text_size(px(fonts::SECONDARY)).children(names.enumerate().map(|(i, name)| {
            // A chip wider than the row shortens its name rather than spilling out.
            chip(&t, ChipTone::Accent)
                .child(line(name))
                .when_some(removable, |d, id| {
                    d.child(
                        div()
                            .id(ElementId::NamedInteger(SharedString::from(id.to_string()), i as u64))
                            .flex_none()
                            .cursor_pointer()
                            .text_color(t.text_faint)
                            .hover(|d| d.text_color(t.text))
                            .child("×")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.attachments.len() {
                                    this.attachments.remove(i);
                                }
                                cx.notify();
                            })),
                    )
                })
        }))
    }

    pub(super) fn render_input(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let focused = self.prompt.read(cx).focus_handle().is_focused(window);
        let files: Vec<SharedString> = self.attachments.iter().map(|a| a.name.clone().into()).collect();
        div()
            .flex_none()
            .m(px(metrics::GAP))
            .flex()
            .flex_col()
            .children(self.render_completions(cx))
            .child(
                div()
                    .id("prompt-box")
                    .min_w_0()
                    .capture_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                        let m = &e.keystroke.modifiers;
                        if !(m.control || m.alt || m.shift || m.platform) && this.on_prompt_key(&e.keystroke.key, cx) {
                            cx.stop_propagation();
                        }
                    }))
                    .px(px(metrics::GAP))
                    .rounded(px(t.style.row_radius))
                    .bg(t.card)
                    .border(px(t.style.border_width))
                    .border_color(if focused { t.accent_fill_strong } else { t.hairline })
                    // Files dropped from a file manager attach like pasted ones.
                    .drag_over::<ExternalPaths>(move |d, _, _, _| d.border_color(t.accent))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths(), cx)))
                    .when(!files.is_empty(), |d| d.child(div().pt(px(space::S8)).child(self.render_files(files.into_iter(), Some("unattach"), cx))))
                    .child(self.prompt.clone())
                    // Attach on the left; stop (while a turn runs) and send on the right.
                    // Sending during a turn queues the prompt; stop interrupts the turn.
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(space::S4))
                            .pb(px(space::S6))
                            .child(
                                icon_button_base(&t, "attach", t.style.row_h, IconShape::Round, false)
                                    .child(gpui::svg().data(ATTACH).size(px((t.style.row_h * metrics::ICON_SCALE).round())).text_color(t.text_muted))
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                            )
                            .child(div().flex_1())
                            .child(
                                icon_button_base(&t, "send-stop", t.style.row_h, IconShape::Round, true)
                                    .child(send_stop_icon(self.morph.value, 15., t.text))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.stops() { this.stop(cx) } else { this.submit(cx) }
                                    })),
                            ),
                    ),
            )
    }

    /// The completions for the slash command being typed.
    fn completions<'a>(&self, cx: &'a App) -> Vec<&'a SlashCommand> {
        match (&self.slash_query, cx.try_global::<SlashCommands>()) {
            (Some(q), Some(c)) => matching(&c.0, q),
            _ => Vec::new(),
        }
    }

    /// Replaces the prompt's text, the caret at its end.
    fn set_prompt(&mut self, text: &str, cx: &mut Context<Self>) {
        self.prompt.update(cx, |p, cx| {
            p.clear(cx);
            p.insert(text, cx);
        });
    }

    fn accept_completion(&mut self, name: &str, cx: &mut Context<Self>) {
        self.set_prompt(&format!("/{name} "), cx);
    }

    /// The prompts this tab sent, oldest first.
    fn sent_prompts(&self) -> Vec<SharedString> {
        self.entries
            .iter()
            .filter_map(|e| match &e.kind {
                EntryKind::User(text, ..) if e.parent.is_none() && !text.is_empty() => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Keys the prompt box takes before its text field: the completion list's
    /// Up, Down, Tab, Enter and Escape; else Up and Down through the prompts
    /// sent, while the field is empty or shows one of them unchanged.
    fn on_prompt_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let names: Vec<String> = self.completions(cx).iter().map(|c| c.name.clone()).collect();
        if !names.is_empty() {
            match key {
                "up" => self.slash_selected = self.slash_selected.checked_sub(1).unwrap_or(names.len() - 1),
                "down" => self.slash_selected = (self.slash_selected + 1) % names.len(),
                "tab" | "enter" => {
                    let name = names[self.slash_selected.min(names.len() - 1)].clone();
                    self.accept_completion(&name, cx);
                }
                "escape" => self.slash_query = None,
                _ => return false,
            }
            cx.notify();
            return true;
        }
        if key != "up" && key != "down" {
            return false;
        }
        let prompts = self.sent_prompts();
        let text = self.prompt.read(cx).text(cx);
        // Edited since recalled: the arrows move the caret again.
        let at = self.recalled.filter(|&i| prompts.get(i).is_some_and(|p| **p == text));
        if at.is_none() && !text.trim().is_empty() {
            return false;
        }
        let Some(next) = recall_step(prompts.len(), at, key == "up") else { return at.is_some() };
        self.recalled = next;
        let shown = next.map_or(SharedString::default(), |i| prompts[i].clone());
        self.set_prompt(&shown, cx);
        true
    }

    /// The completion list, above the prompt box.
    fn render_completions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let t = self.theme;
        let commands = self.completions(cx);
        if commands.is_empty() {
            return None;
        }
        let selected = self.slash_selected.min(commands.len() - 1);
        let rows: Vec<_> = commands
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let name = c.name.clone();
                popover_row(&t, ElementId::NamedInteger("slash".into(), i as u64), i == selected)
                    .gap(px(t.style.row_inset * 2.))
                    .child(div().flex_none().text_color(t.text).child(format!("/{}", c.name)))
                    .when(!c.argument_hint.is_empty(), |d| {
                        d.child(line(c.argument_hint.clone()).text_color(t.text_faint))
                    })
                    .child(div().flex_1().min_w_0().truncate().text_color(t.text_muted).child(c.description.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| this.accept_completion(&name, cx)))
            })
            .collect();
        Some(
            div()
                // Apart from the prompt box even where panels lie flush.
                .mb(px(t.style.panel_gap.max(space::S6)))
                .p(px(t.style.row_inset))
                .flex()
                .flex_col()
                .raised(&t)
                .text_size(px(fonts::SECONDARY))
                .children(rows),
        )
    }

    /// The attach button: files from a picker, attached like dropped ones.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update(cx, |this, cx| this.attach_paths(&paths, cx)).ok();
            }
        })
        .detach();
    }
}

/// A file as an attachment: images and PDFs as themselves, text as text.
/// None for folders, other binaries and files past the API's sizes: those go
/// in the prompt as a path the agent can read.
fn load_attachment(path: &std::path::Path) -> Option<Attachment> {
    const MB: u64 = 1 << 20;
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let image = match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    };
    let limit = if image.is_some() { 5 * MB } else if ext == "pdf" { 32 * MB } else { MB / 2 };
    if meta.len() > limit {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let content = match image {
        Some(media_type) => AttachmentContent::Image(Image { media_type: media_type.into(), data }),
        None if ext == "pdf" => AttachmentContent::Pdf(data),
        None => AttachmentContent::Text(String::from_utf8(data).ok()?),
    };
    Some(Attachment { name: path.file_name()?.to_string_lossy().into_owned(), content })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completions_prefix_first() {
        let cmd = |n: &str| SlashCommand { name: n.into(), ..Default::default() };
        let all = [cmd("review"), cmd("code-review:code-review"), cmd("compact"), cmd("Context")];
        let names = |q| matching(&all, q).iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("co"), ["Context", "code-review:code-review", "compact"]);
        assert_eq!(names("review"), ["review", "code-review:code-review"]);
        assert_eq!(names("").len(), 4);
        assert!(names("zzz").is_empty());
    }

    #[test]
    fn recall_walks_like_a_shell() {
        assert_eq!(recall_step(0, None, true), None, "nothing sent");
        assert_eq!(recall_step(3, None, true), Some(Some(2)), "newest first");
        assert_eq!(recall_step(3, Some(2), true), Some(Some(1)));
        assert_eq!(recall_step(3, Some(0), true), None, "stops at the oldest");
        assert_eq!(recall_step(3, Some(1), false), Some(Some(2)));
        assert_eq!(recall_step(3, Some(2), false), Some(None), "back to the draft");
        assert_eq!(recall_step(3, None, false), None);
    }
}

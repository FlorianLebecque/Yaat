//! The settings tab: every registered setting with a control, for the user
//! or the project file, generated from each module's `Settings::FIELDS`
//! (Stele: project/scroll/architecture/registries-commands-menus-settings).
//!
//! Edits go through the file's shared buffer, so an open JSON tab follows,
//! and keep the file's comments and layout. `"[language]"` sections are
//! edited as JSON.

use std::collections::HashMap;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Context, ElementId, Entity, FontWeight, ScrollEvent,
    Subscription, Window, div, prelude::*, px,
};
use scroll_core::{
    buffer::Author,
    settings::{Field, Kind, Source, remove_value, set_value},
};
use scroll_ui::{
    Theme,
    components::ScrollArea,
    motion,
    theme::{fonts, metrics, space},
};
use serde_json::Value;

use crate::{
    appearance,
    buffers::FileBuffer,
    editor::{Editor, EditorEvent},
    registry::{Module, Registry, RunCommand},
    settings,
    viewers::ViewerHost,
};

pub const VIEWER: &str = "settings";

pub struct SettingsModule;

impl Module for SettingsModule {
    fn register(&self, r: &mut Registry) {
        // No extensions: the settings.open_* commands open it.
        r.viewer(VIEWER, "Settings", &[], false, |host, cx| cx.new(|cx| SettingsView::new(host, cx)).into());
    }
}

const MAX_WIDTH: f32 = 720.;
const CONTROL_W: f32 = 240.;
/// The on/off switch's track and knob.
const TOGGLE_W: f32 = 34.;
const TOGGLE_H: f32 = 20.;
const TOGGLE_KNOB: f32 = 16.;
/// A number field's − and + buttons.
const STEP_BUTTON_W: f32 = 26.;
const STEP_BUTTON_H: f32 = 24.;
/// The shown number's minimum width, so the buttons don't jump as it changes.
const NUMBER_W: f32 = 52.;
/// A choice with more options than this sits under its title, not beside it.
const WIDE_CHOICE: usize = 4;
/// A changed row's flash, in the user's tint.
const FLASH: std::time::Duration = std::time::Duration::from_millis(700);

/// A text or list field's input, and the value it was last filled from.
struct Input {
    editor: Entity<Editor>,
    shown: Value,
    _sub: Subscription,
}

pub struct SettingsView {
    source: Source,
    buffer: Option<Entity<FileBuffer>>,
    inputs: HashMap<(&'static str, &'static str), Input>,
    /// The last row changed, and how many changes so far (restarts its flash).
    flash: Option<((&'static str, &'static str), usize)>,
    changes: usize,
    error: Option<String>,
    system_dark: bool,
    scroll: ScrollArea,
    theme: Theme,
}

impl SettingsView {
    fn new(host: ViewerHost, cx: &mut Context<Self>) -> Self {
        let source = if settings::user_path().as_deref() == Some(host.path.as_path()) { Source::User } else { Source::Project };
        // The workspace is building this tab: name it and ask for the buffer after.
        let me = cx.entity().downgrade();
        let theme = host.theme;
        cx.defer(move |cx| {
            host.set_title(if source == Source::User { "User Settings" } else { "Project Settings" }, cx);
            let buffer = host.buffer(cx);
            me.update(cx, |this, cx| {
                this.buffer = buffer;
                cx.notify();
            })
            .ok();
        });
        cx.observe_global::<Registry>(|_, cx| cx.notify()).detach();
        Self {
            source,
            buffer: None,
            inputs: HashMap::new(),
            flash: None,
            changes: 0,
            error: None,
            system_dark: true,
            scroll: ScrollArea::new(22.),
            theme,
        }
    }

    /// Sets `ns.key` in the file (`None`: removes it, so the layers under
    /// show), saves it and applies it at once.
    fn write(&mut self, ns: &'static str, key: &'static str, value: Option<Value>, cx: &mut Context<Self>) {
        let Some(buffer) = self.buffer.clone() else { return };
        let before = buffer.read(cx).buffer.text();
        let after = match &value {
            Some(v) => set_value(&before, ns, key, v),
            None => remove_value(&before, ns, key),
        };
        let result = after.and_then(|after| {
            let path = buffer.read(cx).path.clone();
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            }
            buffer.update(cx, |f, cx| {
                f.buffer.apply_external(Author::User, &before, &after).map_err(|e| format!("{e:?}"))?;
                f.save().map_err(|e| format!("{}: {e}", path.display()))?;
                cx.notify();
                Ok::<_, String>(())
            })?;
            Ok(after)
        });
        match result {
            Ok(text) => {
                self.error = None;
                cx.update_global::<Registry, _>(|r, _| r.load_settings(self.source, Some(&text)));
                appearance::apply(self.system_dark, cx);
                cx.refresh_windows();
                self.changes += 1;
                self.flash = Some(((ns, key), self.changes));
            }
            Err(e) => self.error = Some(format!("Could not save {ns}.{key}: {e}")),
        }
        cx.notify();
    }

    /// A text field's text after Enter, as the value to save.
    fn commit(&mut self, ns: &'static str, key: &'static str, cx: &mut Context<Self>) {
        let Some(input) = self.inputs.get(&(ns, key)) else { return };
        let text = input.editor.read(cx).text(cx);
        let list = matches!(field(cx, ns, key).map(|f| &f.kind), Some(Kind::List));
        let value = if list {
            Some(Value::Array(
                text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(|s| Value::String(s.into())).collect(),
            ))
        } else {
            Some(text.trim()).filter(|s| !s.is_empty()).map(|s| Value::String(s.into()))
        };
        self.write(ns, key, value, cx);
    }

    /// The input for a text or list field, kept showing the file's value
    /// unless it has focus.
    fn input(&mut self, ns: &'static str, key: &'static str, value: &Value, window: &Window, cx: &mut Context<Self>) -> Entity<Editor> {
        let theme = self.theme;
        let input = self.inputs.entry((ns, key)).or_insert_with(|| {
            // The field draws its own placeholder, from the layers under it.
            let editor = cx.new(|cx| {
                let mut e = Editor::new_prompt(theme, cx);
                e.set_placeholder(None);
                e
            });
            let sub = cx.subscribe(&editor, move |this, _, event, cx| match event {
                EditorEvent::Submit => this.commit(ns, key, cx),
                // Escape: back to the saved value.
                EditorEvent::Cancel => {
                    let saved = cx.global::<Registry>().settings.layer_value(this.source, ns, key).cloned();
                    if let Some(input) = this.inputs.get_mut(&(ns, key)) {
                        input.shown = saved.clone().unwrap_or(Value::Null);
                        let text = text_of(&input.shown);
                        input.editor.update(cx, |e, cx| {
                            e.clear(cx);
                            e.insert(&text, cx);
                        });
                    }
                }
                _ => {}
            });
            Input { editor, shown: Value::Bool(false), _sub: sub }
        });
        let editor = input.editor.clone();
        if input.shown != *value && !editor.read(cx).focus_handle().is_focused(window) {
            input.shown = value.clone();
            let text = text_of(value);
            editor.update(cx, |e, cx| {
                e.clear(cx);
                e.insert(&text, cx);
            });
        }
        editor
    }

    fn render_header(&self, problems: Vec<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let scope = |label: &'static str, source: Source, command: &'static str| {
            let on = self.source == source;
            div()
                .id(label)
                .px(px(space::S12))
                .py(px(space::S4))
                .rounded(px(pill_radius(&t)))
                .text_color(if on { t.text } else { t.text_muted })
                .when(on, |d| d.bg(t.accent_fill_strong))
                .when(!on, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(t.card_hover))
                        .on_click(move |_, window, cx| window.dispatch_action(Box::new(RunCommand { id: command.into() }), cx))
                })
                .font_family(t.style.font_label)
                .child(t.style.label(label).into_owned())
        };
        let json = if self.source == Source::User { "settings.edit_user_json" } else { "settings.edit_project_json" };
        let path = self.buffer.as_ref().map(|b| b.read(cx).path.display().to_string()).unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap(px(space::S8))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(space::S12))
                    .child(
                        div()
                            .font_family(t.style.font_display)
                            .text_size(px(fonts::HEADING))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    )
                    .child(
                        div()
                            .flex()
                            .p(px(t.style.row_inset))
                            .rounded(px(t.style.row_radius))
                            .bg(t.card)
                            .child(scope("User", Source::User, "settings.open_user"))
                            .child(scope("Project", Source::Project, "settings.open_project")),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("edit-json")
                            .px(px(space::S10))
                            .py(px(space::S4))
                            .rounded(px(pill_radius(&t)))
                            .cursor_pointer()
                            .text_color(t.text_muted)
                            .hover(|d| d.bg(t.card_hover).text_color(t.text))
                            .on_click(move |_, window, cx| window.dispatch_action(Box::new(RunCommand { id: json.into() }), cx))
                            .font_family(t.style.font_label)
                            .child(t.style.label("Edit JSON").into_owned()),
                    ),
            )
            .child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_faint).child(match self.source {
                Source::User => format!("Every project. A project's settings win over these. {path}"),
                Source::Project => format!("This project, over your user settings. {path}"),
            }))
            .children(self.error.iter().chain(problems.iter()).map(|p| {
                div().text_size(px(fonts::SECONDARY)).text_color(t.warning).child(p.clone())
            }))
    }

    fn render_row(&mut self, ns: &'static str, f: &'static Field, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = self.theme;
        let store = &cx.global::<Registry>().settings;
        let set = store.layer_value(self.source, ns, f.key).cloned();
        let under = store.value_under(self.source, ns, f.key);
        let value = set.clone().unwrap_or_else(|| under.clone());
        let me = cx.entity().downgrade();
        let write = move |v: Option<Value>| {
            let me = me.clone();
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                me.update(cx, |this, cx| this.write(ns, f.key, v.clone(), cx)).ok();
            }
        };
        let id = |part: &str| ElementId::Name(format!("{ns}.{}-{part}", f.key).into());
        // Set here: full strength; inherited: muted.
        let tone = if set.is_some() { t.text } else { t.text_muted };

        let control: AnyElement = match &f.kind {
            Kind::Toggle => {
                let on = value.as_bool().unwrap_or(false);
                let (from, to) = if on { (2., 16.) } else { (16., 2.) };
                div()
                    .id(id("toggle"))
                    .w(px(TOGGLE_W))
                    .h(px(TOGGLE_H))
                    .rounded_full()
                    .relative()
                    .cursor_pointer()
                    .bg(if on { t.accent_fill_strong } else { t.card_hover })
                    .border_1()
                    .border_color(t.hairline)
                    .on_click(write(Some(Value::Bool(!on))))
                    .child(
                        div()
                            .absolute()
                            .top(px(1.))
                            .size(px(TOGGLE_KNOB))
                            .rounded_full()
                            .bg(if on { t.accent } else { t.text_muted })
                            .with_animation(
                                id(if on { "knob-on" } else { "knob-off" }),
                                Animation::new(motion::RESIZE).with_easing(motion::emph_decel()),
                                move |d, p| d.left(px(from + (to - from) * p - 1.)),
                            ),
                    )
                    .into_any_element()
            }
            Kind::Choice(options) => div()
                .flex()
                .flex_wrap()
                .p(px(t.style.row_inset))
                .rounded(px(t.style.row_radius))
                .bg(t.card)
                .children(options.iter().map(|&o| {
                    let on = value.as_str() == Some(o);
                    let pill = div()
                        .id(id(o))
                        .px(px(space::S10))
                        .py(px(space::S4))
                        .rounded(px(pill_radius(&t)))
                        .text_size(px(fonts::SECONDARY))
                        .text_color(if on { tone } else { t.text_muted })
                        .when(!on, |d| d.cursor_pointer().hover(|d| d.bg(t.card_hover)).on_click(write(Some(o.into()))))
                        .child(if (ns, f.key) == ("appearance", "theme") { crate::themes::label(o) } else { label(o) });
                    if !on {
                        return pill.into_any_element();
                    }
                    // The chosen pill's fill fades in.
                    let fill = if set.is_some() { t.accent_fill_strong } else { t.card_hover };
                    pill.with_animation(
                        id(&format!("{o}-on")),
                        Animation::new(motion::FADE_IN).with_easing(motion::emph_decel()),
                        move |d, p| d.bg(fill.opacity(p)),
                    )
                    .into_any_element()
                }))
                .into_any_element(),
            Kind::Number { min, max, step, from } => {
                let n = value.as_f64();
                let at = n.unwrap_or(*from);
                // On the step's grid, without float dust (1.3 + 0.1 saves as 1.4).
                let round = |x: f64| ((x / step).round() * step * 1000.).round() / 1000.;
                let less = round(at - step).clamp(*min, *max);
                let more = round(at + step).clamp(*min, *max);
                let button = |part: &str, glyph: &'static str, to: f64, live: bool| {
                    div()
                        .id(id(part))
                        .w(px(STEP_BUTTON_W))
                        .h(px(STEP_BUTTON_H))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(pill_radius(&t)))
                        .text_color(if live { t.text_muted } else { t.text_faint })
                        .when(live, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(t.card_hover).text_color(t.text))
                                .on_click(write(serde_json::Number::from_f64(to).map(Value::Number)))
                        })
                        .child(glyph)
                };
                let shown = match n {
                    Some(n) => format!("{}", (n * 1000.).round() / 1000.),
                    None => "Auto".into(),
                };
                div()
                    .flex()
                    .items_center()
                    .p(px(space::S2))
                    .rounded(px(t.style.row_radius))
                    .bg(t.card)
                    .child(button("less", "−", less, n.is_none() || less < at))
                    .child(
                        div()
                            .min_w(px(NUMBER_W))
                            .flex()
                            .justify_center()
                            .text_color(tone)
                            .child(shown.clone())
                            // The new number fades up into place.
                            .with_animation(
                                id(&format!("n-{shown}")),
                                Animation::new(motion::FADE_IN).with_easing(motion::emph_decel()),
                                |d, p| d.opacity(0.3 + 0.7 * p).mt(px(space::S4 * (1. - p))),
                            ),
                    )
                    .child(button("more", "+", more, n.is_none() || more > at))
                    .into_any_element()
            }
            Kind::Text { .. } | Kind::List => {
                // Empty: what the layers under say, else what unset means.
                let placeholder: String = match (&f.kind, &under) {
                    (_, Value::String(s)) => s.clone(),
                    (_, Value::Array(_)) => text_of(&under),
                    (Kind::Text { placeholder }, _) => placeholder.to_string(),
                    _ => String::new(),
                };
                let editor = self.input(ns, f.key, &set.clone().unwrap_or(Value::Null), window, cx);
                let focused = editor.read(cx).focus_handle().is_focused(window);
                let empty = editor.read(cx).text(cx).is_empty();
                div()
                    .w(px(CONTROL_W))
                    .relative()
                    .px(px(space::S10))
                    .py(px(space::S4))
                    .rounded(px(t.style.row_radius))
                    .bg(t.card)
                    .border(px(t.style.border_width))
                    .border_color(if focused { t.accent_fill_strong } else { t.hairline })
                    .child(editor)
                    .when(empty, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(space::S10))
                                .top(px(space::S4))
                                .text_color(t.text_faint)
                                .truncate()
                                .child(placeholder),
                        )
                    })
                    .into_any_element()
            }
        };

        let reset = set.is_some().then(|| {
            div()
                .id(id("reset"))
                .px(px(space::S6))
                .rounded(px(t.style.small_radius))
                .cursor_pointer()
                .text_color(t.text_faint)
                .hover(|d| d.bg(t.card_hover).text_color(t.text))
                .on_click(write(None))
                .child("↺")
                .with_animation(id("reset-in"), Animation::new(motion::FADE_IN).with_easing(motion::emph_decel()), |d, p| {
                    d.opacity(p)
                })
        });

        let text = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(space::S2))
            .child(div().text_color(t.text).child(f.title))
            .when(!f.help.is_empty(), |d| {
                d.child(div().text_size(px(fonts::SECONDARY)).text_color(t.text_muted).child(f.help))
            });
        let reset = div().w(px(t.style.icon_button_small())).flex().justify_center().children(reset);
        // A long choice (the themes) would squeeze the title to nothing beside
        // it, so it goes under the title and wraps across the row.
        let wide = matches!(f.kind, Kind::Choice(options) if options.len() > WIDE_CHOICE);

        let flash = self.flash.filter(|(k, _)| *k == (ns, f.key)).map(|(_, n)| n);
        let user = t.origin.user;
        div()
            .px(px(space::S12))
            .py(px(space::S10))
            .rounded(px(t.style.row_radius))
            .map(|d| {
                if wide {
                    d.flex()
                        .flex_col()
                        .gap(px(space::S10))
                        .child(div().flex().items_center().gap(px(space::S16)).child(text).child(reset))
                        .child(control)
                } else {
                    d.flex().items_center().gap(px(space::S16)).child(text).child(reset).child(control)
                }
            })
            .map(|d| match flash {
                // The change flashes in the user's tint (every-action-shows-its-origin).
                Some(n) => d
                    .with_animation(
                        ElementId::Name(format!("{ns}.{}-flash-{n}", f.key).into()),
                        Animation::new(FLASH).with_easing(motion::standard()),
                        move |d, p| d.bg(user.opacity(0.14 * (1. - p))),
                    )
                    .into_any_element(),
                None => d.into_any_element(),
            })
    }
}

/// A pill inside a row-inset track: concentric with the track, never sharper
/// than a small element.
fn pill_radius(t: &Theme) -> f32 {
    (t.style.row_radius - t.style.row_inset).max(t.style.small_radius)
}

/// The field `ns.key` as registered.
fn field(cx: &App, ns: &str, key: &str) -> Option<&'static Field> {
    cx.global::<Registry>().settings.fields().find(|(n, _)| *n == ns)?.1.iter().find(|f| f.key == key)
}

/// A text or list value as its field shows it.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

/// `right_dock` → `Right dock`, `file_tree` → `File tree`.
fn label(s: &str) -> String {
    let s = s.replace('_', " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.theme = *cx.global::<Theme>();
        self.system_dark = appearance::system_is_dark(window);
        let t = self.theme;
        let file = match self.source {
            Source::User => "user settings",
            Source::Project => "project settings",
        };
        let problems: Vec<String> =
            cx.global::<Registry>().settings.problems().into_iter().filter(|p| p.starts_with(file)).collect();
        let sections: Vec<(&'static str, &'static [Field])> =
            cx.global::<Registry>().settings.fields().filter(|(_, f)| !f.is_empty()).collect();
        let mut body = div().w_full().max_w(px(MAX_WIDTH)).flex().flex_col().gap(px(space::S24)).child(self.render_header(problems, cx));
        for (ns, fields) in sections {
            let rows: Vec<AnyElement> = fields.iter().map(|f| self.render_row(ns, f, window, cx)).collect();
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(space::S6))
                    .child(
                        div()
                            .px(px(space::S12))
                            .font_family(t.style.font_label)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_muted)
                            .child(t.style.label(&label(ns)).into_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .p(px(t.style.row_inset))
                            .rounded(px(t.style.panel_radius))
                            .bg(t.card)
                            .border_1()
                            .border_color(t.hairline)
                            .children(rows),
                    ),
            );
        }
        self.scroll.tick(window, cx.reduce_motion());
        self.scroll
            .render(
                "settings",
                window,
                div().flex().justify_center().px(px(metrics::GAP * 3.)).py(px(metrics::GAP * 2.5)).child(body),
            )
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.scroll.wheel(e);
                cx.notify();
            }))
            .size_full()
            .bg(t.editor)
            .font_family(t.style.font_ui)
            .text_size(px(fonts::BODY))
            .text_color(t.text)
            .with_animation(
                "settings-in",
                Animation::new(motion::OPEN).with_easing(motion::emph_decel()),
                |d, p| d.opacity(p),
            )
    }
}

//! The workspace's commands and their keys (docks, tabs, agents, settings,
//! quitting), and where they sit in the menus.

use serde_json::json;
use yaat_core::settings::Source;

use std::rc::Rc;

use super::menus;
use crate::{
    shell::{
        layout::{DockSide, Edge, Target},
        registry::{self, Module, Registry, RunError, TabKindDef},
        workspace::Origin,
        tab::Item,
    },
    viewers::ViewerHost,
};

/// A file in a viewer (Stele: project/yaat/architecture/viewer-tabs): its
/// path, and the viewer's registered id as the detail.
pub const VIEWER: &str = "viewer";

/// The workspace's own commands: docks, tabs, agents, settings, quitting.
pub struct WorkspaceModule;

/// What every agent is told about the diagrams Yaat draws; each kind's own
/// paragraph (`yaat_c4::tools`, `yaat_mermaid::tools`) follows.
const DIAGRAMS: &str = "Yaat draws diagrams itself, live and in the user's theme: when a diagram would help, draw one \
instead of describing it in prose or ASCII art. Choose by what it shows. Architecture (systems, containers, components, \
deployment, a request across them): LikeC4 `.c4` files, drawn in a C4 tab. A process, decision logic or states: a \
Mermaid `flowchart`. Interactions over time: a Mermaid `sequenceDiagram`. Put a Mermaid diagram in a ```mermaid block of \
your reply, where it is drawn, or in a `.md` file to keep it, then `open_file` it. Yaat does not draw other Mermaid types \
(gantt, pie, class, state, ER): use a flowchart instead. Check a diagram before you say it is done: `c4_check` and \
`c4_view` for LikeC4, `mermaid_check` for Mermaid.";

/// What every agent is told about Yaat, and the tools that run its commands.
fn agent_tools(r: &mut Registry) {
    r.mcp().instruct(
        "You run inside Yaat, the editor the user works in, and its `yaat` tools act on it: what they open shows in the \
         user's window, next to your tab. `open_file` opens a file for the user; `commands` lists the editor commands you \
         may run, `run_command` runs one.",
    );
    r.mcp().instruct(DIAGRAMS);
    r.agent_tool(
        "commands",
        "List the Yaat editor commands you may run: id, title, and whether it can run right now.",
        json!({ "type": "object", "properties": {} }),
        |_, w, _, cx| {
            let keys = w.context_keys(cx);
            let registry = cx.global::<Registry>();
            let lines: Vec<String> = registry
                .commands()
                .filter(|c| c.agent_callable)
                .map(|c| {
                    let now = if registry.check(&c.id, Origin::Agent, &keys).is_ok() { "" } else { " (not available now)" };
                    format!("{}: {}{now}", c.id, c.title)
                })
                .collect();
            Ok(lines.join("\n"))
        },
    );
    r.agent_tool(
        "open_file",
        "Open a file for the user in a tab beside yours, in Yaat's viewer for it: a .md file as its preview (its Mermaid \
         diagrams drawn), a .c4 file as its diagram, an image (an SVG too) as the image, a PDF as its pages, else the \
         text editor. With a line, the text editor at that line.",
        json!({
            "type": "object",
            "required": ["path"],
            "properties": {
                "path": { "type": "string", "description": "Absolute, or relative to the project root." },
                "line": { "type": "integer", "description": "1-based; opens the text editor there." }
            }
        }),
        |call, w, _, cx| {
            let path = call.path("path")?;
            if !path.is_file() {
                return Err(format!("{} is not a file", path.display()));
            }
            let line = call.args["line"].as_u64().map(|l| l as u32);
            w.open_file_beside(&path, line, None, cx);
            Ok(format!("Opened {} for the user.", path.display()))
        },
    );
    r.agent_tool(
        "run_command",
        "Run a Yaat editor command by id (from `commands`), as if the user ran it.",
        json!({
            "type": "object",
            "required": ["id"],
            "properties": { "id": { "type": "string", "description": "The command's id, e.g. workspace.toggle_left_dock." } }
        }),
        |call, w, window, cx| {
            let id = call.str("id")?;
            registry::run(id, Origin::Agent, w, window, cx).map(|()| format!("Ran {id}.")).map_err(|e| match e {
                RunError::Unknown => format!("Yaat has no command {id}; `commands` lists them"),
                RunError::Unavailable => format!("{id} cannot run right now"),
                RunError::NotForAgents => format!("{id} is not for agents; `commands` lists those that are"),
            })
        },
    );
}

impl Module for WorkspaceModule {
    fn register(&self, r: &mut Registry) {
        r.tab_kind(TabKindDef {
            id: VIEWER,
            panel: false,
            shows_file: true,
            // A viewer names its tab; until then, the file name.
            title: Rc::new(|kind, _, set| {
                set.cloned().unwrap_or_else(|| {
                    kind.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()
                })
            }),
            // Its viewer gone (a layout from another build): None, and the
            // file opens as text instead.
            build: Rc::new(|w, tab, kind, cx| {
                let path = w.root.join(kind.path.as_deref()?);
                let build = cx.global::<Registry>().viewer_by_id(kind.detail.as_deref()?).map(|v| v.build.clone())?;
                let host = ViewerHost {
                    buffer: w.buffer_source(path.clone(), cx),
                    path,
                    theme: w.theme,
                    set_title: w.title_setter(tab, cx),
                };
                Some(Item::any(build(host, cx)))
            }),
        });
        agent_tools(r);
        r.command("workspace.toggle_left_dock", "Toggle Left Dock", |w, _, cx| w.toggle_dock(DockSide::Left, cx))
            .key("ctrl-b")
            .agent_callable();
        r.command("workspace.toggle_right_dock", "Toggle Right Dock", |w, _, cx| {
            w.toggle_dock(DockSide::Right, cx);
            let right = &w.layout.panes[&w.layout.dock_pane(DockSide::Right)];
            w.focus_agent = right.active_tab().filter(|_| w.layout.dock_visible(DockSide::Right));
        })
        .key("ctrl-j")
        .agent_callable();
        r.command("workspace.toggle_bottom_dock", "Toggle Bottom Dock", |w, _, cx| {
            w.toggle_dock(DockSide::Bottom, cx);
            w.focus_terminal = w.layout.dock_visible(DockSide::Bottom);
        })
        .key("ctrl-`")
        .agent_callable();
        r.command("workspace.close_tab", "Close Tab", |w, _, cx| w.close_active_tab(cx))
            .key("ctrl-w")
            .when("pane.tab_count > 0");
        r.command("agent.new", "New Agent Session", |w, _, cx| w.new_agent(cx)).key("ctrl-shift-j");
        r.command("terminal.new", "New Terminal", |w, _, cx| w.new_terminal(cx)).key("ctrl-shift-`");
        r.command("settings.open_user", "Open User Settings", |w, _, cx| w.open_settings(Source::User, false, cx))
            .key("ctrl-,");
        r.command("settings.open_project", "Open Project Settings", |w, _, cx| {
            w.open_settings(Source::Project, false, cx)
        });
        r.command("settings.edit_user_json", "Edit User Settings JSON", |w, _, cx| {
            w.open_settings(Source::User, true, cx)
        });
        r.command("settings.edit_project_json", "Edit Project Settings JSON", |w, _, cx| {
            w.open_settings(Source::Project, true, cx)
        });
        r.command("app.quit", "Quit Yaat", |_, _, cx| cx.quit()).key("ctrl-q");
        r.command("app.menu_bar", "Open the Menu Bar", |w, _, cx| w.open_menu_bar_from_keyboard(cx)).key("f10");
        menus::register(r);

        // The application menu bar.
        r.menu_bar("app.file", "File", 0);
        r.menu_bar("app.view", "View", 1);
        r.menu_bar("app.agent", "Agent", 2);
        r.submenu("app.file", "app.file.settings", "Settings").group("1_settings");
        r.menu_command("app.file.settings", "settings.open_user").order(0);
        r.menu_command("app.file.settings", "settings.open_project").order(1);
        r.menu_command("app.file.settings", "settings.edit_user_json").group("2_json").order(0);
        r.menu_command("app.file.settings", "settings.edit_project_json").group("2_json").order(1);
        r.menu_command("app.file", "workspace.close_tab").group("2_close");
        r.menu_command("app.file", "app.quit").group("9_quit");
        r.menu_command("app.view", "workspace.toggle_left_dock").group("1_docks").order(0);
        r.menu_command("app.view", "workspace.toggle_right_dock").group("1_docks").order(1);
        r.menu_command("app.view", "workspace.toggle_bottom_dock").group("1_docks").order(2);
        r.menu_command("app.view", "terminal.new").group("2_terminal");
        r.menu_command("app.agent", "agent.new").group("1_new");

        // Tabs and files: commands act on the context menu's target, else
        // on the active tab.
        r.command("tab.close_others", "Close Other Tabs", |w, _, cx| w.close_other_tabs(cx))
            .when("pane.tab_count > 1");
        r.command("tab.close_all", "Close All Tabs", |w, _, cx| w.close_all_tabs(cx)).when("pane.tab_count > 0");
        // Splits follow a region's free space: side docks stack, the bottom
        // dock goes side by side (Stele: project/yaat/architecture/panel-system).
        r.command("tab.split_right", "Split Right", |w, _, cx| w.split_tab(Edge::Right, cx))
            .when("pane.tab_count > 1 && (pane.region == 'center' || pane.region == 'bottom')");
        r.command("tab.split_down", "Split Down", |w, _, cx| w.split_tab(Edge::Bottom, cx))
            .when("pane.tab_count > 1 && pane.region != 'bottom'");
        r.command("tab.move_to_left_dock", "Left Dock", |w, _, cx| w.move_tab_to(Target::Dock(DockSide::Left), cx))
            .when("tab.kind && pane.region != 'left'");
        r.command("tab.move_to_right_dock", "Right Dock", |w, _, cx| {
            w.move_tab_to(Target::Dock(DockSide::Right), cx)
        })
        .when("tab.kind && pane.region != 'right'");
        r.command("tab.move_to_bottom_dock", "Bottom Dock", |w, _, cx| {
            w.move_tab_to(Target::Dock(DockSide::Bottom), cx)
        })
        .when("tab.kind && pane.region != 'bottom'");
        r.command("tab.move_to_editor_area", "Editor Area", |w, _, cx| {
            let pane = w.layout.active_center;
            w.move_tab_to(Target::Pane { pane, index: None }, cx)
        })
        .when("tab.kind && pane.region != 'center'");
        r.command("file.copy_path", "Copy Path", |w, _, cx| w.copy_target_path(false, cx)).when("resource.path");
        r.command("file.copy_relative_path", "Copy Relative Path", |w, _, cx| w.copy_target_path(true, cx))
            .when("resource.path");
        r.command("file.reveal_in_tree", "Reveal in File Tree", |w, _, cx| w.reveal_in_tree(cx))
            .when("resource.path");

        for (menu, group) in [("tab", "1_close"), ("editor", "3_close")] {
            r.menu_command(menu, "workspace.close_tab").group(group).order(0);
        }
        r.menu_command("tab", "tab.close_others").group("1_close").order(1);
        for menu in ["tab", "editor"] {
            r.menu_command(menu, "tab.split_right").group("2_layout").order(0);
            r.menu_command(menu, "tab.split_down").group("2_layout").order(1);
        }
        r.submenu("tab", "tab.move_to", "Move To").group("2_layout").order(2);
        r.menu_command("tab.move_to", "tab.move_to_editor_area").order(0);
        r.menu_command("tab.move_to", "tab.move_to_left_dock").order(1);
        r.menu_command("tab.move_to", "tab.move_to_right_dock").order(2);
        r.menu_command("tab.move_to", "tab.move_to_bottom_dock").order(3);
        for (menu, group) in [("tab", "3_path"), ("editor", "1_path")] {
            r.menu_command(menu, "file.copy_path").group(group).order(0);
            r.menu_command(menu, "file.copy_relative_path").group(group).order(1);
            r.menu_command(menu, "file.reveal_in_tree").group(group).order(2);
        }
        r.command("file.open", "Open", |w, _, cx| w.open_target(false, cx)).when("resource.path && !resource.is_dir");
        r.command("file.open_to_side", "Open to the Side", |w, _, cx| w.open_target(true, cx))
            .when("resource.path && !resource.is_dir");
        r.command("file.reveal_in_file_manager", "Reveal in File Manager", |w, _, cx| {
            if let Some((path, _)) = w.target_path(cx) {
                cx.reveal_path(&path);
            }
        })
        .when("resource.path");
        r.menu_command("file_tree.entry", "file.open").group("1_open").order(0).when("!resource.is_dir");
        r.menu_command("file_tree.entry", "file.open_to_side").group("1_open").order(1).when("!resource.is_dir");

        // Open With (Stele: project/yaat/architecture/viewer-tabs): the text
        // editor, then each viewer registered for the file (`Registry::viewer`).
        r.command("file.open_in_editor", "Text Editor", |w, _, cx| w.open_target_with(Some(""), cx))
            .when("resource.path && !resource.is_dir");
        r.menu_command(registry::OPEN_WITH, "file.open_in_editor").group("1_editor");
        r.submenu("file_tree.entry", registry::OPEN_WITH, "Open With").group("1_open").order(2);
        r.submenu("tab", registry::OPEN_WITH, "Open With").group("0_open");
        r.submenu("editor", registry::OPEN_WITH, "Open With").group("0_open");
        r.menu_command("file_tree.entry", "file.reveal_in_file_manager").group("2_reveal");
        r.command("file.move_to_trash", "Move to Trash", |w, _, cx| w.move_target_to_trash(cx)).when("resource.path");
        r.menu_command("file_tree.entry", "file.move_to_trash").group("4_trash").order(1);
        r.command("file.new_file", "New File…", |w, window, cx| w.new_in_tree(false, window, cx));
        r.command("file.new_folder", "New Folder…", |w, window, cx| w.new_in_tree(true, window, cx));
        r.command("file.rename", "Rename…", |w, window, cx| w.rename_in_tree(window, cx)).when("resource.path").key("f2");
        r.menu_command("file_tree.entry", "file.new_file").group("0_new").order(0);
        r.menu_command("file_tree.entry", "file.new_folder").group("0_new").order(1);
        r.menu_command("file_tree.entry", "file.rename").group("4_trash").order(0);
        r.menu_command("file_tree.entry", "file.copy_path").group("3_path").order(0);
        r.menu_command("file_tree.entry", "file.copy_relative_path").group("3_path").order(1);

        r.menu_command("pane.strip", "tab.close_all").group("1_close");
        r.menu_command("pane.strip", "agent.new").group("2_new");
    }
}

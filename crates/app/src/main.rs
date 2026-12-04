mod agent_graph;
mod agent_view;
mod appearance;
mod buffers;
mod c4_view;
mod editor;
mod file_tree;
mod graph_paint;
mod layout;
mod registry;
mod sessions_view;
mod settings;
mod settings_view;
mod markdown;
mod markdown_view;
mod terminal_view;
mod themes;
mod mermaid;
mod viewers;
mod workspace;

use gpui::{App, Bounds, WindowBounds, WindowDecorations, WindowOptions, prelude::*, px, size};

use agent_view::AgentModule;
use appearance::AppearanceModule;
use c4_view::C4Module;
use markdown_view::MarkdownModule;
use editor::EditorModule;
use file_tree::FileTreeModule;
use registry::Registry;
use terminal_view::TerminalModule;
use workspace::{Workspace, WorkspaceModule};

/// Initial window size.
const WINDOW_W: f32 = 1280.;
const WINDOW_H: f32 = 800.;

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        // Every feature registers its commands, keys and settings here.
        Registry::install(
            &[&WorkspaceModule, &AppearanceModule, &EditorModule, &FileTreeModule, &C4Module, &MarkdownModule, &TerminalModule, &AgentModule, &settings_view::SettingsModule],
            settings::user_path().as_deref(),
            cx,
        );

        let root = std::env::args()
            .nth(1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().expect("no current dir"));
        let root = root.canonicalize().unwrap_or(root);

        let bounds = Bounds::centered(None, size(px(WINDOW_W), px(WINDOW_H)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // The theme's: transparent + compositor blur for translucent
                // styles (Hyprland blurs any transparent window per
                // `decoration:blur`; KDE honours the blur protocol; GNOME
                // shows plain transparency), else opaque. A theme switch
                // changes it (`appearance::step`).
                window_background: appearance::startup_background(cx),
                // We draw our own title bar.
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("scroll".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Workspace::new(root, window, cx)),
        )
        .expect("failed to open window");
        cx.activate(true);
    });
}

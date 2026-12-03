mod agent_view;
mod appearance;
mod buffers;
mod c4_view;
mod editor;
mod file_tree;
mod layout;
mod registry;
mod settings;
#[allow(dead_code)] // Used by the preview tab and agent replies, next.
mod markdown;
mod viewers;
mod workspace;

use gpui::{
    App, Bounds, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, prelude::*, px, size,
};

use appearance::AppearanceModule;
use c4_view::C4Module;
use editor::EditorModule;
use file_tree::FileTreeModule;
use registry::Registry;
use workspace::{Workspace, WorkspaceModule};

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        // Every feature registers its commands, keys and settings here.
        Registry::install(
            &[&WorkspaceModule, &AppearanceModule, &EditorModule, &FileTreeModule, &C4Module],
            settings::user_path().as_deref(),
            cx,
        );

        let root = std::env::args()
            .nth(1)
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().expect("no current dir"));
        let root = root.canonicalize().unwrap_or(root);

        let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // Transparent + compositor blur. On Hyprland, any transparent
                // window is blurred per `decoration:blur`; KDE honours the
                // blur protocol; GNOME shows plain transparency.
                window_background: WindowBackgroundAppearance::Blurred,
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

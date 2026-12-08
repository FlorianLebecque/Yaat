mod agent_graph;
mod agent_sounds;
mod agent_tasks;
mod agent_view;
mod ask;
mod appearance;
mod buffers;
mod c4_view;
mod editor;
mod encoding;
mod file_tree;
mod diff_view;
mod git;
mod graph_view;
mod history_view;
mod image_view;
mod issues;
mod scm_view;
mod graph_paint;
mod layout;
mod lsp;
mod registry;
mod sessions_view;
mod settings;
mod settings_view;
mod markdown;
mod markdown_view;
mod project_icons;
mod project_switcher;
mod problems;
mod references;
mod terminal_view;
mod terminals_view;
mod text_select;
mod themes;
mod mermaid;
mod viewers;
mod watch;
mod workspace;
mod zoom;

use std::borrow::Cow;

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

/// The typefaces Yaat bundles for its themes (`assets/fonts/`, SIL OFL,
/// static weights: GPUI picks a face by weight and applies no variation axes).
/// Inter and JetBrains Mono come from the system.
const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/ChakraPetch-Regular.ttf"),
    include_bytes!("../assets/fonts/ChakraPetch-Medium.ttf"),
    include_bytes!("../assets/fonts/ChakraPetch-SemiBold.ttf"),
    include_bytes!("../assets/fonts/ChakraPetch-Bold.ttf"),
    include_bytes!("../assets/fonts/NunitoSans-Regular.ttf"),
    include_bytes!("../assets/fonts/NunitoSans-Medium.ttf"),
    include_bytes!("../assets/fonts/NunitoSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/NunitoSans-Bold.ttf"),
    include_bytes!("../assets/fonts/Righteous-Regular.ttf"),
    include_bytes!("../assets/fonts/SpaceGrotesk-Regular.ttf"),
    include_bytes!("../assets/fonts/SpaceGrotesk-Medium.ttf"),
    include_bytes!("../assets/fonts/SpaceGrotesk-SemiBold.ttf"),
    include_bytes!("../assets/fonts/SpaceGrotesk-Bold.ttf"),
];

/// Initial window size.
const WINDOW_W: f32 = 1280.;
const WINDOW_H: f32 = 800.;

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        // The name desktop notifications carry; the windows' app id.
        cx.set_app_identity("yaat", "Yaat");
        // Before any window, so the first frame finds the themes' fonts.
        if let Err(e) = cx.text_system().add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect()) {
            eprintln!("scroll: cannot load the bundled fonts: {e:#}");
        }
        // Every feature registers its commands, keys and settings here.
        Registry::install(
            &[&WorkspaceModule, &AppearanceModule, &EditorModule, &FileTreeModule, &C4Module, &MarkdownModule, &image_view::ImageModule, &TerminalModule, &AgentModule, &text_select::TextSelectModule, &settings_view::SettingsModule, &project_switcher::ProjectsModule, &lsp::LspModule, &git::GitModule, &issues::IssuesModule, &encoding::EncodingModule],
            settings::user_path().as_deref(),
            cx,
        );

        cx.on_system_notification_response(workspace::on_notification_click);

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
                app_id: Some("yaat".into()),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Workspace::new(root, window, cx)),
        )
        .expect("failed to open window");
        cx.activate(true);
    });
}

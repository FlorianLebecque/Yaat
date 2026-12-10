mod agent;
mod editor;
mod files;
mod git;
mod lang;
mod render;
mod shell;
mod terminal;
mod viewers;

use std::borrow::Cow;

use gpui::{App, Bounds, WindowBounds, WindowDecorations, WindowOptions, prelude::*, px, size};

use agent::view::AgentModule;
use shell::appearance::AppearanceModule;
use viewers::c4::C4Module;
use viewers::markdown::MarkdownModule;
use editor::EditorModule;
use files::tree::FileTreeModule;
use shell::registry::Registry;
use terminal::view::TerminalModule;
use shell::workspace::{Workspace, WorkspaceModule};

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "mcp") {
        std::process::exit(mcp_bridge(&args[1..]));
    }
    gpui_platform::application().run(|cx: &mut App| {
        // The name desktop notifications carry; the windows' app id.
        cx.set_app_identity("yaat", "Yaat");
        // Before any window, so the first frame finds the themes' fonts.
        if let Err(e) = cx.text_system().add_fonts(FONTS.iter().map(|f| Cow::Borrowed(*f)).collect()) {
            eprintln!("scroll: cannot load the bundled fonts: {e:#}");
        }
        // Every feature registers its commands, keys and settings here.
        Registry::install(
            &[&WorkspaceModule, &AppearanceModule, &EditorModule, &FileTreeModule, &C4Module, &MarkdownModule, &viewers::image::ImageModule, &viewers::pdf::PdfModule, &TerminalModule, &AgentModule, &render::text_select::TextSelectModule, &shell::settings_view::SettingsModule, &files::projects::ProjectsModule, &lang::lsp::LspModule, &git::GitModule, &git::issues::IssuesModule, &editor::encoding::EncodingModule],
            shell::settings::user_path().as_deref(),
            cx,
        );

        cx.on_system_notification_response(shell::workspace::on_notification_click);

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
                // changes it (`shell::appearance::step`).
                window_background: shell::appearance::startup_background(cx),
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

/// `yaat mcp --socket <path> --session <token> --root <folder>`: Yaat's agent
/// tools for an agent that starts MCP servers as processes (an ACP agent),
/// over stdio, from the Yaat process listening at the socket.
fn mcp_bridge(args: &[String]) -> i32 {
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let (Some(socket), Some(token), Some(root)) = (flag("--socket"), flag("--session"), flag("--root")) else {
        eprintln!("usage: yaat mcp --socket <path> --session <token> --root <folder>");
        return 2;
    };
    let root = std::path::Path::new(root);
    match yaat_mcp::socket::bridge(std::path::Path::new(socket), token, root, std::io::stdin(), std::io::stdout()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("yaat mcp: {socket}: {e}");
            1
        }
    }
}

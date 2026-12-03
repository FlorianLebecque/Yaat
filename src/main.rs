mod theme;
mod workspace;

use gpui::{
    App, Application, Bounds, KeyBinding, WindowBackgroundAppearance, WindowBounds,
    WindowDecorations, WindowOptions, prelude::*, px, size,
};

use workspace::{Quit, ToggleAgentPanel, ToggleSidebar, Workspace};

fn main() {
    Application::new().run(|cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-b", ToggleSidebar, None),
            KeyBinding::new("ctrl-j", ToggleAgentPanel, None),
            KeyBinding::new("ctrl-q", Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| cx.quit());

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

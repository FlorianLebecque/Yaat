# Yaat

GPU-rendered code and agent editor in Rust, on GPUI.

## Knowledge lives in Stele

Architecture decisions, specs and build facts are in the Stele project `project/yaat`. Read `project/yaat/conventions` first, then search the project before designing or changing anything. Record new decisions and findings there, not in this file or in local memory.

## Build and run

```sh
cargo build
cargo run             # opens the current folder
cargo run -- <path>   # opens another folder
```

Keys: `ctrl-b` left dock (file tree), `ctrl-j` right dock (agent), `ctrl-shift-j` new agent, `` ctrl-` `` bottom dock (a terminal when empty), `` ctrl-shift-` `` new terminal, `ctrl-w` close tab, `ctrl-shift-g` Source Control (changes, commit, branches, stashes, working trees; the status bar's branch opens its branches), `ctrl-alt-p` the Projects panel to switch project (recent ones, then every project under `projects.roots`; also an activity bar icon), `f12` or ctrl click go to definition (hovering code shows its problems and docs), `ctrl-,` settings tab, `ctrl-q` quit. Every key runs a registered command (`registry.rs`).

Settings: `~/.config/yaat/settings.json` (user) and `<project>/.yaat/settings.json`, JSON with comments, `"[rust]"`-style language sections; edits apply live. Opening one creates it with every setting listed. The settings tab edits them with controls generated from each module's `Settings::FIELDS`; File › Settings › Edit … JSON opens the text. `appearance.theme` picks `solid` (default), `glass`, a shipped theme file (`crates/app/themes/<name>.json`, embedded: Nord, Dracula, …) or a user one `~/.config/yaat/themes/<name>.json`, which overrides a shipped one of the same name (View › New Theme… writes one); `appearance.mode` is `system`, `light` or `dark`.

Fonts: the themes' typefaces (Space Grotesk, Chakra Petch, Righteous, Nunito Sans; static TTFs, OFL) are bundled in `crates/app/assets/fonts/` and registered in `main.rs`; Inter and JetBrains Mono come from the system.

The layout (tabs, splits, dock sizes, expanded folders) is saved per project in `~/.local/state/yaat/layouts/`.

## Layout

Cargo workspace (Stele: `project/yaat/architecture/crate-layout`):

- `crates/core`: editor model, no GPUI. `project.rs` lists folders, `projects.rs` the projects to switch to (recent, scanned as a folder tree, filtered; `projects/detect.rs` the rules saying what a project is, `projects/metadata.rs` its version and branch), `tree.rs` the file tree model, `buffer.rs` the text buffer (authored transactions, per-author undo), `review.rs` agent review (baselines, hunks, keep/revert), `editing.rs` selections and editing commands, `fresh.rs` recently inserted and deleted text (for motion), `markdown.rs` Markdown as styled blocks, `text_select.rs` selections over rendered text pieces (order, copy text), `syntax.rs` tree-sitter highlighting, `settings.rs` the layered settings store, `when.rs` `when` conditions, `git.rs` git through the `git` command (repos, status, hunks and staging, commits, branches, stashes, working trees, conflicts, blame, history, graph lanes).
- `crates/agent`: agent interface and backends, no GPUI. `claude/` runs Claude Code over stream-json; `cargo run -p yaat-agent --example claude -- <dir> <prompt>` drives one from the terminal. `acp/` runs any other agent over ACP (OpenCode: `opencode acp`); `--example opencode -- <dir> [--model <id>] <prompt>` drives one.
- `crates/lsp`: language servers over LSP, no GPUI. `Client` runs one server on stdio (handshake, document sync, diagnostics, hover, definition); `servers.rs` the usual server per language (`lsp.servers` overrides). `cargo run -p yaat-lsp --example lsp -- <language> <root> <file> <line> <column>` drives one from the terminal.
- `crates/terminal`: the terminal, no GPUI. A shell on a PTY emulated by `alacritty_terminal`; `Screen` is the snapshot the view draws, `keys.rs` turns keystrokes into the bytes programs expect.
- `crates/graph`: runs Graphviz `dot -Tjson` and reads boxes and edge splines back (`Rect`, `EdgePath`), for `crates/c4`, `crates/mermaid` and the agent graph. No GPUI.
- `crates/ui`: design tokens (`theme.rs`: `Theme` colours incl. syntax, `Style` the design language, the built-in Glass and Solid), motion curves (`motion.rs`), smooth scroll model (`scroll.rs`), shared components (`components.rs`).
- `crates/app`: the `yaat` binary. `main.rs` starts the app and installs the modules; `registry.rs` the module registry (commands, keys, settings, status bar items, hooks run when a project opens); `git.rs` the project's git repos and their status (refreshed on file events, auto-fetch), the branch, sync and blame in the status bar, and how git views ask the workspace to open tabs; `scm_view.rs` the Source Control tab; `diff_view.rs` a file's diff (not staged, staged, or a commit's; split when wide); `history_view.rs` a file's history; `graph_view.rs` a repo's commit graph; `settings.rs` settings files and watching; `settings_view.rs` the settings tab; `themes.rs` theme files and lookup by name, `appearance.rs` the theme in use (selection, mode, switching); `workspace.rs` is the root view (docks, panes, tab drag and drop, resizing); `project_switcher.rs` the Projects panel (the Automatic Projects Bar extension made part of Yaat: recent projects, then the tree of projects found, filtered; opens one here or in a new window; the title bar tint), `project_icons.rs` its project type icons; `layout.rs` the panel model, GPUI-free and saved as JSON; `editor.rs` a file tab, with agent changes inline to keep or revert; `buffers.rs` the open files' shared buffers; `lsp.rs` the project's language servers (started per language as files open, fed every change, holding diagnostics); `agent_view.rs` an agent tab (one Claude Code session); `agent_tasks.rs` its subagents and background commands, GPUI-free; `ask.rs` Claude's AskUserQuestion (picks, answers), GPUI-free; `sessions_view.rs` the Agents tab (open and past sessions, reopened from `yaat-agent`'s `claude/history.rs`); `terminal_view.rs` a terminal tab (one shell, drawn cell by cell); `terminals_view.rs` the Terminals tab (the open terminals, a new one); `file_tree.rs` the tree tab; `markdown.rs` the Markdown renderer (preview tabs, agent replies), `text_select.rs` selecting rendered text (pieces record their layout and paint the selection; Copy, Select All), `markdown_view.rs` the `.md` preview tab; `mermaid.rs` draws Mermaid diagrams (laid out by `crates/mermaid`, GPUI-free); `graph_paint.rs` paints every graph edge (spline, arrowhead); `zoom.rs` the camera and drill-down zoom (into a card and back) shared by the C4 tab and the agent graph, GPUI-free; `agent_graph.rs` the agent graph modal (subagents), whose nodes drill into their transcripts and whose shell also holds the background commands.

GPUI comes from the Zed repo at a pinned commit; `rust-toolchain.toml` matches that commit's Rust version. Move both together.

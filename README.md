![Yaat icon: a boat whose decks are lines of code](crates/app/assets/icon/yaat.svg)

# Yaat

A GPU-rendered code and agent editor, written in Rust on [GPUI](https://www.gpui.rs).

![Yaat: the file tree, a Rust file and a Claude Code session that read an image](docs/screenshots/editor-and-agent.png)

Yaat is an editor built around coding agents. Claude Code, OpenCode or any other agent that speaks ACP runs in a tab beside your code. Its edits show up inline for you to keep or revert, and it reaches the editor through Yaat's own tools. Everything is drawn on the GPU: text, diagrams, PDFs and images.

## Features

**Editor.** Tree-sitter highlighting, language servers (problems, hover, go to definition, references, rename, completion, code actions, inlay hints), folds, a minimap, git marks and blame. Several encodings and line endings are supported, and unsaved changes survive a restart.

**Agents.**
- One Claude Code session per tab, with its model, mode and effort. Other agents run over ACP (OpenCode first).
- The agent's edits are reviewed hunk by hunk inside the file: keep or revert each one.
- Subagents and background commands form a graph you can drill into.
- Images show in the feed: the ones you paste or drop on a prompt, and the ones tools return.
- Past sessions reopen from history.
- Agents get Yaat's tools over MCP: open a file for you, run an editor command, check and open diagrams.

**Diagrams and viewers.**
- LikeC4 architecture diagrams, with drill-down zoom between views.
- Mermaid flowcharts and sequence diagrams, drawn in Markdown previews and in agent replies.
- Images, SVG (redrawn sharp at any size) and PDF (rendered with [hayro](https://github.com/LaurenzV/hayro), pure Rust).

![A PDF and the SVG icon, side by side](docs/screenshots/pdf-and-svg.png)

![Yaat's own architecture as a LikeC4 system context view](docs/screenshots/c4.png)

**Git.** Source control (stage hunks, commit, branches, stashes, working trees, conflicts), diffs that split when the view is wide, file history, a commit graph and the remote's issues.

**Workspace.** Docks and splits with drag and drop. Terminals. A Projects panel that switches between every project under your roots. Settings that apply live. Themes: Solid, Glass, Nord, Dracula, Catppuccin, Tokyo Night and more, plus your own.

## Build and run

Yaat builds with the Rust version pinned in `rust-toolchain.toml`, which rustup picks up by itself. It runs on Linux, on Wayland or X11, and needs GPUI's system libraries (Vulkan, xkbcommon, fontconfig).

```sh
cargo build
cargo run             # opens the current folder
cargo run -- <path>   # opens another folder
cargo test --workspace
```

At run time, Yaat calls these when they are installed:

| Tool | For |
| --- | --- |
| `git` | everything under source control |
| `claude` ([Claude Code](https://claude.com/claude-code)) | Claude agent tabs |
| `opencode` | OpenCode agent tabs |
| `dot` ([Graphviz](https://graphviz.org)) | laying out C4 and Mermaid diagrams and the agent graph |
| a language server per language | `rust-analyzer`, `typescript-language-server`, … (`lsp.servers` overrides them) |

## Keys

| Key | Does |
| --- | --- |
| `ctrl-b` | left dock (file tree) |
| `ctrl-j` / `ctrl-shift-j` | right dock (agent) / new agent |
| `` ctrl-` `` / `` ctrl-shift-` `` | bottom dock (a terminal when empty) / new terminal |
| `ctrl-shift-g` | Source Control |
| `ctrl-alt-p` | switch project |
| `f12`, ctrl click | go to definition |
| `ctrl-.` | code actions |
| `ctrl-shift-m` | Problems |
| `ctrl-,` | settings |
| `ctrl-w` / `ctrl-q` | close tab / quit |

Every key runs a registered command, so agents can run the same commands.

## Settings

User settings live in `~/.config/yaat/settings.json` and project settings in `<project>/.yaat/settings.json`. Both are JSON with comments, take `"[rust]"`-style language sections, and apply live. The settings tab (`ctrl-,`) edits them with controls. `appearance.theme` picks a shipped theme or one of yours in `~/.config/yaat/themes/` (View › New Theme… starts one), and `appearance.mode` picks `system`, `light` or `dark`.

## How it is built

A Cargo workspace. Apart from `app` and `ui`, no crate depends on GPUI, so they are tested without a window.

```mermaid
flowchart LR
  app_crate[app: the yaat binary]
  ui_crate[ui: theme, motion, components]
  core_crate[core: text, git, settings, tree]
  agent_crate[agent: Claude Code, ACP]
  mcp_crate[mcp: tools agents call]
  lsp_crate[lsp: language servers]
  terminal_crate[terminal: PTY]
  c4_crate[c4: LikeC4]
  mermaid_crate[mermaid]
  graph_crate[graph: Graphviz]
  pdf_crate[pdf: hayro]
  app_crate --> ui_crate
  app_crate --> core_crate
  app_crate --> agent_crate
  app_crate --> mcp_crate
  app_crate --> lsp_crate
  app_crate --> terminal_crate
  app_crate --> c4_crate
  app_crate --> mermaid_crate
  app_crate --> pdf_crate
  app_crate --> graph_crate
  agent_crate --> mcp_crate
  c4_crate --> graph_crate
  c4_crate --> mcp_crate
  mermaid_crate --> graph_crate
  mermaid_crate --> mcp_crate
```

GPUI comes from the Zed repository at a pinned commit; the toolchain moves with it.

## License

Apache-2.0. The bundled fonts (Space Grotesk, Chakra Petch, Righteous, Nunito Sans) are under the SIL Open Font License; see `crates/app/assets/fonts/`.

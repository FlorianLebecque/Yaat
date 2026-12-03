# Scroll

GPU-rendered code and agent editor in Rust, on GPUI.

## Knowledge lives in Stele

Architecture decisions, specs and build facts are in the Stele project `project/scroll`. Read `project/scroll/conventions` first, then search the project before designing or changing anything. Record new decisions and findings there, not in this file or in local memory.

## Build and run

```sh
cargo build
cargo run             # opens the current folder
cargo run -- <path>   # opens another folder
```

Keys: `ctrl-b` file sidebar, `ctrl-j` agent panel, `ctrl-q` quit.

## Layout

Cargo workspace (Stele: `project/scroll/architecture/crate-layout`):

- `crates/core`: editor model, no GPUI. `project.rs` lists folders.
- `crates/agent`: agent interface and backends, no GPUI. `claude/` runs Claude Code over stream-json; `cargo run -p scroll-agent --example claude -- <dir> <prompt>` drives one from the terminal.
- `crates/ui`: design tokens (`theme.rs`), motion curves (`motion.rs`), shared components (`components.rs`).
- `crates/app`: the `scroll` binary. `main.rs` starts the app and window; `workspace.rs` is the root view.

GPUI comes from the Zed repo at a pinned commit; `rust-toolchain.toml` matches that commit's Rust version. Move both together.

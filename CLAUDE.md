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

- `src/main.rs`: app start, key bindings, window options.
- `src/theme.rs`: colors and fonts.
- `src/workspace.rs`: root view (title bar, sidebar, editor, agent panel).
- `vendor/xattr`: patched dependency, see `project/scroll/build/xattr-vendored-for-libc` in Stele.

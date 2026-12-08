//! Drives a language server from the terminal:
//! `cargo run -p yaat-lsp --example lsp -- <language> <root> <file> <line> <column>`
//! (1-based line and column, in characters). Prints the file's diagnostics,
//! then the hover, the definition, the references and what renaming it
//! would change at that place (nothing is written), the first completions
//! there, then the file formatted.

use std::{path::PathBuf, time::Duration};

use yaat_lsp::{Client, Position, ServerEvent, servers, to_offset, to_position};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [language, root, file, line, column] = args.as_slice() else {
        anyhow::bail!("usage: lsp <language> <root> <file> <line> <column>");
    };
    let root = PathBuf::from(root).canonicalize()?;
    let file = PathBuf::from(file).canonicalize()?;
    let text = std::fs::read_to_string(&file)?;
    let server = servers::for_language(language, &[]).ok_or_else(|| anyhow::anyhow!("no server for {language}"))?;
    println!("· {}", server.command.join(" "));
    let (client, events) = Client::spawn(&server.command, &root)?;
    pollster::block_on(client.initialize(&root))?;
    println!("· positions in {:?}", client.encoding());
    client.did_open(&file, server.language_id, 1, &text);

    // Diagnostics come when the server is ready: wait a while for them.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut problems = Vec::new();
    while std::time::Instant::now() < deadline {
        match events.try_recv() {
            // Servers often clear a file's problems first, then report them.
            Ok(ServerEvent::Diagnostics { path, diagnostics }) if path == file && !diagnostics.is_empty() => {
                println!("· {} diagnostics", diagnostics.len());
                for d in &diagnostics {
                    println!("  {:?} {}:{} {}", d.severity, d.range.start.line + 1, d.range.start.character + 1, d.message);
                    println!("    readable: {:?}", yaat_lsp::readable(d));
                }
                problems = diagnostics;
                break;
            }
            Ok(ServerEvent::Exited) => anyhow::bail!("the server stopped"),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }

    // The place asked, in characters, as the server counts.
    let line: usize = line.parse()?;
    let column: usize = column.parse()?;
    let line_text = text.lines().nth(line - 1).unwrap_or("");
    let byte = line_text.char_indices().nth(column - 1).map_or(line_text.len(), |(i, _)| i);
    let line_start = text.lines().take(line - 1).map(|l| l.len() + 1).sum::<usize>();
    let at = to_position(&text, line_start + byte, client.encoding());
    // A server still indexing has no answer yet: ask again a few times.
    let mut hover = None;
    for _ in 0..20 {
        hover = pollster::block_on(client.hover(&file, at))?;
        if hover.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    match hover {
        Some(hover) => println!("· hover\n{hover}"),
        None => println!("· no hover"),
    }
    for loc in pollster::block_on(client.definition(&file, at))? {
        let target = std::fs::read_to_string(&loc.path).unwrap_or_default();
        let offset = to_offset(&target, loc.range.start, client.encoding());
        println!("· definition {}:{} (byte {offset})", loc.path.display(), loc.range.start.line + 1);
    }
    for loc in pollster::block_on(client.references(&file, at))? {
        println!("· reference {}:{}:{}", loc.path.display(), loc.range.start.line + 1, loc.range.start.character + 1);
    }
    println!("· rename: {:?}", pollster::block_on(client.prepare_rename(&file, at))?);
    for file in pollster::block_on(client.rename(&file, at, "renamed")).unwrap_or_default() {
        println!("· rename edits {} in {}", file.edits.len(), file.path.display());
    }
    let list = pollster::block_on(client.completion(&file, at, None))?;
    println!("· {} completions{}, triggered by {:?}", list.items.len(), if list.incomplete { " (incomplete)" } else { "" }, client.completion_triggers());
    for item in list.items.iter().take(8) {
        let imports = pollster::block_on(client.completion_imports(item)).unwrap_or_default();
        println!("  {} [{:?}] {:?} {:?} +{:?}", item.label, item.kind, item.detail, item.insert_text, imports.iter().map(|e| &e.new_text).collect::<Vec<_>>());
    }
    let actions = pollster::block_on(client.code_actions(&file, yaat_lsp::Range { start: at, end: at }, &problems))?;
    println!("· {} code actions", actions.len());
    for action in actions {
        let action = pollster::block_on(client.resolve_code_action(action))?;
        let edits: usize = action.edits.iter().map(|f| f.edits.len()).sum();
        println!("  {} [{:?}{}] {edits} edits{}", action.title, action.kind, if action.preferred { ", preferred" } else { "" }, if action.command.is_some() { " + command" } else { "" });
    }
    let end = Position { line: text.lines().count() as u32, character: 0 };
    let hints = pollster::block_on(client.inlay_hints(&file, yaat_lsp::Range { start: Position { line: 0, character: 0 }, end }))?;
    println!("· {} inlay hints", hints.len());
    for h in hints {
        println!("  {}:{} {:?} [{:?}]", h.position.line + 1, h.position.character + 1, h.label, h.kind);
    }
    let edits = pollster::block_on(client.formatting(&file, 4, true))?;
    println!("· formatted ({} edits)\n{}", edits.len(), yaat_lsp::apply_edits(&text, &edits, client.encoding()));
    Ok(())
}

//! The Mermaid tool Yaat offers agents (`yaat_mcp`), and what agents are
//! told about the Mermaid Yaat draws.

use std::path::Path;

use serde_json::json;
use yaat_mcp::Tools;

use crate::describe;

const INSTRUCTIONS: &str = "Yaat draws Mermaid `flowchart` (or `graph`) and `sequenceDiagram` natively: in ```mermaid \
blocks of your replies, drawn right in the user's agent tab, and of `.md` files, drawn in their preview. Other Mermaid \
types (gantt, pie, class, state, ER, journey…) only show as source. `mermaid_check` reads a diagram, from its source or \
from the Mermaid blocks of a file, and says whether Yaat draws it, what it shows, which lines it could not read and which lines \
GitHub's or mermaid.js's renderer would reject (rename what it names before the diagram leaves Yaat).";

/// Registers `mermaid_check`.
pub fn register(tools: &mut Tools) {
    tools.instruct(INSTRUCTIONS);
    tools.add_sync(
        "mermaid_check",
        "Check Mermaid diagrams as Yaat draws them: whether it draws the type, the nodes, edges or messages it reads, the lines it could not read, and the lines GitHub's and mermaid.js's renderers would reject. Give the diagram's source, or a .md file (every ```mermaid block) or a .mmd file.",
        json!({
            "type": "object",
            "properties": {
                "source": { "type": "string", "description": "A diagram's source, without the ``` fence." },
                "path": { "type": "string", "description": "A .md, .mmd or .mermaid file." }
            }
        }),
        |call| {
            if let Some(source) = call.args["source"].as_str() {
                return Ok(describe::diagram(&crate::parse(source), 1));
            }
            let path = call.path("path").map_err(|_| "give source or path".to_string())?;
            let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            Ok(check_file(&path, &text))
        },
    );
}

fn check_file(path: &Path, text: &str) -> String {
    let markdown = path.extension().is_some_and(|e| e == "md" || e == "markdown");
    if !markdown {
        return describe::diagram(&crate::parse(text), 1);
    }
    let blocks = blocks(text);
    if blocks.is_empty() {
        return "No ```mermaid blocks.".into();
    }
    blocks
        .iter()
        .map(|(line, source)| format!("Diagram at line {line}:\n{}", describe::diagram(&crate::parse(source), line + 1)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The ```` ```mermaid ```` (or `~~~mermaid`) blocks of a Markdown text: the
/// 1-based line of each opening fence, and the source inside.
fn blocks(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut open: Option<(usize, &str, String)> = None;
    for (i, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        match &mut open {
            Some((_, fence, source)) => {
                if trimmed.starts_with(*fence) && trimmed.trim_start_matches(*fence).trim().is_empty() {
                    let (at, _, source) = open.take().unwrap();
                    out.push((at, source));
                } else {
                    source.push_str(line);
                    source.push('\n');
                }
            }
            None => {
                for fence in ["```", "~~~"] {
                    if trimmed.strip_prefix(fence).is_some_and(|info| info.trim() == "mermaid") {
                        open = Some((i + 1, fence, String::new()));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_blocks_are_checked_with_file_lines() {
        let md = "# Flow\n\n```mermaid\nflowchart TD\n  A --> B\n  A --> ((\n```\n\nText.\n\n~~~mermaid\npie\n~~~\n";
        let text = check_file(Path::new("doc.md"), md);
        assert!(text.starts_with("Diagram at line 3:\nA flowchart, top to bottom: Yaat draws it.\n"), "{text}");
        assert!(text.contains("- line 6: "), "the bad line is the file's sixth: {text}");
        assert!(text.contains("Diagram at line 11:\nA `pie` diagram: Yaat does not draw this type"), "{text}");
        assert_eq!(check_file(Path::new("doc.md"), "# none\n```rust\nfn main() {}\n```\n"), "No ```mermaid blocks.");
    }
}

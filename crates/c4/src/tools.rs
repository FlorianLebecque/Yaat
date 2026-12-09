//! The C4 tools Yaat offers agents (`yaat_mcp`), and what agents are told
//! about Yaat's LikeC4: list the views, read one as text, check the model.
//! Each takes an optional `path`, a `.c4` file or a folder; without it, every
//! LikeC4 workspace in the project.

use std::path::{Path, PathBuf};

use serde_json::json;
use yaat_mcp::{Call, Tools};

use crate::{describe, view};

const INSTRUCTIONS: &str = "Yaat draws LikeC4 architecture diagrams (`.c4` files) itself. When the user asks for an \
architecture, C4, system context, container, component, deployment or flow diagram, write it as LikeC4 in `.c4` \
files: it is the only C4 format Yaat draws, so not Structurizr DSL, PlantUML or Mermaid. Run `c4_views` first: extend \
the project's LikeC4 workspace if it has one, else create a `likec4/` folder with `specification.c4` (element kinds), \
`model.c4` (elements and relations) and `views.c4` (one view per level asked for). A LikeC4 workspace is the \
folder holding `likec4.config.json`, else the topmost folder of a chain of folders holding `.c4` files; all its files \
make one model. Yaat reads: `specification` (element kinds with `style`, `notation`, `technology`; tags; relationship \
kinds; deployment node kinds); `model` (nested elements `name = kind 'Title'` or `kind name 'Title'` with properties, \
relations `a -> b 'label' 'technology'`, `a <-> b`, `a -[kind]-> b`); `deployment` (nodes, `instanceOf`); and `views`: \
element views (`view id of element`, `include`/`exclude` with `*`, element references, `x.*`, `x.**`, `x._`, relation \
predicates `a -> b`, `-> x`, `x ->`, `-> x ->`), `dynamic view` with steps, and `deployment view`. It skips properties \
it does not know, and accepts `where` and `with { }` on predicates but does not apply them. After editing `.c4` files, \
run `c4_check` for problems and `c4_view` to read what a view now shows (its nodes, nesting and edges) before telling \
the user it is done.";

/// Registers `c4_views`, `c4_view` and `c4_check`.
pub fn register(tools: &mut Tools) {
    tools.instruct(INSTRUCTIONS);
    let path = json!({ "type": "string", "description": "A .c4 file or a folder; without it, every LikeC4 workspace in the project." });
    tools.add_sync(
        "c4_views",
        "List the LikeC4 views: id, title, kind and the file and line that defines each.",
        json!({ "type": "object", "properties": { "path": path } }),
        |call| each_workspace(call, describe::views),
    );
    tools.add_sync(
        "c4_view",
        "Read a LikeC4 view as Yaat computes it: its nodes, nested under their parents, and its edges with their labels. Use it to check that a .c4 edit gives the diagram you meant.",
        json!({
            "type": "object",
            "required": ["view"],
            "properties": { "view": { "type": "string", "description": "The view's id, from c4_views." }, "path": path }
        }),
        |call| {
            let id = call.str("view")?;
            let model = crate::load(&crate::workspace_of(&view_file(call, id)?));
            view::compute(&model, id).map(|v| describe::view(&model, &v)).ok_or_else(|| format!("No view {id}; c4_views lists them."))
        },
    );
    tools.add_sync(
        "c4_check",
        "Check the LikeC4 model: syntax errors, references that resolve to nothing, duplicate names, each with its file and line.",
        json!({ "type": "object", "properties": { "path": path } }),
        |call| each_workspace(call, describe::problems),
    );
}

/// The file that defines view `id`, among the workspaces the call is about
/// (for the app's `c4_open`, which shows it).
pub fn view_file(call: &Call, id: &str) -> Result<PathBuf, String> {
    for w in workspaces(call)? {
        let model = crate::load(&w);
        if let Some(file) = model.view(id).and_then(|v| model.files.get(v.source.file)) {
            return Ok(file.clone());
        }
    }
    Err(format!("No view {id}; c4_views lists them."))
}

/// The workspaces a call is about.
fn workspaces(call: &Call) -> Result<Vec<PathBuf>, String> {
    if let Some(p) = call.opt_path("path") {
        if !p.exists() {
            return Err(format!("{} does not exist", p.display()));
        }
        return Ok(vec![crate::workspace_of(&p)]);
    }
    let mut found: Vec<PathBuf> = crate::sources(&call.session.root).iter().map(|f| crate::workspace_of(f)).collect();
    found.sort();
    found.dedup();
    if found.is_empty() {
        return Err("The project has no .c4 files.".into());
    }
    Ok(found)
}

/// `f`'s text for each workspace, under its folder when there are several.
fn each_workspace(call: &Call, f: impl Fn(&crate::Model, &Path) -> String) -> Result<String, String> {
    let found = workspaces(call)?;
    let root = &call.session.root;
    if let [only] = found.as_slice() {
        return Ok(f(&crate::load(only), root));
    }
    Ok(found
        .iter()
        .map(|w| format!("Workspace {}:\n{}", w.strip_prefix(root).unwrap_or(w).display(), f(&crate::load(w), root)))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use serde_json::Value;
    use yaat_mcp::{Server, Session};

    use super::*;
    use crate::model::tests::SAMPLE;

    fn call(root: &Path, name: &str, args: Value) -> (bool, String) {
        let mut tools = Tools::new();
        register(&mut tools);
        let server = Server::new(vec![Arc::new(tools)]);
        let (tx, rx) = mpsc::channel();
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": args } });
        server.handle(&msg, &Session { token: "t".into(), root: root.into() }, move |r| tx.send(r).unwrap());
        let r = rx.recv().unwrap()["result"].clone();
        (r["isError"] == true, r["content"][0]["text"].as_str().unwrap().to_string())
    }

    #[test]
    fn agents_list_read_and_check_the_project_views() {
        let root = std::env::temp_dir().join(format!("yaat-c4-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("docs/arch")).unwrap();
        std::fs::write(root.join("docs/arch/model.c4"), SAMPLE).unwrap();

        let (_, views) = call(&root, "c4_views", json!({}));
        assert!(views.starts_with("index: \"index\", element view, docs/arch/model.c4:31\n"), "{views}");
        let (_, view) = call(&root, "c4_view", json!({ "view": "cloud" }));
        assert!(view.contains("  - cloud.api: API [container; Rust]\n"), "{view}");
        assert_eq!(call(&root, "c4_view", json!({ "view": "nope" })), (true, "No view nope; c4_views lists them.".into()));
        assert_eq!(call(&root, "c4_check", json!({ "path": "docs/arch/model.c4" })), (false, "No problems.".into()));
        let session = Session { token: "t".into(), root: root.clone() };
        let at = Call { args: json!({}), session, meta: Value::Null };
        assert_eq!(view_file(&at, "cloud"), Ok(root.join("docs/arch/model.c4")));

        std::fs::write(root.join("docs/arch/broken.c4"), "model {\n  x -> nowhere\n}\n").unwrap();
        let (_, problems) = call(&root, "c4_check", json!({}));
        assert!(problems.starts_with("docs/arch/broken.c4:2: "), "{problems}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}

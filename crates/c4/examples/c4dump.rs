//! Loads a LikeC4 workspace and prints what was found:
//! `cargo run -p scroll-c4 --example c4dump -- <folder>`.

fn main() {
    let dir = std::env::args().nth(1).expect("usage: c4dump <folder>");
    let m = scroll_c4::load(std::path::Path::new(&dir));
    println!(
        "{} files, {} elements, {} relations, {} views, {} deployment nodes",
        m.files.len(),
        m.elements.len(),
        m.relations.len(),
        m.views.len(),
        m.deployment.len()
    );
    if std::env::args().any(|a| a == "--views") {
        for v in &m.views {
            let c = scroll_c4::view::compute(&m, &v.id).unwrap();
            let mut nodes: Vec<_> = c.nodes.iter().map(|n| n.fqn.clone()).collect();
            nodes.sort();
            println!("{} nodes {}", v.id, nodes.join(" "));
            let mut edges: Vec<_> = c
                .edges
                .iter()
                .map(|e| format!("{}>{}", c.nodes[e.source].fqn, c.nodes[e.target].fqn))
                .collect();
            edges.sort();
            println!("{} edges {}", v.id, edges.join(" "));
        }
    }
    if std::env::args().any(|a| a == "--layout") {
        for v in &m.views {
            let c = scroll_c4::view::compute(&m, &v.id).unwrap();
            let t = std::time::Instant::now();
            match scroll_c4::layout::layout(&c) {
                Ok(l) => println!(
                    "{}: {:.0}x{:.0}, {} nodes, {} edges, {:?}",
                    v.id,
                    l.width,
                    l.height,
                    l.nodes.len(),
                    l.edges.iter().filter(|e| !e.points.is_empty()).count(),
                    t.elapsed()
                ),
                Err(e) => println!("{}: {e}", v.id),
            }
        }
    }
    for p in &m.problems {
        let file = m.files.get(p.source.file).map(|f| f.display().to_string()).unwrap_or_default();
        println!("  {file}:{}: {}", p.source.line, p.message);
    }
}

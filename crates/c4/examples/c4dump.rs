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
    for p in &m.problems {
        let file = m.files.get(p.source.file).map(|f| f.display().to_string()).unwrap_or_default();
        println!("  {file}:{}: {}", p.source.line, p.message);
    }
}

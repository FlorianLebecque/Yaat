//! `cargo run -p yaat-pdf --example pdf -- <file.pdf> [<page, 1-based> [<scale> [<out.ppm>]]]`:
//! lists the pages and their sizes, then draws one to a PPM file.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else { return eprintln!("usage: pdf <file.pdf> [page [scale [out.ppm]]]") };
    let doc = match yaat_pdf::Document::open(std::fs::read(path).expect("read the file")) {
        Ok(d) => d,
        Err(e) => return eprintln!("not a PDF: {e}"),
    };
    for (i, p) in doc.pages().iter().enumerate() {
        println!("page {}: {} x {} pt", i + 1, p.width, p.height);
    }
    let page: usize = args.get(1).and_then(|p| p.parse().ok()).unwrap_or(1);
    let scale: f32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1.);
    let out = args.get(3).cloned().unwrap_or_else(|| "page.ppm".into());
    let start = std::time::Instant::now();
    let Some(b) = doc.render(page.saturating_sub(1), scale) else { return eprintln!("no page {page}") };
    let mut ppm = format!("P6\n{} {}\n255\n", b.width, b.height).into_bytes();
    ppm.extend(b.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
    std::fs::write(&out, ppm).expect("write the image");
    println!("page {page} at {scale}x: {} x {} px in {:?}, {out}", b.width, b.height, start.elapsed());
}

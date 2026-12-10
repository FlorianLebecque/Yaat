//! A PDF's pages, rasterized with hayro (pure Rust). hayro's caches are not
//! shared across threads, so each open document has a thread of its own that
//! renders its pages one at a time; `Document::render` asks it and waits.

use std::{
    sync::{
        Mutex,
        mpsc::{self, Sender},
    },
    thread,
};

use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::InterpreterSettings,
    hayro_syntax::Pdf,
    vello_cpu::color::palette::css::WHITE,
};

/// A page's size in points (1/72 inch), as it is shown (its rotation applied).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// A rasterized page: `rgba` holds `width * height` opaque RGBA8 pixels, row by row.
#[derive(Debug, Clone)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The largest side a page is rasterized at, in pixels.
pub const MAX_SIDE: f32 = 8192.;

/// An open PDF.
pub struct Document {
    pages: Vec<PageSize>,
    requests: Mutex<Sender<Request>>,
}

struct Request {
    page: usize,
    scale: f32,
    reply: Sender<Option<Bitmap>>,
}

impl Document {
    /// Reads a PDF; `Err` says why it cannot be.
    pub fn open(bytes: Vec<u8>) -> Result<Self, String> {
        let (sizes, requests) = mpsc::channel();
        let (to_worker, worker) = mpsc::channel::<Request>();
        thread::Builder::new()
            .name("yaat-pdf".into())
            .spawn(move || {
                let pdf = match Pdf::new(bytes) {
                    Ok(pdf) => pdf,
                    Err(e) => return sizes.send(Err(format!("{e:?}"))).unwrap_or(()),
                };
                let pages = pdf.pages();
                let dims =
                    pages.iter().map(|p| p.render_dimensions()).map(|(width, height)| PageSize { width, height }).collect();
                if sizes.send(Ok(dims)).is_err() {
                    return;
                }
                let cache = RenderCache::new();
                let settings = InterpreterSettings::default();
                // Ends when the document is dropped, which drops the sender.
                for r in worker {
                    let bitmap = pages.get(r.page).map(|page| {
                        let pixmap = hayro::render(
                            page,
                            &cache,
                            &settings,
                            &RenderSettings::default(),
                            &PixmapSettings { x_scale: r.scale, y_scale: r.scale, bg_color: WHITE },
                        );
                        let (width, height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
                        Bitmap { width, height, rgba: pixmap.data_as_u8_slice().to_vec() }
                    });
                    r.reply.send(bitmap).ok();
                }
            })
            .map_err(|e| e.to_string())?;
        let pages = requests.recv().map_err(|_| "the PDF reader stopped".to_string())??;
        Ok(Self { pages, requests: Mutex::new(to_worker) })
    }

    pub fn pages(&self) -> &[PageSize] {
        &self.pages
    }

    /// Page `page` (0-based) at `scale` pixels per point, capped so neither
    /// side passes `MAX_SIDE`. Blocks until it is drawn; `None` for a page
    /// that does not exist.
    pub fn render(&self, page: usize, scale: f32) -> Option<Bitmap> {
        let size = self.pages.get(page)?;
        let scale = scale.min(MAX_SIDE / size.width.max(size.height).max(1.));
        let (reply, answer) = mpsc::channel();
        self.requests.lock().ok()?.send(Request { page, scale, reply }).ok()?;
        answer.recv().ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-page PDF, 200 x 100 points, with a black square at (50, 25).
    fn square() -> Vec<u8> {
        let content = "0 0 0 rg 50 25 50 50 re f";
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Contents 4 0 R >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for o in offsets {
            out.extend(format!("{o:010} 00000 n \n").bytes());
        }
        out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
        out
    }

    #[test]
    fn reads_pages_and_draws_them() {
        let doc = Document::open(square()).unwrap();
        assert_eq!(doc.pages(), &[PageSize { width: 200., height: 100. }]);
        let b = doc.render(0, 2.).unwrap();
        assert_eq!((b.width, b.height), (400, 200));
        let pixel = |x: u32, y: u32| &b.rgba[((y * b.width + x) * 4) as usize..][..4];
        assert_eq!(pixel(5, 5), [255, 255, 255, 255]);
        // The square's centre: (75, 50) in points, y up; (150, 100) in pixels, y down.
        assert_eq!(pixel(150, 100), [0, 0, 0, 255]);
        assert!(doc.render(1, 1.).is_none());
    }

    #[test]
    fn what_is_not_a_pdf_says_so() {
        assert!(Document::open(b"hello".to_vec()).is_err());
    }
}

//! Opening PDF files and drawing their pages.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::InterpreterSettings,
    hayro_syntax::{LoadPdfError, Pdf, page::Page},
    render,
    vello_cpu::{Pixmap, color::palette::css::WHITE},
};

use crate::{
    Result,
    api::{Pages, Preview, Previewed, Range, Size},
    internal, invalid, unsupported,
    worker::{Task, progress, step},
};

pub fn open(data: Vec<u8>) -> Result<Pdf> {
    let pdf = Pdf::new(data).map_err(|error| match error {
        LoadPdfError::Decryption(_) => unsupported("the PDF is protected by a password"),
        LoadPdfError::Invalid => unsupported("the file is not a readable PDF"),
    })?;
    if pdf.pages().is_empty() {
        return Err(unsupported("the PDF has no pages"));
    }
    Ok(pdf)
}

/// The requested pages, as many as one job may process.
pub fn select(task: &Task, pages: usize, range: Range) -> Result<Pages> {
    let skipped = range.first_page.saturating_sub(1);
    let left = pages.saturating_sub(skipped);
    if left == 0 {
        return Err(invalid(format!("the document has {pages} pages")));
    }
    let wanted = range.page_count.unwrap_or(left).min(left);
    let processed = wanted.min(task.settings().pages);
    Ok(Pages {
        total: pages,
        first: range.first_page,
        processed,
        next: (processed < wanted).then(|| range.first_page.saturating_add(processed)),
    })
}

/// The selected pages of a document with their numbers.
pub fn chosen<'a>(
    pdf: &'a Pdf,
    range: &Pages,
) -> impl Iterator<Item = (usize, &'a Page<'a>)> + use<'a> {
    (1..)
        .zip(pdf.pages().iter())
        .skip(range.first.saturating_sub(1))
        .take(range.processed)
}

/// Draws pages of one document and notes what it had to leave out.
pub struct Painter<'a> {
    cache: RenderCache<'a>,
    settings: InterpreterSettings,
    incomplete: Arc<AtomicBool>,
}

impl<'a> Painter<'a> {
    pub fn new() -> Self {
        let incomplete = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&incomplete);
        Self {
            cache: RenderCache::new(),
            settings: InterpreterSettings {
                warning_sink: Arc::new(move |_warning| seen.store(true, Ordering::Relaxed)),
                ..InterpreterSettings::default()
            },
            incomplete,
        }
    }

    pub fn incomplete(&self) -> bool {
        self.incomplete.load(Ordering::Relaxed)
    }

    /// Draw a page as large as fits into the box.
    pub fn draw(&self, page: &'a Page<'a>, fit: [u16; 2]) -> Result<Pixmap> {
        let (width, height) = page.render_dimensions();
        let [most_width, most_height] = fit.map(f32::from);
        let scale = (most_width / width).min(most_height / height);
        let drawable = |side: f32| side.is_finite() && side > 0.0 && side * scale >= 1.0;
        if !drawable(width) || !drawable(height) {
            return Err(unsupported("a page has no usable size"));
        }
        Ok(render(
            page,
            &self.cache,
            &self.settings,
            &RenderSettings::default(),
            &PixmapSettings {
                x_scale: scale,
                y_scale: scale,
                bg_color: WHITE,
            },
        ))
    }
}

pub fn preview(task: &Task, args: Preview) -> Result<Previewed> {
    progress("reading", None)?;
    let pdf = open(task.source(task.settings().input_bytes)?)?;
    let range = select(
        task,
        pdf.pages().len(),
        Range {
            first_page: args.first_page,
            page_count: Some(args.page_count),
        },
    )?;
    let painter = Painter::new();
    let mut images = Vec::new();
    for (number, page) in chosen(&pdf, &range) {
        step("drawing", images.len(), range.processed)?;
        let picture = painter.draw(page, [args.max_width, args.max_height])?;
        images.push(Size {
            width: picture.width(),
            height: picture.height(),
        });
        let png = picture
            .into_png()
            .map_err(|e| internal("a page could not be saved", &e))?;
        task.write(
            "images",
            &format!("page-{number:05}.png"),
            "image/png",
            &png,
        )?;
    }
    Ok(Previewed {
        range,
        images,
        incomplete: painter.incomplete(),
    })
}

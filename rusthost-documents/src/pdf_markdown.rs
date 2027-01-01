//! Convert one page at a time. Keep diagnostics out of the document itself.

mod layout;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use hayro::hayro_interpret::{
    DrawMode, InterpreterCache, InterpreterSettings, font::GlyphRun, hayro_cmap::WritingMode,
};

use crate::{
    Result,
    api::{Converted, Range},
    limit, pdf,
    text::{self, Letter, Sink},
    unsupported,
    worker::{Task, progress, step},
};

pub fn convert(task: &Task, args: Range) -> Result<Converted> {
    progress("reading", None)?;
    let pdf = pdf::open(task.source(task.settings().input_bytes)?)?;
    let range = pdf::select(task, pdf.pages().len(), args)?;
    let cache = InterpreterCache::new();
    let budget = task.max_output().min(task.settings().markdown_bytes);
    let mut output = String::new();
    let mut empty_pages = Vec::new();
    let mut image_pages = Vec::new();
    let mut uncertain_pages = Vec::new();

    for (index, (number, page)) in pdf::chosen(&pdf, &range).enumerate() {
        step("converting", index, range.processed)?;
        let mut content = Content::default();
        let warning = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&warning);
        let settings = InterpreterSettings {
            warning_sink: Arc::new(move |_| seen.store(true, Ordering::Relaxed)),
            ..InterpreterSettings::default()
        };
        text::read_page(page, &cache, settings, &mut content);
        if content.exceeded() {
            return Err(limit("too much text to lay out on one PDF page"));
        }
        if content.image {
            image_pages.push(number);
        }
        if content.readable {
            layout::render(
                &mut content.letters,
                &mut output,
                &mut content.uncertain,
                budget,
            )?;
        } else {
            empty_pages.push(number);
        }
        if content.uncertain || warning.load(Ordering::Relaxed) {
            uncertain_pages.push(number);
        }
    }

    if output.is_empty() {
        return Err(unsupported(if image_pages.is_empty() {
            "no usable embedded text in the selected pages (blank or unsupported PDF text)"
        } else {
            "no usable embedded text in the selected pages (possible scan); OCR is unavailable"
        }));
    }
    task.write(
        "markdown",
        "document.md",
        "text/markdown",
        output.as_bytes(),
    )?;
    Ok(Converted {
        range,
        bytes: output.len(),
        empty_pages,
        image_pages,
        uncertain_pages,
    })
}

#[derive(Default)]
struct Content {
    letters: Vec<Letter>,
    count: usize,
    bytes: usize,
    image: bool,
    readable: bool,
    uncertain: bool,
}

impl Content {
    // Bound sorting and Unicode expansion independently of the compressed file size.
    const fn exceeded(&self) -> bool {
        self.count > 100_000 || self.bytes > 1024 * 1024
    }
}

impl Sink for Content {
    fn accepts(&mut self, run: &GlyphRun<'_, '_>, mode: &DrawMode) -> bool {
        self.count = self.count.saturating_add(run.glyphs().len());
        if matches!(run.writing_mode(), WritingMode::Vertical) {
            self.uncertain = true;
            return false;
        }
        self.uncertain |= matches!(mode, DrawMode::Invisible);
        !self.exceeded()
    }

    fn glyph(&mut self, mut glyph: Letter) {
        self.bytes = self.bytes.saturating_add(glyph.text.len());
        if self.exceeded() {
            return;
        }
        if !glyph.start.is_finite()
            || !glyph.end.is_finite()
            || !glyph.along.is_finite()
            || glyph.along.x <= 0.995
        {
            self.uncertain = true;
            return;
        }
        glyph.text.retain(|c| c != '\0');
        for c in glyph.text.chars() {
            if c == char::REPLACEMENT_CHARACTER || matches!(c, '\u{0590}'..='\u{08ff}') {
                self.uncertain = true;
            }
            if !c.is_whitespace() && !c.is_control() && c != char::REPLACEMENT_CHARACTER {
                self.readable = true;
            }
        }
        self.letters.push(glyph);
    }

    fn image(&mut self) {
        self.image = true;
    }

    fn unsupported(&mut self) {
        self.uncertain = true;
    }
}

//! The text that a PDF contains, in the order in which the PDF draws it.

use hayro::{
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, SoftMask, TransformExt as _,
        font::{Glyph, GlyphRun},
        hayro_cmap::BfString,
        interpret_page,
    },
    hayro_syntax::page::Page,
    kurbo::{BezPath, Point, Rect, Vec2},
};

use crate::{
    Result,
    api::{Extracted, Range},
    pdf,
    worker::{Task, progress, step},
};

pub fn extract(task: &Task, args: Range) -> Result<Extracted> {
    progress("reading", None)?;
    let pdf = pdf::open(task.source(task.settings().input_bytes)?)?;
    let range = pdf::select(task, pdf.pages().len(), args)?;
    let cache = InterpreterCache::new();
    let mut output = String::new();
    let mut characters = 0;
    let budget = usize::try_from(task.max_output()).unwrap_or(usize::MAX);
    let mut empty_pages = Vec::new();
    for (index, (number, page)) in pdf::chosen(&pdf, &range).enumerate() {
        step("extracting", index, range.processed)?;
        let text = page_text(page, &cache);
        if index > 0 {
            output.push('\u{c}');
        }
        if output.len().saturating_add(text.len()) > budget {
            return Err(crate::limit(
                "the extracted text exceeds the job output limit",
            ));
        }
        if text.is_empty() {
            empty_pages.push(number);
        }
        characters += text.chars().count();
        output.push_str(&text);
    }
    task.write("text", "text.txt", "text/plain", output.as_bytes())?;
    Ok(Extracted {
        range,
        characters,
        empty_pages,
    })
}

fn page_text<'a>(page: &'a Page<'a>, cache: &InterpreterCache<'a>) -> String {
    let (width, height) = page.render_dimensions();
    let mut context = Context::new(
        page.initial_transform(true).to_kurbo(),
        Rect::new(0.0, 0.0, f64::from(width), f64::from(height)),
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut reader = Reader::default();
    interpret_page(page, &mut context, &mut reader);
    let lines: Vec<_> = reader.text.lines().map(str::trim_end).collect();
    lines.join("\n").trim().to_owned()
}

#[derive(Default)]
struct Reader {
    text: String,
    /// Where the last glyph ended.
    end: Option<Point>,
    /// Only suppress the outline if it repeats the same text at the same place.
    filled: Option<(Point, Vec<Option<BfString>>)>,
}

impl Reader {
    fn glyph(&mut self, text: &str, start: Point, end: Point, along: Vec2, size: f64) {
        if let Some(last) = self.end {
            let gap = start - last;
            let forward = gap.dot(along);
            if gap.cross(along).abs() > size * 0.5 || forward < size * -0.5 {
                self.text.push('\n');
            } else if forward > size * 0.17 && !self.text.ends_with(char::is_whitespace) {
                self.text.push(' ');
            }
        }
        for letter in text.chars() {
            match letter {
                '\0' => {}
                letter if letter.is_control() => self.text.push(' '),
                letter => self.text.push(letter),
            }
        }
        self.end = Some(end);
    }
}

impl Device<'_> for Reader {
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, mode: &DrawMode) {
        let glyphs = run.glyphs();
        let Some(first) = glyphs.first() else { return };
        let place = props.transform * first.transform() * Point::ZERO;
        let unicode = || glyphs.iter().map(|glyph| glyph.as_unicode());
        if matches!(mode, DrawMode::Stroke(_))
            && let Some((start, previous)) = self.filled.take()
            && start == place
            && unicode().eq(previous)
        {
            return;
        }
        self.filled = matches!(mode, DrawMode::Fill(_)).then(|| (place, unicode().collect()));
        for glyph in glyphs {
            // Glyphs are measured in thousandths of the font size.
            let transform = props.transform * glyph.transform();
            let start = transform * Point::ZERO;
            let size = (transform * Point::new(0.0, 1000.0) - start).hypot();
            let ahead = transform * Point::new(1000.0, 0.0) - start;
            if !(size > 0.0 && size.is_finite() && ahead.hypot() > 0.0) {
                continue;
            }
            let advance = match &**glyph {
                Glyph::Outline(glyph) => glyph.advance_width(),
                Glyph::Type3(glyph) => glyph.advance_width(),
            };
            let end = transform * Point::new(advance.map_or(500.0, f64::from), 0.0);
            let text = match glyph.as_unicode() {
                Some(BfString::Char(letter)) => letter.to_string(),
                Some(BfString::String(text)) => text,
                None => char::REPLACEMENT_CHARACTER.to_string(),
            };
            self.glyph(&text, start, end, ahead.normalize(), size);
        }
    }

    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

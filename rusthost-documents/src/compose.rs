//! PDF files from headings, paragraphs, lists, tables and code.

use std::ops::Range;

use krilla::{
    Document, SerializeSettings,
    geom::{PathBuilder, Point, Rect},
    metadata::Metadata,
    page::PageSettings,
    surface::Surface,
    text::{Font, GlyphId, KrillaGlyph},
};
use rustybuzz::{Direction, Face, UnicodeBuffer};

use crate::{
    Result,
    api::{Block, Compose, Composed, PageSize},
    internal, invalid, limit,
    worker::{Task, progress, step},
};

const MARGIN: f32 = 56.0;
const INDENT: f32 = 20.0;
const CELL_GAP: f32 = 8.0;
const MAX_COLUMNS: usize = 12;
const BODY: Style = Style(Family::Regular, 10.5);
const CELL: Style = Style(Family::Regular, 9.0);
const HEADER: Style = Style(Family::Bold, 9.0);
const CODE: Style = Style(Family::Mono, 9.0);
const TITLE: Style = Style(Family::Bold, 22.0);
const FOOTER: Style = Style(Family::Regular, 8.0);

pub fn create(task: &Task, args: Compose) -> Result<Composed> {
    progress("laying out", None)?;
    if args.blocks.is_empty() && args.title.trim().is_empty() {
        return Err(invalid("the document has no content"));
    }
    let mut layout = Layout::new(args.page_size, task.settings().pages)?;
    if !args.title.trim().is_empty() {
        layout.paragraph(&args.title, TITLE, 0.0)?;
        layout.skip(10.0);
    }
    let total = args.blocks.len();
    for (number, block) in args.blocks.iter().enumerate() {
        if number.is_multiple_of(64) {
            step("laying out", number, total)?;
        }
        layout.block(block)?;
    }
    layout.number_pages();
    let bytes = save(&layout, args.title)?;
    task.write("pdf", "document.pdf", "application/pdf", &bytes)?;
    Ok(Composed {
        pages: layout.pages.len(),
        bytes: bytes.len(),
        replaced_characters: layout.replaced,
    })
}

fn save(layout: &Layout, title: String) -> Result<Vec<u8>> {
    let mut document = Document::new_with(SerializeSettings {
        enable_tagging: false,
        ..SerializeSettings::default()
    });
    if !title.trim().is_empty() {
        document.set_metadata(Metadata::new().title(title));
    }
    for (number, marks) in layout.pages.iter().enumerate() {
        step("drawing", number, layout.pages.len())?;
        let size = PageSettings::from_wh(layout.width, layout.height)
            .ok_or_else(|| internal("a page could not be created", &"size"))?;
        let mut page = document.start_page_with(size);
        let mut surface = page.surface();
        for mark in marks {
            layout.draw(&mut surface, mark);
        }
        surface.finish();
        page.finish();
    }
    progress("saving", None)?;
    document
        .finish()
        .map_err(|e| internal("the PDF could not be written", &format!("{e:?}")))
}

#[derive(Clone, Copy)]
enum Family {
    Regular,
    Bold,
    Mono,
}

/// A font and its size in points.
#[derive(Clone, Copy)]
struct Style(Family, f32);

impl Style {
    fn line_height(self) -> f32 {
        self.1 * 1.4
    }
}

struct Typeface {
    font: Font,
    face: Face<'static>,
}

impl Typeface {
    fn load(data: &'static [u8]) -> Result<Self> {
        Font::new(data.into(), 0)
            .zip(Face::from_slice(data, 0))
            .map(|(font, face)| Self { font, face })
            .ok_or_else(|| internal("a font could not be loaded", &"invalid"))
    }

    /// Scripts that run from right to left would come out in the wrong order.
    fn can_show(&self, letter: char) -> bool {
        !matches!(letter, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
            && self.face.glyph_index(letter).is_some()
    }
}

/// Letters in a row, each with its width for a font size of one.
struct Line {
    text: String,
    glyphs: Vec<KrillaGlyph>,
}

impl Line {
    fn width(&self, size: f32) -> f32 {
        self.glyphs.iter().map(|glyph| glyph.x_advance * size).sum()
    }

    fn part(&self, range: Range<usize>) -> Self {
        let glyphs = self.glyphs.get(range).unwrap_or_default();
        let start = glyphs.first().map_or(0, |glyph| glyph.text_range.start);
        let end = glyphs.last().map_or(start, |glyph| glyph.text_range.end);
        let mut glyphs = glyphs.to_vec();
        for glyph in &mut glyphs {
            glyph.text_range = glyph.text_range.start.saturating_sub(start)
                ..glyph.text_range.end.saturating_sub(start);
        }
        Self {
            text: self.text.get(start..end).unwrap_or_default().to_owned(),
            glyphs,
        }
    }

    /// Break after spaces, or inside a word that is wider than the line.
    fn wrap(&self, size: f32, most: f32) -> Vec<Self> {
        let mut lines = Vec::new();
        let (mut start, mut space, mut width) = (0, 0, 0.0);
        let mut cluster = usize::MAX;
        for (index, glyph) in self.glyphs.iter().enumerate() {
            let advance = glyph.x_advance * size;
            let blank = self
                .text
                .get(glyph.text_range.clone())
                .is_some_and(|text| text.chars().all(char::is_whitespace));
            // Never separate an accent from its letter.
            let whole = glyph.text_range.start != cluster;
            cluster = glyph.text_range.start;
            if width + advance > most && !blank && whole && index > start {
                let end = if space > start { space } else { index };
                lines.push(self.part(start..end));
                start = end;
                width = self.part(start..index).width(size);
            }
            width += advance;
            if blank {
                space = index.saturating_add(1);
            }
        }
        lines.push(self.part(start..self.glyphs.len()));
        lines
    }
}

/// Something at a place on a page.
enum Mark {
    Text {
        line: Line,
        style: Style,
        x: f32,
        y: f32,
    },
    Rule {
        y: f32,
    },
}

struct Layout {
    regular: Typeface,
    bold: Typeface,
    mono: Typeface,
    width: f32,
    height: f32,
    pages: Vec<Vec<Mark>>,
    most_pages: usize,
    /// Where the next line starts.
    y: f32,
    replaced: usize,
}

impl Layout {
    fn new(size: PageSize, most_pages: usize) -> Result<Self> {
        let (width, height) = match size {
            PageSize::A4 => (595.28, 841.89),
            PageSize::Letter => (612.0, 792.0),
        };
        Ok(Self {
            regular: Typeface::load(dejavu::sans::regular())?,
            bold: Typeface::load(dejavu::sans::bold())?,
            mono: Typeface::load(dejavu::sans_mono::regular())?,
            width,
            height,
            pages: vec![Vec::new()],
            most_pages,
            y: MARGIN,
            replaced: 0,
        })
    }

    const fn typeface(&self, family: Family) -> &Typeface {
        match family {
            Family::Regular => &self.regular,
            Family::Bold => &self.bold,
            Family::Mono => &self.mono,
        }
    }

    fn inner(&self) -> f32 {
        2.0_f32.mul_add(-MARGIN, self.width)
    }

    fn shape(&mut self, text: &str, style: Style) -> Line {
        let typeface = self.typeface(style.0);
        let mut replaced = 0_usize;
        let mut clean = String::with_capacity(text.len());
        for letter in text.chars() {
            match letter {
                '\t' => clean.push_str("    "),
                letter if letter.is_control() => {}
                letter if typeface.can_show(letter) => clean.push(letter),
                _ => {
                    replaced = replaced.saturating_add(1);
                    clean.push(char::REPLACEMENT_CHARACTER);
                }
            }
        }
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(&clean);
        buffer.guess_segment_properties();
        buffer.set_direction(Direction::LeftToRight);
        let shaped = rustybuzz::shape(&typeface.face, &[], buffer);
        let unit = 1.0 / typeface.font.units_per_em();
        let scaled = |n: i32| i16::try_from(n).map_or(0.0, f32::from) * unit;
        let starts = shaped.glyph_infos().iter().map(|info| {
            let start = usize::try_from(info.cluster).unwrap_or(usize::MAX);
            (info.glyph_id, start)
        });
        let mut glyphs: Vec<_> = starts
            .zip(shaped.glyph_positions())
            .map(|((id, start), position)| {
                KrillaGlyph::new(
                    GlyphId::new(id),
                    scaled(position.x_advance),
                    scaled(position.x_offset),
                    scaled(position.y_offset),
                    scaled(position.y_advance),
                    start..start,
                    None,
                )
            })
            .collect();
        // A cluster ends where the next one starts.
        let (mut end, mut start) = (clean.len(), clean.len());
        for glyph in glyphs.iter_mut().rev() {
            if glyph.text_range.start != start {
                end = start;
                start = glyph.text_range.start;
            }
            glyph.text_range.end = end;
        }
        self.replaced = self.replaced.saturating_add(replaced);
        Line {
            text: clean,
            glyphs,
        }
    }

    fn add(&mut self, mark: Mark) {
        if let Some(page) = self.pages.last_mut() {
            page.push(mark);
        }
    }

    fn new_page(&mut self) -> Result<()> {
        if self.pages.len() >= self.most_pages {
            return Err(limit(format!(
                "the document would have more than {} pages",
                self.most_pages
            )));
        }
        self.pages.push(Vec::new());
        self.y = MARGIN;
        Ok(())
    }

    fn reserve(&mut self, height: f32) -> Result<()> {
        if self.y + height > self.height - MARGIN {
            self.new_page()?;
        }
        Ok(())
    }

    /// Space between blocks, which a new page does not need.
    fn skip(&mut self, height: f32) {
        if self.y > MARGIN {
            self.y += height;
        }
    }

    /// Wrap text, with a new line for each line feed in it.
    fn wrap(&mut self, text: &str, style: Style, width: f32) -> Vec<Line> {
        let mut lines = Vec::new();
        for part in text.lines() {
            lines.extend(self.shape(part, style).wrap(style.1, width));
        }
        lines
    }

    fn paragraph(&mut self, text: &str, style: Style, indent: f32) -> Result<()> {
        for line in self.wrap(text, style, self.inner() - indent) {
            self.reserve(style.line_height())?;
            self.place(line, style, MARGIN + indent);
            self.y += style.line_height();
        }
        Ok(())
    }

    /// Put a line at the current height. Text is placed by its baseline.
    fn place(&mut self, line: Line, style: Style, x: f32) {
        let y = self.y + style.1;
        self.add(Mark::Text { line, style, x, y });
    }

    fn block(&mut self, block: &Block) -> Result<()> {
        match block {
            Block::Heading { text, level } => {
                let size = match level {
                    1 => 18.0,
                    2 => 15.0,
                    3 => 13.0,
                    _ => 11.5,
                };
                let style = Style(Family::Bold, size);
                self.skip(8.0);
                // Keep a heading with the text below it.
                self.reserve(2.0_f32.mul_add(BODY.line_height(), style.line_height()))?;
                self.paragraph(text, style, 0.0)?;
                self.skip(4.0);
            }
            Block::Paragraph { text } => {
                self.paragraph(text, BODY, 0.0)?;
                self.skip(7.0);
            }
            Block::List { items, ordered } => {
                for (number, item) in (1_usize..).zip(items) {
                    let sign = if *ordered {
                        format!("{number}.")
                    } else {
                        "\u{2022}".to_owned()
                    };
                    let sign = self.shape(&sign, BODY);
                    let indent = INDENT.max(sign.width(BODY.1) + 6.0);
                    self.reserve(BODY.line_height())?;
                    self.place(sign, BODY, MARGIN);
                    if item.trim().is_empty() {
                        self.y += BODY.line_height();
                    }
                    self.paragraph(item, BODY, indent)?;
                    self.skip(2.0);
                }
                self.skip(5.0);
            }
            Block::Table { header, rows } => self.table(header, rows)?,
            Block::Code { text } => {
                self.paragraph(text, CODE, 8.0)?;
                self.skip(7.0);
            }
            Block::Rule => {
                self.reserve(12.0)?;
                self.add(Mark::Rule { y: self.y + 4.0 });
                self.y += 12.0;
            }
            Block::PageBreak => self.new_page()?,
        }
        Ok(())
    }

    fn table(&mut self, header: &[String], rows: &[Vec<String>]) -> Result<()> {
        let columns = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(header.len());
        if columns == 0 || columns > MAX_COLUMNS {
            return Err(invalid(format!("a table needs 1 to {MAX_COLUMNS} columns")));
        }
        let count = u8::try_from(columns).map_or(1.0, f32::from);
        let width = self.inner() / count;
        if !header.is_empty() {
            self.row(header, HEADER, width)?;
        }
        for row in rows {
            self.row(row, CELL, width)?;
        }
        self.skip(7.0);
        Ok(())
    }

    /// Cells side by side, line by line, so that a long row can cross pages.
    fn row(&mut self, cells: &[String], style: Style, width: f32) -> Result<()> {
        let mut cells: Vec<_> = cells
            .iter()
            .map(|cell| self.wrap(cell, style, width - CELL_GAP).into_iter())
            .collect();
        let lines = cells.iter().map(ExactSizeIterator::len).max().unwrap_or(0);
        self.skip(3.0);
        for _line in 0..lines.max(1) {
            self.reserve(style.line_height())?;
            let mut x = MARGIN;
            for cell in &mut cells {
                if let Some(line) = cell.next() {
                    self.place(line, style, x);
                }
                x += width;
            }
            self.y += style.line_height();
        }
        self.add(Mark::Rule { y: self.y + 1.0 });
        self.y += 2.0;
        Ok(())
    }

    fn number_pages(&mut self) {
        let total = self.pages.len();
        let mut footers = Vec::new();
        for number in 1..=total {
            let line = self.shape(&format!("{number} / {total}"), FOOTER);
            footers.push(Mark::Text {
                x: self.width - MARGIN - line.width(FOOTER.1),
                y: self.height - MARGIN / 2.0,
                line,
                style: FOOTER,
            });
        }
        for (page, footer) in self.pages.iter_mut().zip(footers) {
            page.push(footer);
        }
    }

    fn draw(&self, surface: &mut Surface<'_>, mark: &Mark) {
        match mark {
            Mark::Text { line, style, x, y } => surface.draw_glyphs(
                Point::from_xy(*x, *y),
                &line.glyphs,
                self.typeface(style.0).font.clone(),
                &line.text,
                style.1,
                false,
            ),
            Mark::Rule { y } => {
                let mut path = PathBuilder::new();
                if let Some(rule) = Rect::from_xywh(MARGIN, *y, self.inner(), 0.5) {
                    path.push_rect(rule);
                }
                if let Some(path) = path.finish() {
                    surface.draw_path(&path);
                }
            }
        }
    }
}

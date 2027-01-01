//! Recover only structure supported by glyph positions, spacing and font changes.

use crate::{Result, limit, text::Letter};

struct Cell {
    x: f64,
    text: String,
}

struct Line {
    y: f64,
    size: f64,
    font: Option<u128>,
    cells: Vec<Cell>,
}

impl Line {
    // Compare gaps in ems so that page scaling doesn't change the layout.
    fn new(first: &Letter, glyphs: &[Letter], uncertain: &mut bool) -> Self {
        let mut cells = Vec::new();
        let mut cell = Cell {
            x: first.start.x,
            text: String::new(),
        };
        let mut end = first.start.x;
        let mut space = false;
        for glyph in glyphs {
            let mut gap = (glyph.start.x - end) / glyph.size;
            for c in glyph.text.chars() {
                if c.is_whitespace() || c.is_control() {
                    space = true;
                    continue;
                }
                if !cell.text.is_empty() && gap > 1.4 && marker(&cell.text).is_none() {
                    cells.push(cell);
                    cell = Cell {
                        x: glyph.start.x,
                        text: String::new(),
                    };
                } else if !cell.text.is_empty() && (space || gap > 0.17) {
                    cell.text.push(' ');
                }
                if gap < -0.4 {
                    *uncertain = true;
                }
                cell.text.push(c);
                end = glyph.end.x;
                gap = 0.0;
                space = false;
            }
        }
        if !cell.text.is_empty() {
            cells.push(cell);
        }
        Self {
            y: first.start.y,
            size: first.size,
            font: first.font,
            cells,
        }
    }

    fn item(&self) -> Option<(&str, &str)> {
        let [cell] = self.cells.as_slice() else {
            return None;
        };
        let (sign, text) = cell.text.split_once(' ')?;
        Some((marker(sign)?, text))
    }

    fn continues(&self, previous: &Self) -> bool {
        self.y - previous.y <= self.size * 1.6
            && (self.size - previous.size).abs() < self.size * 0.1
    }

    fn aligned(&self, header: &Self) -> bool {
        self.cells.len() == header.cells.len()
            && self.cells.iter().zip(&header.cells).all(|(cell, column)| {
                (cell.x - column.x).abs() < header.size * 0.5 && cell.text.len() <= 96
            })
    }

    // A wide gutter alone could just be two columns of prose. Require a
    // distinct header font or a transition from a label to a numeric value.
    fn header_for(&self, row: &Self) -> bool {
        (2..=12).contains(&self.cells.len())
            && self.cells.iter().all(|cell| cell.text.len() <= 64)
            && row.aligned(self)
            && row.y - self.y <= self.size * 2.5
            && ((self.font.is_some() && self.font != row.font)
                || self.cells.iter().zip(&row.cells).any(|(label, value)| {
                    label.text.chars().any(char::is_alphabetic)
                        && value.text.starts_with(|c: char| c.is_ascii_digit())
                }))
    }
}

fn marker(sign: &str) -> Option<&str> {
    if matches!(sign, "•" | "◦" | "▪" | "-" | "*" | "+") {
        return Some("-");
    }
    let number = sign.strip_suffix(['.', ')'])?;
    (!number.is_empty() && number.len() <= 9 && number.bytes().all(|b| b.is_ascii_digit()))
        .then_some(sign)
}

fn lines(mut glyphs: &mut [Letter], uncertain: &mut bool) -> Vec<Line> {
    glyphs.sort_by(|a, b| a.start.y.total_cmp(&b.start.y));
    let mut lines = Vec::new();
    while let Some(top) = glyphs.first() {
        let baseline = top.size.mul_add(0.25, top.start.y);
        let count = glyphs.partition_point(|g| g.start.y <= baseline);
        let (row, rest) = glyphs.split_at_mut(count);
        row.sort_by(|a, b| a.start.x.total_cmp(&b.start.x));
        if let Some(first) = row.iter().find(|g| !g.text.trim().is_empty()) {
            let line = Line::new(first, row, uncertain);
            if !line.cells.is_empty() {
                lines.push(line);
            }
        }
        glyphs = rest;
    }
    lines
}

fn headings(lines: &[Line]) -> Vec<f64> {
    // Estimate body size from prose, excluding table rows and numeric footers.
    let mut sizes: Vec<_> = lines
        .iter()
        .filter(|line| matches!(line.cells.as_slice(), [cell] if cell.text.chars().any(char::is_alphabetic)))
        .map(|line| line.size)
        .collect();
    sizes.sort_by(f64::total_cmp);
    if let Some(&body) = sizes.get(sizes.len().saturating_sub(1) / 2) {
        sizes.retain(|size| *size >= body * 1.2);
        sizes.dedup_by(|a, b| (*a - *b).abs() < body * 0.05);
        sizes.reverse();
        sizes.truncate(6);
    }
    sizes
}

/// Escape PDF text independently of the Markdown we generate around it.
fn literal(out: &mut String, text: &str) {
    for (i, c) in text.char_indices() {
        if matches!(
            c,
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '&' | '|' | '~' | '#'
        ) || (i == 0 && matches!(c, '-' | '+' | '='))
        {
            out.push('\\');
        }
        out.push(c);
    }
}

fn table_row(out: &mut String, line: &Line, header: bool) {
    out.push('|');
    for cell in &line.cells {
        out.push(' ');
        literal(out, &cell.text);
        out.push_str(" |");
    }
    if header {
        out.push_str("\n|");
        for _ in &line.cells {
            out.push_str(" --- |");
        }
    }
}

#[derive(Clone, Copy)]
enum Block<'a> {
    Heading(usize),
    Item(&'a str, &'a str),
    Paragraph,
    Header,
    Row,
    Columns,
}

impl Block<'_> {
    fn write(self, out: &mut String, line: &Line) {
        match self {
            Self::Header | Self::Row => table_row(out, line, matches!(self, Self::Header)),
            Self::Item(sign, text) => {
                out.push_str(sign);
                out.push(' ');
                literal(out, text);
            }
            Self::Heading(_) | Self::Paragraph | Self::Columns => {
                if let Self::Heading(level) = self {
                    out.extend(std::iter::repeat_n('#', level));
                    out.push(' ');
                }
                for (index, cell) in line.cells.iter().enumerate() {
                    if index > 0 {
                        out.push_str("  \n");
                    }
                    literal(out, &cell.text);
                }
            }
        }
    }
}

pub(super) fn render(
    glyphs: &mut [Letter],
    out: &mut String,
    uncertain: &mut bool,
    budget: u64,
) -> Result<()> {
    let lines = lines(glyphs, uncertain);
    let sizes = headings(&lines);
    let mut remaining = lines.as_slice();
    let mut previous: Option<(&Line, Block<'_>)> = None;
    let mut header: Option<&Line> = None;

    while let Some((line, rest)) = remaining.split_first() {
        let block = if header.is_some_and(|h| line.aligned(h))
            && previous.is_some_and(|(last, _)| line.y - last.y <= line.size * 2.5)
        {
            Block::Row
        } else if rest.first().is_some_and(|row| line.header_for(row)) {
            header = Some(line);
            Block::Header
        } else {
            header = None;
            if line.cells.len() > 1 {
                *uncertain = true;
                Block::Columns
            } else if let Some((sign, text)) = line.item() {
                Block::Item(sign, text)
            } else if let Some(level) = sizes
                .iter()
                .position(|size| (size - line.size).abs() < line.size * 0.05)
            {
                Block::Heading(level + 1)
            } else {
                Block::Paragraph
            }
        };

        match (previous, block) {
            _ if out.is_empty() => {}
            (_, Block::Row) | (Some((_, Block::Item(_, _))), Block::Item(_, _)) => out.push('\n'),
            (Some((last, Block::Paragraph | Block::Item(_, _))), Block::Paragraph)
                if line.continues(last) =>
            {
                out.push(' ');
            }
            _ => out.push_str("\n\n"),
        }
        block.write(out, line);
        if u64::try_from(out.len()).unwrap_or(u64::MAX) > budget {
            return Err(limit("the Markdown exceeds the job or Markdown size limit"));
        }
        previous = Some((line, block));
        remaining = rest;
    }
    Ok(())
}

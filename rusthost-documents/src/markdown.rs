//! Markdown for display inside a page of the application. Everything that is
//! not plain formatting or an ordinary web link becomes text.

use std::fmt;

use pulldown_cmark::{Alignment, Event, LinkType, Options, Parser, Tag, TagEnd, html};
use url::Url;

use crate::{
    Result,
    api::Rendered,
    limit, unsupported,
    worker::{Task, progress},
};

const MAX_DEPTH: usize = 64;
const MAX_CELLS: usize = 128 * 1024;
const MAX_URL: usize = 2048;

pub fn render(task: &Task) -> Result<Rendered> {
    progress("reading", None)?;
    let data = task.source(task.settings().markdown_bytes)?;
    let text = std::str::from_utf8(&data)
        .map_err(|_error| unsupported("the document is not valid UTF-8 text"))?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() || text.contains('\0') {
        return Err(unsupported("the document is empty or contains binary data"));
    }
    progress("rendering", None)?;
    let budget = usize::try_from(task.max_output()).unwrap_or(usize::MAX);
    let html = to_html(text, task.settings().html_bytes.min(budget))
        .ok_or_else(|| limit("the document is too complex or its preview is too large"))?;
    if html.trim().is_empty() {
        return Err(unsupported("the document has no visible content"));
    }
    task.write("html", "preview.html", "text/html", html.as_bytes())?;
    Ok(Rendered { bytes: html.len() })
}

/// Stops while writing, because escaped text can be much longer.
struct Bounded {
    html: String,
    most: usize,
}

impl fmt::Write for Bounded {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if self.html.len().saturating_add(text.len()) > self.most {
            return Err(fmt::Error);
        }
        self.html.push_str(text);
        Ok(())
    }
}

fn web_address(link: &str) -> Option<String> {
    if link.len() > MAX_URL {
        return None;
    }
    let url = Url::parse(link.trim()).ok()?;
    // An account name in front of the host only serves to mislead a reader.
    let plain = matches!(url.scheme(), "http" | "https")
        && url.as_str().len() <= MAX_URL
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none();
    plain.then(|| url.into())
}

/// The parser completes short table rows before it reports anything.
fn too_many_cells(text: &str) -> bool {
    let mut rows = 0_usize;
    let mut columns = 0_usize;
    for line in text.split(['\r', '\n']).filter(|line| !line.is_empty()) {
        rows = rows.saturating_add(1);
        columns = columns.max(line.matches('|').count().saturating_add(1));
    }
    rows.saturating_mul(columns) > MAX_CELLS
}

fn to_html(text: &str, most: usize) -> Option<String> {
    if text.contains('|') && too_many_cells(text) {
        return None;
    }
    let mut depth = 0_usize;
    let mut links = Vec::new();
    let events = Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH)
        .take_while(|event| {
            match event {
                Event::Start(_) => depth = depth.saturating_add(1),
                Event::End(_) => depth = depth.saturating_sub(1),
                _ => {}
            }
            depth <= MAX_DEPTH
        })
        .filter_map(|event| match event {
            Event::Html(raw) | Event::InlineHtml(raw) => Some(Event::Text(raw)),
            // Alignment would need inline styles, which a strict page forbids.
            Event::Start(Tag::Table(mut columns)) => {
                columns.fill(Alignment::None);
                Some(Event::Start(Tag::Table(columns)))
            }
            Event::Start(Tag::Image {
                link_type: _,
                dest_url: _,
                title: _,
                id: _,
            }) => Some(Event::Text("[image omitted] ".into())),
            Event::End(TagEnd::Image) => None,
            Event::Start(Tag::Link {
                link_type: _,
                dest_url,
                title: _,
                id: _,
            }) => {
                let address = web_address(&dest_url);
                links.push(address.is_some());
                address.map(|address| {
                    Event::Start(Tag::Link {
                        link_type: LinkType::Inline,
                        dest_url: address.into(),
                        title: "".into(),
                        id: "".into(),
                    })
                })
            }
            Event::End(TagEnd::Link) => links.pop()?.then_some(event),
            event => Some(event),
        });
    let mut output = Bounded {
        html: String::new(),
        most,
    };
    html::write_html_fmt(&mut output, events).ok()?;
    (depth == 0).then_some(output.html)
}

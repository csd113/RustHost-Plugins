//! Answering a search.

use std::ops::Range;

use rusthost_plugin::{Call, framing};
use tantivy::{
    TantivyDocument,
    collector::{Count, TopDocs},
    schema::{Field, Value as _},
    snippet::SnippetGenerator,
};

use crate::{
    Result,
    api::{Found, Hit, Piece, Search, Settings},
    engine, invalid, limit, query,
    store::Place,
    unusable,
};

const SNIPPET_BYTES: usize = 200;

pub fn search(call: &Call, args: &Search) -> Result<Found> {
    call.check_cancelled()?;
    let settings: Settings = call.settings()?;
    if args.access.is_empty() {
        return Err(invalid("a search needs at least one access label"));
    }
    if args.filters.iter().any(|filter| filter.name.contains('\0')) {
        return Err(invalid("a field name cannot contain a NUL character"));
    }
    if !(1..=settings.results).contains(&args.limit) {
        return Err(limit(format!(
            "a page may have 1 to {} results",
            settings.results
        )));
    }
    if args.offset.saturating_add(args.limit) > settings.result_depth {
        return Err(limit(format!(
            "only the first {} results can be paged through",
            settings.result_depth
        )));
    }
    let open = Place::of(call, &args.index)?.open(call)?;
    let fields = open.fields;
    let Some(query) = query::build(args, fields) else {
        return Ok(Found::default());
    };
    let searcher = open.reader()?.searcher();
    let page = TopDocs::with_limit(args.limit)
        .and_offset(args.offset)
        .order_by_score();
    call.check_cancelled()?;
    let (total, best) = searcher.search(&query, &(Count, page)).map_err(engine)?;

    call.check_cancelled()?;
    let marker = |field| SnippetGenerator::create(&searcher, &query, field).map_err(engine);
    let mut titles = marker(fields.title)?;
    // A title is already bounded by the input schema. Highlight it in full.
    titles.set_max_num_chars(usize::MAX);
    let mut bodies = marker(fields.body)?;
    bodies.set_max_num_chars(SNIPPET_BYTES);
    let mut hits = Vec::with_capacity(best.len());
    for (_, address) in best {
        call.check_cancelled()?;
        let document: TantivyDocument = searcher.doc(address).map_err(engine)?;
        let title = stored(&document, fields.title)?;
        hits.push(Hit {
            id: stored(&document, fields.id)?.to_owned(),
            title: pieces(title, titles.snippet(title).highlighted().iter().cloned()),
            snippet: mark_best(&bodies, stored(&document, fields.body)?),
        });
    }
    let found = Found { total, hits };
    // Dense highlighting can expand a legal page past the SDK frame limit.
    // Reserve space for the reply envelope, including the numeric call id.
    if !framing::encode(&found).is_ok_and(|frame| frame.len() <= framing::MAX_FRAME_BYTES - 128) {
        return Err(limit(
            "the search reply is too large; request fewer results",
        ));
    }
    Ok(found)
}

fn stored(document: &TantivyDocument, field: Field) -> Result<&str> {
    document
        .get_first(field)
        .and_then(|value| value.as_str())
        .ok_or_else(unusable)
}

/// The best part of the text, or its beginning if only the title matched.
fn mark_best(marker: &SnippetGenerator, text: &str) -> Vec<Piece> {
    let found = marker.snippet(text);
    if found.is_empty() {
        let end = text.floor_char_boundary(SNIPPET_BYTES);
        return pieces(text.get(..end).unwrap_or_default(), std::iter::empty());
    }
    pieces(found.fragment(), found.highlighted().iter().cloned())
}

/// Cut a text at its matches, which are in order and do not overlap.
fn pieces(text: &str, matches: impl Iterator<Item = Range<usize>>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut push = |range: Range<usize>, matched| {
        if let Some(text) = text.get(range).filter(|text| !text.is_empty()) {
            pieces.push(Piece {
                text: text.to_owned(),
                matched,
            });
        }
    };
    let mut end = 0;
    for range in matches {
        push(end..range.start, false);
        end = range.end;
        push(range, true);
    }
    push(end..text.len(), false);
    pieces
}

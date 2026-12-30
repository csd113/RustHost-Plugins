//! From what a visitor typed to a query.
//!
//! Tantivy's own query language is not used: it would let a visitor name the
//! access labels and filters of a document and ask for costly patterns.

use tantivy::{
    Term,
    query::{BooleanQuery, BoostQuery, Occur, PhraseQuery, Query, TermQuery, TermSetQuery},
    schema::{Field, IndexRecordOption},
    tokenizer::TextAnalyzer,
};

use crate::{
    api::Search,
    index::{Fields, analyzer, filter_term},
};

const TITLE_BOOST: f32 = 2.0;

/// Words with their positions, because a phrase may contain a gap.
type Words = Vec<(usize, String)>;

/// `None` if the text has no words, which nothing matches.
///
/// The access labels and filters are conditions of the query itself, so they
/// also apply to the total and to every page.
pub fn build(args: &Search, fields: Fields) -> Option<BooleanQuery> {
    let mut parts = text(&args.query, fields);
    if parts.is_empty() {
        return None;
    }
    let labels = args
        .access
        .iter()
        .map(|label| Term::from_field_text(fields.access, label));
    parts.push(Box::new(TermSetQuery::new(labels)));
    for filter in &args.filters {
        let values = filter
            .values
            .iter()
            .map(|value| filter_term(fields, &filter.name, value));
        parts.push(Box::new(TermSetQuery::new(values)));
    }
    Some(BooleanQuery::intersection(parts))
}

fn text(query: &str, fields: Fields) -> Vec<Box<dyn Query>> {
    let mut analyzer = analyzer();
    let mut parts = Vec::new();
    let sections = query.split('"').count();
    for (number, section) in query.split('"').enumerate() {
        let words = words(&mut analyzer, section);
        // A quote that is never closed does not start a phrase.
        let quoted = number % 2 == 1 && number.saturating_add(1) < sections;
        if quoted && words.len() > 1 {
            parts.push(anywhere(fields, |field| phrase(field, &words)));
        } else {
            for (_, word) in &words {
                parts.push(anywhere(fields, |field| {
                    Box::new(TermQuery::new(
                        Term::from_field_text(field, word),
                        IndexRecordOption::WithFreqs,
                    ))
                }));
            }
        }
    }
    parts
}

fn words(analyzer: &mut TextAnalyzer, text: &str) -> Words {
    let mut words = Words::new();
    analyzer
        .token_stream(text)
        .process(&mut |token| words.push((token.position, token.text.clone())));
    words
}

fn phrase(field: Field, words: &Words) -> Box<dyn Query> {
    let terms = words
        .iter()
        .map(|(position, word)| (*position, Term::from_field_text(field, word)))
        .collect();
    Box::new(PhraseQuery::new_with_offset(terms))
}

/// In the title or in the body, and better in the title.
fn anywhere(fields: Fields, query: impl Fn(Field) -> Box<dyn Query>) -> Box<dyn Query> {
    Box::new(BooleanQuery::new(vec![
        (
            Occur::Should,
            Box::new(BoostQuery::new(query(fields.title), TITLE_BOOST)),
        ),
        (Occur::Should, query(fields.body)),
    ]))
}

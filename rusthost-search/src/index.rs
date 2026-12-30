//! The layout of an index. Changing it makes existing indexes unusable until
//! the application fills them again.

use tantivy::{
    Index, IndexBuilder, Term,
    schema::{Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions},
    tokenizer::{
        AsciiFoldingFilter, LowerCaser, RemoveLongFilter, SimpleTokenizer, TextAnalyzer,
        TokenizerManager,
    },
};

const WORDS: &str = "words";
/// Longer runs of letters are rarely words, and nobody searches for them.
const LONGEST_WORD: usize = 40;

#[derive(Clone, Copy)]
pub struct Fields {
    pub id: Field,
    pub title: Field,
    pub body: Field,
    /// Who may find the document.
    pub access: Field,
    /// A name and a value in one term, see [`filter_term`].
    pub filter: Field,
}

pub fn layout() -> (Schema, Fields) {
    let words = TextOptions::default().set_stored().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(WORDS)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let mut schema = Schema::builder();
    let fields = Fields {
        id: schema.add_text_field("id", STRING | STORED),
        title: schema.add_text_field("title", words.clone()),
        body: schema.add_text_field("body", words),
        access: schema.add_text_field("access", STRING),
        filter: schema.add_text_field("filter", STRING),
    };
    (schema.build(), fields)
}

/// Splits text at everything that is not a letter or digit, and ignores case
/// and accents.
pub fn analyzer() -> TextAnalyzer {
    TextAnalyzer::builder(SimpleTokenizer::default())
        .filter(RemoveLongFilter::limit(LONGEST_WORD))
        .filter(LowerCaser)
        .filter(AsciiFoldingFilter)
        .build()
}

fn tokenizers() -> TokenizerManager {
    let tokenizers = TokenizerManager::default();
    tokenizers.register(WORDS, analyzer());
    tokenizers
}

pub fn builder(schema: Schema) -> IndexBuilder {
    Index::builder().schema(schema).tokenizers(tokenizers())
}

pub fn use_tokenizers(index: &mut Index) {
    index.set_tokenizers(tokenizers());
}

/// The names come from the application, so a separator that a name cannot
/// contain keeps `a` = `b:c` apart from `a:b` = `c`.
pub fn filter_text(name: &str, value: &str) -> String {
    format!("{name}\0{value}")
}

pub fn filter_term(fields: Fields, name: &str, value: &str) -> Term {
    Term::from_field_text(fields.filter, &filter_text(name, value))
}

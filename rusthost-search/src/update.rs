//! Changing an index. A job changes everything it was asked to, or nothing.

use std::collections::BTreeSet;

use rusthost_plugin::Call;
use tantivy::{
    Searcher, TantivyDocument, Term,
    collector::Count,
    indexer::{IndexWriter, IndexWriterOptions, LogMergePolicy},
    query::TermQuery,
    schema::IndexRecordOption,
};

use crate::{
    Result,
    api::{Document, DropIndex, Dropped, Settings, Update, Updated},
    engine,
    index::{Fields, filter_text},
    invalid, limit,
    store::{Open, Place},
};

/// The least that Tantivy accepts. A job cannot have more than 1 MiB of text.
const WRITER_MEMORY: usize = 15_000_000;
/// Rewrite a part of the index when more than this share of it was deleted, so
/// that removed text does not stay on disk.
const DELETED_SHARE: f32 = 0.2;

pub fn update(call: &Call, args: Update) -> Result<Updated> {
    call.check_cancelled()?;
    let settings: Settings = call.settings()?;
    check(&args, &settings)?;
    let place = Place::of(call, &args.index)?;
    if call.worker_threads() < 3 {
        return Err(limit("indexing requires at least 3 worker_threads"));
    }
    place.update(call, &settings, args.documents.is_empty(), |open| {
        apply(call, open, args, &settings)
    })
}

fn apply(call: &Call, mut open: Open, args: Update, settings: &Settings) -> Result<Updated> {
    let fields = open.fields;
    // Compress on the existing worker instead of spawning extra threads.
    open.index.settings_mut().docstore_compress_dedicated_thread = false;
    let mut writer = open
        .index
        .writer_with_options::<TantivyDocument>(
            IndexWriterOptions::builder()
                .memory_budget_per_thread(WRITER_MEMORY)
                .num_worker_threads(1)
                .num_merge_threads(1)
                .build(),
        )
        .map_err(engine)?;
    let mut merges = LogMergePolicy::default();
    merges.set_del_docs_ratio_before_merge(DELETED_SHARE);
    writer.set_merge_policy(Box::new(merges));

    // Only the writer changes the index, so these counts stay right.
    let reader = open.reader()?;
    let before = reader.searcher();
    let removed = existing(call, &before, fields, args.remove.iter())?;
    let replaced = existing(
        call,
        &before,
        fields,
        args.documents.iter().map(|one| &one.id),
    )?;
    let sent = count(args.documents.len());
    let documents = before
        .num_docs()
        .saturating_add(sent)
        .saturating_sub(replaced.saturating_add(removed));
    if sent > replaced && documents > settings.documents {
        return Err(limit(format!(
            "the index would have {documents} documents and may have {}",
            settings.documents
        )));
    }

    drop(before);
    drop(reader);
    stage(call, &writer, fields, &args.remove, args.documents)?;
    call.progress("saving", None);
    call.check_cancelled()?;
    let prepared = writer.prepare_commit().map_err(engine)?;
    call.check_cancelled()?;
    prepared.commit().map_err(engine)?;
    // The batch is committed. A new index still needs its publication rename.
    call.progress("tidying", None);
    if let Err(error) = writer.wait_merging_threads() {
        eprintln!("Search could not tidy an index: {error}");
    }
    Ok(Updated {
        added: sent.saturating_sub(replaced),
        replaced,
        removed,
        documents,
    })
}

pub fn drop_index(call: &Call, args: &DropIndex) -> Result<Dropped> {
    call.check_cancelled()?;
    let dropped = Place::of(call, &args.index)?.delete(call)?;
    Ok(Dropped { dropped })
}

fn count(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

fn check(args: &Update, settings: &Settings) -> Result<()> {
    let changes = args.documents.len().saturating_add(args.remove.len());
    if changes == 0 {
        return Err(invalid("there is nothing to add or remove"));
    }
    if changes > settings.batch_documents {
        return Err(limit(format!(
            "a job may change {} documents and has {changes}",
            settings.batch_documents
        )));
    }
    let mut ids = BTreeSet::new();
    for id in args.documents.iter().map(|one| &one.id).chain(&args.remove) {
        if !ids.insert(id) {
            return Err(invalid("a document id occurs more than once in the job"));
        }
    }
    for document in &args.documents {
        if document.title.len().saturating_add(document.body.len()) > settings.document_bytes {
            return Err(limit(format!(
                "the title and body of a document may have {} bytes",
                settings.document_bytes
            )));
        }
        if document.access.is_empty() {
            return Err(invalid("a document needs at least one access label"));
        }
        if document
            .fields
            .iter()
            .any(|field| field.name.contains('\0'))
        {
            return Err(invalid("a field name cannot contain a NUL character"));
        }
    }
    Ok(())
}

/// How many of the documents are in the index.
fn existing<'a>(
    call: &Call,
    searcher: &Searcher,
    fields: Fields,
    ids: impl Iterator<Item = &'a String>,
) -> Result<u64> {
    let mut total = 0_u64;
    for id in ids {
        call.check_cancelled()?;
        let query = TermQuery::new(
            Term::from_field_text(fields.id, id),
            IndexRecordOption::Basic,
        );
        total = total.saturating_add(count(searcher.search(&query, &Count).map_err(engine)?));
    }
    Ok(total)
}

/// Nothing is saved until the commit. Dropping the writer forgets it all.
fn stage(
    call: &Call,
    writer: &IndexWriter,
    fields: Fields,
    remove: &[String],
    documents: Vec<Document>,
) -> Result<()> {
    for id in remove {
        call.check_cancelled()?;
        writer.delete_term(Term::from_field_text(fields.id, id));
    }
    let total = f64::from(u32::try_from(documents.len()).unwrap_or(u32::MAX));
    for (done, document) in (0_u32..).zip(documents) {
        call.check_cancelled()?;
        if done.is_multiple_of(16) {
            call.progress("indexing", Some(f64::from(done) / total));
        }
        writer.delete_term(Term::from_field_text(fields.id, &document.id));
        writer
            .add_document(record(fields, &document))
            .map_err(engine)?;
    }
    Ok(())
}

fn record(fields: Fields, document: &Document) -> TantivyDocument {
    let mut record = TantivyDocument::default();
    record.add_text(fields.id, &document.id);
    record.add_text(fields.title, &document.title);
    record.add_text(fields.body, &document.body);
    for label in &document.access {
        record.add_text(fields.access, label);
    }
    for field in &document.fields {
        record.add_text(fields.filter, filter_text(&field.name, &field.value));
    }
    record
}

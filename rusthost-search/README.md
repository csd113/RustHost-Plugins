# RustHost Search

Search gives RustHost applications private full-text search: ranked results, paging, filters and marked matches. It is built on [Tantivy](https://github.com/quickwit-oss/tantivy), runs entirely on your computer and makes no network connections.

This is the `rusthost-search` 0.1.0 plugin for [issue 10](https://github.com/csd113/RustHost-Plugins/issues/10). It uses plugin protocol 1 and the SDK of [RustHost 58875c4f](https://github.com/csd113/RustHost/tree/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c). It has not been released. It was tested on macOS on Apple Silicon. CI is configured to check it on Linux and macOS, on ARM64 and x86-64, and on Windows x86-64.

## How it works

- An application sends copies of its documents in **jobs** and asks for results with an immediate **request**.
- The application's database stays the original. An index can always be dropped and filled again.
- Each index belongs to the application that created it. RustHost tells the plugin who is calling, so an application cannot name another one's index. Calls by the operator have a separate space of their own.
- Each document carries **access labels**, and each search carries the labels of the reader. A document that shares no label with the reader is neither returned nor counted.

**The application decides which labels a reader has.** It has to derive them from the signed-in session, never from the request. Search only compares them.

## Operations

| Operation | Kind | What it does |
| --- | --- | --- |
| `rusthost-search.update` | Job | Add, replace and remove documents. The first document creates the index |
| `rusthost-search.drop` | Job | Delete an index with all its documents |
| `rusthost-search.search` | Request | Find documents |

Applications and the operator can call them. The [manifest](plugin.toml) and the [schemas](schemas) are the complete definition.

### Update

```json
{
  "index": "wiki",
  "documents": [
    {
      "id": "page-7",
      "title": "Green tea",
      "body": "Steep the leaves for two minutes.",
      "access": ["public"],
      "fields": [{ "name": "topic", "value": "drinks" }]
    }
  ],
  "remove": ["page-3"]
}
```

`id`, `body` and `access` are required. A document replaces the one with the same `id` completely. Unknown ids in `remove` are ignored. The result counts what was `added`, `replaced` and `removed`, and the `documents` now in the index.

Each update publishes one batch atomically. A first batch becomes searchable only after it commits. Cancellation before publication leaves the previous results intact. During `saving` or `tidying`, or after losing a reply, the batch may already have committed. Reconcile with current records before retrying. Replaying an older job can overwrite a later edit or restore revoked labels.

RustHost runs queued jobs one at a time in submission order. The application must submit changes in record order. One job can carry about 1 MiB. Send large collections as several jobs, and wait for some to finish before queuing more than the application's queue holds.

### Search

```json
{
  "index": "wiki",
  "query": "tea \"two minutes\"",
  "access": ["public", "user:12"],
  "filters": [{ "name": "topic", "values": ["drinks", "food"] }],
  "offset": 0,
  "limit": 10
}
```

- Every word has to occur in the title or the body. Words in double quotes have to follow each other. There are no other operators, so a visitor's text can be passed on as it is.
- The tokenizer lowercases words and folds common Latin accents. Title matches get a 2× ranking boost.
- Every filter has to match, with at least one of its values. Names and values are compared exactly. Names cannot contain NUL.
- Text without any word finds nothing and is not an error.

```json
{
  "total": 1,
  "hits": [
    {
      "id": "page-7",
      "title": [{ "text": "Green ", "match": false }, { "text": "tea", "match": true }],
      "snippet": [
        { "text": "Steep the leaves for ", "match": false },
        { "text": "two", "match": true },
        { "text": " ", "match": false },
        { "text": "minutes", "match": true }
      ]
    }
  ]
}
```

`title` and `snippet` are **plain text** in pieces. Escape each piece like any other text and wrap the matches in `<mark>`. If only the title matched, the snippet is the beginning of the body.

`total` counts all matches in the indexed snapshot with the supplied labels and filters. Results with the same rank can change places when the index changes between two pages.

## Use it in an application

```toml
[[plugins]]
id = "rusthost-search"
version = "^0.1"
operations = ["rusthost-search.update", "rusthost-search.search", "rusthost-search.drop"]
required = false
reason = "Search the pages of this wiki"
```

With the [application interface](https://github.com/csd113/RustHost/blob/58875c4f32bfefcb94bfe4b157dd5311ec9b6d9c/wit/app.wit):

```rust
// After saving a page. `then` can name a task that checks the outcome.
let job = jobs::start("rusthost-search.update", &update_json, &[], None)?;

// While answering a visitor. The labels come from the session.
let found = jobs::call("rusthost-search.search", &search_json)?;
```

`jobs::status` reports progress and the result, and `jobs::cancel` stops a job. Start the update after the database transaction has been committed. With `required = false` the application has to work without search when a call fails with `not-approved`, `not-installed` or `disabled`.

**Treat the index as a snapshot.** Remove revoked reader labels from requests immediately. Document edits, deletions and access changes take effect only when their jobs commit. An earlier search may still finish with the old result. Failed, cancelled or missed jobs can leave the index stale indefinitely.

For private records, verify current permissions and content against the application's database before displaying any hit, including its title and snippet. Suppress totals and page counts while visibility may be stale. Filtering a page of hits cannot correct the index total. If current permissions cannot be checked, withhold the results. Reconcile failed jobs from canonical records before trusting the index again.

**To rebuild an index** without an interruption, fill a new one under another name. Pause writes or replay concurrent changes, wait for successful jobs, then switch the application and drop the old index. Allow space and an index slot for both copies.

## Install and configure

Build the package as shown below and inspect it before you trust it. A plugin has the privileges of the account that runs RustHost.

```sh
rusthost-engine package inspect "$package" --data-dir data
rusthost-engine plugin install "$package" --trust-unverified --data-dir data
rusthost-engine plugin settings rusthost-search --data-dir data
rusthost-engine plugin settings rusthost-search --set max_documents=50000 --data-dir data
```

| Setting | Default | Meaning |
| --- | ---: | --- |
| `max_indexes` | 16 | Indexes of one application |
| `max_documents` | 100,000 | Documents in one index |
| `max_storage_bytes` | 1 GiB | Disk space of one application's indexes at which documents are refused. Removing still works |
| `max_batch_documents` | 500 | Documents to add and remove in one job |
| `max_document_bytes` | 512 KiB | Title and body of one document |
| `max_results` | 50 | Results of one search |
| `max_result_depth` | 1,000 | How far a search may page |
| `limits.worker_threads` | 3 | One indexing worker, one merge worker and one segment updater. Lower budgets allow only search and drop |
| `limits.max_concurrent_requests` | 4 | Searches at the same time |
| `limits.job_timeout`, `limits.request_timeout` | 2 min, 10 s | Longest job and search |

The storage limit is checked before a job, so one job can exceed it. Merging parts of an index can briefly need as much space again. `limits.max_concurrent_jobs` is fixed at 1 to keep updates in order. Compression runs on the existing workers. If a saved override sets fewer than three workers, raise it to resume updates. Each index metadata file is limited to 4 MiB.

## Errors

| Code | What to do |
| --- | --- |
| `rusthost-search.index-missing` | Send the documents first. The index was never filled, or was dropped |
| `rusthost-search.index-unusable` | The index is damaged or was made by an incompatible version. Drop it and send the documents again |
| `invalid-arguments` | Correct the call: an unsuitable index name, an id twice in one job, or nothing to change |
| `limit-exceeded` | Check the named budget. If highlights exceed the 1 MiB reply limit, request fewer hits |
| `unavailable` | Another process is still writing to this index. Try again |
| `cancelled` | Check the current state if cancellation raced a commit or drop |
| `internal` | The disk may be full or not readable. The cause is in the plugin's log |

## Privacy and storage

- Indexes are in `plugins/rusthost-search/state/`, in folders that only the account running RustHost can open. They contain the **full text** of the documents and are not encrypted.
- Removed text can stay in these files until parts of the index are merged. Drop retires the index in one rename before removing its files. An interrupted cleanup can leave a private pending directory. The next mutation retries cleanup before proceeding.
- Queries and documents are never logged or sent anywhere. There is no telemetry.
- The order of results depends on how common a word is in the whole index, including documents the reader cannot see. If even that must not show, use separate indexes.
- Indexes stay when the application or the plugin is removed. `rusthost-engine plugin delete-data rusthost-search` deletes all of them. An application installed later under the same id would get the old indexes, so drop them before removing an application for good.
- If the plugin is missing, disabled or fails, only search is unavailable. The site and the administration keep working.

## Limitations

- Words are separated by spaces and punctuation. Languages written without spaces, such as Chinese and Japanese, need exact runs of text.
- Words are matched whole: no word stems, typing corrections, prefixes or wildcards. Words of 40 bytes or more are not indexed.
- Filters compare text. There are no ranges and no sorting by date.
- Documents are text in the arguments of a job. Search does not extract text from files.

## Build and test

```sh
cargo fmt --manifest-path rusthost-search/Cargo.toml --check
cargo clippy --locked --manifest-path rusthost-search/Cargo.toml --all-targets --all-features -- \
  -D warnings -D clippy::all -D clippy::pedantic -D clippy::nursery -D clippy::cargo
cargo test --locked --manifest-path rusthost-search/Cargo.toml
cargo build --release --locked --manifest-path rusthost-search/Cargo.toml
rusthost-pack plugin --manifest rusthost-search/plugin.toml \
  --binary target/release/rusthost-search --target aarch64-apple-darwin --out ./dist
```

The tests drive the executable over the SDK protocol with synthetic pages. They cover ranking, paging, filters, highlights, reply size, expired jobs, caller isolation, label changes, limits and recovery after index damage.

The package includes [third-party notices](licenses/THIRD-PARTY.txt). Tantivy is used without its default features. This leaves out its C dependency (Zstandard) and the word lists it does not need here.

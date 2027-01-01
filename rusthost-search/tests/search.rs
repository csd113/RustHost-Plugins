//! A small synthetic wiki, used by two applications and the operator.

mod support;

use std::fs;

use rusthost_plugin::protocol::code;
use serde_json::{Value, json};

use support::{Host, Test};

const PUBLIC: &[&str] = &["public"];

fn page(id: &str, title: &str, body: &str, access: &[&str], topic: &str) -> Value {
    json!({
        "id": id, "title": title, "body": body, "access": access,
        "fields": [{"name": "topic", "value": topic}, {"name": "kind", "value": "page"}]
    })
}

fn wiki() -> Value {
    json!({"index": "wiki", "documents": [
        page("tea", "Green tea", "Steep the leaves for two minutes.", &["public"], "drinks"),
        page("pot", "Kettles", "A kettle for tea, or for hot water.", &["public"], "tools"),
        page("cafe", "Le Café", "Coffee <b>and</b> cake near the harbour.", &["public"], "places"),
        page("plan", "Tea budget", "The secret tea budget.", &["user:1", "staff"], "drinks"),
    ]})
}

#[test]
fn ranks_filters_pages_and_marks_matches() -> Test {
    let mut host = Host::new()?;
    host.set("max_results", 64);
    let app = host.app("wiki-app");
    app.ok("update", wiki())?;
    // A match in the title counts for more.
    assert_eq!(
        app.find("TEA", PUBLIC, json!({}))?,
        (2, vec!["tea".into(), "pot".into()])
    );
    let second = json!({"offset": 1, "limit": 1});
    assert_eq!(app.find("tea", PUBLIC, second)?, (2, vec!["pot".into()]));
    // Every word is needed, and a phrase needs its order.
    assert_eq!(app.find("tea minutes", PUBLIC, json!({}))?.0, 1);
    assert_eq!(app.find("\"hot water\"", PUBLIC, json!({}))?.0, 1);
    assert_eq!(app.find("\"water hot\"", PUBLIC, json!({}))?.0, 0);
    assert_eq!(app.find("?!", PUBLIC, json!({}))?.0, 0);

    // Values of one filter are alternatives, and all filters have to match.
    let topics = |values: Value, kind: &str| json!({"filters": [{"name": "topic", "values": values}, {"name": "kind", "values": [kind]}]});
    let either = topics(json!(["tools", "places"]), "page");
    assert_eq!(app.find("tea", PUBLIC, either)?, (1, vec!["pot".into()]));
    assert_eq!(
        app.find("tea", PUBLIC, topics(json!(["tools"]), "talk"))?.0,
        0
    );

    // Accents do not matter, and markup stays plain text.
    let found = app.ok(
        "search",
        json!({"index": "wiki", "query": "cafe cake", "access": ["public"]}),
    )?;
    assert_eq!(
        found.pointer("/hits/0"),
        Some(&json!({
            "id": "cafe",
            "title": [{"text": "Le ", "match": false}, {"text": "Café", "match": true}],
            "snippet": [
                {"text": "Coffee <b>and</b> ", "match": false},
                {"text": "cake", "match": true},
                {"text": " near the harbour", "match": false}
            ]
        }))
    );
    // Every match in a long title should be marked, even beyond the
    // default fragment. A page too large for IPC must return a useful error.
    let title = "a ".repeat(256);
    let body = "a ".repeat(100);
    let dense: Vec<_> = (0..64)
        .map(|id| page(&format!("dense-{id}"), &title, &body, PUBLIC, "notes"))
        .collect();
    app.ok("update", json!({"index": "dense", "documents": dense}))?;
    let search = |limit| json!({"index": "dense", "query": "a", "access": PUBLIC, "limit": limit});
    app.refused("search", search(64), code::LIMIT_EXCEEDED)?;
    let found = app.ok("search", search(1))?;
    let pieces = found
        .pointer("/hits/0/title")
        .and_then(Value::as_array)
        .ok_or("long title")?;
    assert_eq!(
        pieces
            .iter()
            .filter(|piece| piece.get("match") == Some(&Value::Bool(true)))
            .count(),
        256
    );
    Ok(())
}

#[test]
fn a_job_changes_everything_or_nothing() -> Test {
    let host = Host::new()?;
    let app = host.app("wiki-app");
    app.ok("update", wiki())?;
    let edit = json!({
        "index": "wiki",
        "documents": [
            page("tea", "Oolong", "Steep it longer.", &["public"], "drinks"),
            page("new", "Oolong pots", "Small and round.", &["public"], "tools"),
        ],
        "remove": ["pot", "never-there"]
    });
    // The deadline has already passed.
    let late = app.call("update", edit.clone(), 0)?;
    assert_eq!(
        late.error.map(|error| error.code).as_deref(),
        Some(code::CANCELLED)
    );
    let dropped = app.call("drop", json!({"index": "wiki"}), 0)?;
    assert_eq!(
        dropped.error.map(|error| error.code).as_deref(),
        Some(code::CANCELLED)
    );
    assert_eq!(app.find("tea", PUBLIC, json!({}))?.0, 2);
    assert_eq!(app.find("oolong", PUBLIC, json!({}))?.0, 0);

    assert_eq!(
        app.ok("update", edit)?,
        json!({"added": 1, "replaced": 1, "removed": 1, "documents": 4})
    );
    assert_eq!(app.find("tea", PUBLIC, json!({}))?.0, 0);
    assert_eq!(app.find("oolong", PUBLIC, json!({}))?.0, 2);
    Ok(())
}

#[test]
fn nobody_finds_what_is_not_theirs() -> Test {
    let host = Host::new()?;
    let (app, other) = (host.app("wiki-app"), host.app("other-app"));
    app.ok("update", wiki())?;
    // Neither the total nor a page gives a private document away.
    assert_eq!(app.find("budget", PUBLIC, json!({}))?, (0, vec![]));
    assert_eq!(app.find("budget", &["user:12", "Staff"], json!({}))?.0, 0);
    assert_eq!(app.find("tea", &["public", "user:1"], json!({}))?.0, 3);
    // A replacement revokes the old label and removes the old filter.
    let changed = page("pot", "Kettles", "A kettle for tea.", &["staff"], "kitchen");
    app.ok("update", json!({"index":"wiki", "documents":[changed]}))?;
    assert_eq!(app.find("tea", PUBLIC, json!({}))?, (1, vec!["tea".into()]));
    let old = json!({"filters":[{"name":"topic","values":["tools"]}]});
    assert_eq!(app.find("kettle", &["staff"], old)?.0, 0);
    assert_eq!(app.find("kettle", &["staff"], json!({}))?.0, 1);
    // What a visitor types is only ever text.
    for query in ["access:staff", "* OR budget", "filter:drinks", "id:plan"] {
        assert_eq!(app.find(query, PUBLIC, json!({}))?.0, 0, "{query}");
    }
    let nobody = json!({"index": "wiki", "query": "tea", "access": []});
    app.refused("search", nobody, code::INVALID_ARGUMENTS)?;

    let search = json!({"index": "wiki", "query": "tea", "access": ["public"]});
    for stranger in [&other, &host.operator()] {
        stranger.refused("search", search.clone(), "rusthost-search.index-missing")?;
        let gone = stranger.ok("drop", json!({"index": "wiki"}))?;
        assert_eq!(gone, json!({"dropped": false}));
    }
    let outside = json!({"index": "../wiki-app/index-wiki"});
    other.refused("drop", outside, code::INVALID_ARGUMENTS)?;
    let mine = page("mine", "Tea", "Another application.", &["public"], "drinks");
    other.ok("update", json!({"index": "wiki", "documents": [mine]}))?;
    assert_eq!(
        other.find("tea", PUBLIC, json!({}))?,
        (1, vec!["mine".into()])
    );
    other.ok("drop", json!({"index": "wiki"}))?;
    assert_eq!(app.find("tea", PUBLIC, json!({}))?, (1, vec!["tea".into()]));
    Ok(())
}

#[test]
fn limits_leave_room_for_repair() -> Test {
    let mut host = Host::new()?;
    host.set("max_documents", 3);
    host.set("max_indexes", 1);
    let app = host.app("wiki-app");
    app.refused("update", wiki(), code::LIMIT_EXCEEDED)?;
    let absent = json!({"index":"wiki","query":"tea","access":PUBLIC});
    app.refused("search", absent, "rusthost-search.index-missing")?;
    host.set("max_documents", 4);
    host.app("wiki-app").ok("update", wiki())?;
    let app = host.app("wiki-app");
    let extra = |index: &str| json!({"index": index, "documents": [page("extra", "Extra", "", &["public"], "tools")]});
    app.refused("update", extra("wiki"), code::LIMIT_EXCEEDED)?;
    app.refused("update", extra("second"), code::LIMIT_EXCEEDED)?;
    let twice = json!({"index": "wiki", "remove": ["tea", "tea"]});
    app.refused("update", twice, code::INVALID_ARGUMENTS)?;
    let deep = json!({"index": "wiki", "query": "tea", "access": ["public"], "offset": 1000});
    app.refused("search", deep, code::LIMIT_EXCEEDED)?;

    // A full store refuses documents but still lets the application remove some.
    host.set("max_storage_bytes", 1);
    let app = host.app("wiki-app");
    app.refused("update", wiki(), code::LIMIT_EXCEEDED)?;
    app.ok("update", json!({"index": "wiki", "remove": ["tea"]}))?;

    // A damaged index says what to do, and dropping it works.
    let host = Host::new()?;
    let app = host.app("wiki-app");
    app.ok("update", wiki())?;
    let meta = host.state().join("apps/wiki-app/index-wiki/meta.json");
    fs::remove_file(&meta)?;
    app.refused("update", extra("wiki"), "rusthost-search.index-unusable")?;
    fs::write(meta, "{")?;
    let search = json!({"index": "wiki", "query": "tea", "access": ["public"]});
    app.refused("search", search, "rusthost-search.index-unusable")?;
    app.refused("update", wiki(), "rusthost-search.index-unusable")?;
    assert_eq!(
        app.ok("drop", json!({"index": "wiki"}))?,
        json!({"dropped": true})
    );
    app.ok("update", wiki())?;
    assert_eq!(app.find("tea", PUBLIC, json!({}))?.0, 2);
    Ok(())
}

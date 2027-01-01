use crate::{Error, Invalid, Result, archive, request};
use serde_json::{Value, json};

fn call(name: &str, args: &Value) -> Result<Value> {
    let reply = request(&format!("rusthost-general.{name}"), &args.to_string())?;
    serde_json::from_str(&reply).map_err(|_parse| Invalid("malformed response"))
}

#[test]
fn validate_reports_pointers_and_refuses_nested_references() -> Result<()> {
    assert!(request("rusthost-general.validate", "[true,42]").is_err());
    let result = call(
        "validate",
        &json!({
            "schema":{"type":"object","properties":{"a/b":{"type":"integer"}}},
            "instance":{"a/b":"secret"}
        }),
    )?;
    assert_eq!(result.pointer("/errors/0/path"), Some(&json!("/a~1b")));
    assert_eq!(result.pointer("/errors/0/keyword"), Some(&json!("type")));
    assert!(!result.to_string().contains("secret"));
    assert!(
        call(
            "validate",
            &json!({"schema":{"items":{"$ref":"https://invalid.example"}},"instance":[]})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn zip_selection_is_exact_and_untrusted_metadata_fails_closed() -> Result<()> {
    let bytes = archive::create(&[("dir/a", b"selected"), ("b", b"private")])?;
    assert_eq!(archive::inspect(&bytes)?.len(), 2);
    assert_eq!(archive::extract(&bytes, &["dir/a"])?, [b"selected"]);
    assert!(archive::extract(&bytes, &["dir/a", "missing"]).is_err());
    assert!(archive::create(&[("dir", b""), ("DIR/a", b"")]).is_err());
    let mut bad = bytes;
    // Change both the local and central names, preserving lengths.
    for start in 0..bad.len() {
        if let Some(part) = bad.get_mut(start..start + 5)
            && part == b"dir/a"
        {
            part.copy_from_slice(b"../ab");
        }
    }
    assert!(archive::extract(&bad, &["b"]).is_err());
    Ok(())
}

#[test]
fn zip_rejects_excessive_expansion_before_reading() -> Result<()> {
    use std::io::{Cursor, Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let error = Invalid("fixture");
    writer
        .start_file(
            "large",
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .map_err(|_zip| error)?;
    writer.write_all(&vec![0; 65536]).map_err(|_io| error)?;
    let bytes = writer.finish().map_err(|_zip| error)?.into_inner();
    assert_eq!(archive::inspect(&bytes), Err(Error::Limit));
    Ok(())
}

#[test]
fn quoted_fields_survive_csv_to_tsv_and_malformed_rows_fail() -> Result<()> {
    let parsed = call(
        "table-parse",
        &json!({"format":"csv","text":"id,note\r\n01,\"a,\n\"\"b\"\"\"\r\n"}),
    )?;
    let expected = json!([{"id":"01","note":"a,\n\"b\""}]);
    assert_eq!(parsed.get("rows"), Some(&expected));
    let written = call(
        "table-write",
        &json!({"format":"tsv","columns":["note","id"],"rows":expected}),
    )?;
    assert_eq!(written, json!({"text":"note\tid\n\"a,\n\"\"b\"\"\"\t01\n"}));
    for text in ["a,a\n1,2", "a,b\n1", "a\n\"oops"] {
        assert!(call("table-parse", &json!({"text":text,"format":"csv"})).is_err());
    }
    Ok(())
}

#[test]
fn incompatible_documents_are_not_silently_coerced() -> Result<()> {
    for (format, text) in [
        ("toml", "when = 2024-01-01"),
        ("toml", "n = nan"),
        ("yaml", "n: .inf"),
        ("yaml", "a: &x [1]\nb: *x"),
        ("yaml", "a: 1\na: 2"),
    ] {
        assert!(
            call("format-parse", &json!({"format":format,"text":text})).is_err(),
            "{text}"
        );
    }
    assert!(
        call(
            "format-write",
            &json!({"format":"toml","value":{"lost":null}})
        )
        .is_err()
    );
    let value = json!({"a":["true","1"],"b":false});
    for format in ["toml", "yaml"] {
        let written = call("format-write", &json!({"format":format,"value":value}))?;
        let parsed = call(
            "format-parse",
            &json!({"format":format,"text":written.get("text")}),
        )?;
        assert_eq!(parsed.get("value"), Some(&value));
    }
    Ok(())
}

#[test]
fn sample_variance_and_interpolation_use_the_requested_conventions() -> Result<()> {
    let summary = call(
        "statistics",
        &json!({"values":[4,1,3,2],"method":"sample","percentiles":[75,0]}),
    )?;
    assert_eq!(summary.get("percentiles"), Some(&json!([3.25, 1.0])));
    assert_eq!(summary.get("variance"), Some(&json!(5.0 / 3.0)));
    assert!(call("statistics", &json!({"method":"sample","values":[1]})).is_err());
    assert!(
        call(
            "calculate",
            &json!({"op":"multiply","left":1e308,"right":10})
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn offsets_cross_midnight_and_preserve_negative_fractions() -> Result<()> {
    let start = "2024-03-01T00:15:00.5+01:00";
    let end = "2024-02-29T23:15:00Z";
    let result = call("date-difference", &json!({"start":start,"end":end}))?;
    assert_eq!(result, json!({"seconds":0,"nanoseconds":-500_000_000}));
    let utc = call("date-format", &json!({"value":start}))?;
    assert_eq!(
        utc.get("timestamp"),
        Some(&json!("2024-02-29T23:15:00.500Z"))
    );
    Ok(())
}

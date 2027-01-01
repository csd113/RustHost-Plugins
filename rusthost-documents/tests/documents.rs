//! Synthetic documents only. The PDF files are made by the plugin itself or
//! written out here.

mod support;

use std::{fmt::Write as _, io::Cursor};

use rusthost_plugin::protocol::code;
use serde_json::{Value, json};

use support::{Test, convert, run};

#[test]
fn markdown_keeps_formatting_and_nothing_active() -> Test {
    let source = "\
# Tea & *time*

- one
- [safe](https://example.org/a?b=1&c=2) ~~old~~

| a | b |
|--:|---|
| 1 | <b>2</b> |

> quote

```html
<script>alert(1)</script>
```

<img src=x onerror=alert(1)>

![logo](https://example.org/t.png) <https://example.org>
[a](javascript:alert(1)) [b](data:text/html,x) [c](/admin) [d](//example.org)
[e](https://bank.example@evil.example/) [f](JaVaScRiPt:alert(1))
";
    let answer = convert("markdown", source.as_bytes(), json!({}))?;
    let expected = "\
<h1>Tea &amp; <em>time</em></h1>
<ul>
<li>one</li>
<li><a href=\"https://example.org/a?b=1&amp;c=2\">safe</a> <del>old</del></li>
</ul>
<table><thead><tr><th>a</th><th>b</th></tr></thead><tbody>
<tr><td>1</td><td>&lt;b&gt;2&lt;/b&gt;</td></tr>
</tbody></table>
<blockquote>
<p>quote</p>
</blockquote>
<pre><code class=\"language-html\">&lt;script&gt;alert(1)&lt;/script&gt;
</code></pre>
&lt;img src=x onerror=alert(1)&gt;
<p>[image omitted] logo <a href=\"https://example.org/\">https://example.org</a>
a b c d
e f</p>
";
    assert_eq!(std::str::from_utf8(answer.file()?)?, expected);
    Ok(())
}

#[test]
fn markdown_that_cannot_be_shown_is_refused() -> Test {
    let cells = format!(
        "{}\n{}\n{}",
        "|a".repeat(4000),
        "|-".repeat(4000),
        "|\n".repeat(4000)
    );
    for (source, code) in [
        (b"\xff\xfe".to_vec(), code::UNSUPPORTED_INPUT),
        (b" \n".to_vec(), code::UNSUPPORTED_INPUT),
        (vec![b'a'; 128 * 1024 + 1], code::LIMIT_EXCEEDED),
        (">".repeat(500).into_bytes(), code::LIMIT_EXCEEDED),
        ("&".repeat(125_000).into_bytes(), code::LIMIT_EXCEEDED),
        (cells.into_bytes(), code::LIMIT_EXCEEDED),
    ] {
        convert("markdown", &source, json!({}))?.refused(code);
    }
    Ok(())
}

fn report(rows: usize) -> Value {
    let rows: Vec<_> = (1..=rows)
        .map(|n| json!([format!("Row {n}"), "Žluťoučký кůň"]))
        .collect();
    json!({
        "title": "Quarterly report",
        "blocks": [
            { "kind": "heading", "text": "Summary", "level": 2 },
            { "kind": "paragraph", "text": "Synthetic numbers for a test. ".repeat(12) },
            { "kind": "list", "ordered": true, "items": ["First point", "Second point \u{5d0}"] },
            { "kind": "table", "header": ["Name", "Value"], "rows": rows },
            { "kind": "code", "text": "let answer = 42;" },
            { "kind": "page-break" },
            { "kind": "paragraph", "text": "The end" }
        ]
    })
}

#[test]
fn a_created_pdf_can_be_read_and_drawn() -> Test {
    let made = run("create-pdf", None, report(60), &json!({}), None)?;
    let pdf = made.file()?;
    let result = made.result()?;
    assert_eq!(result.get("replaced_characters"), Some(&json!(1)));
    let pages = result.get("pages").and_then(Value::as_u64).ok_or("pages")?;
    assert!(pages >= 3);

    let read = convert("extract-text", pdf, json!({}))?;
    let text = std::str::from_utf8(read.file()?)?;
    let mut rest = text;
    for part in [
        "Quarterly report\n",
        "Summary\n",
        "Synthetic numbers for a test. Synthetic numbers",
        "1. First point\n2. Second point",
        "Name Value\n",
        "Row 1 Žluťoučký кůň\n",
        "Row 60 Žluťoučký кůň\n",
        "let answer = 42;",
        "\u{c}The end",
    ] {
        let (_, after) = rest
            .split_once(part)
            .ok_or_else(|| format!("{part:?} in {text}"))?;
        rest = after;
    }

    // The operator allows one page, so the job says where to go on.
    let some = run(
        "extract-text",
        Some(pdf),
        json!({ "first_page": 2 }),
        &json!({ "max_pages": 1 }),
        None,
    )?;
    assert_eq!(some.result()?.get("processed_pages"), Some(&json!(1)));
    assert_eq!(some.result()?.get("next_page"), Some(&json!(3)));
    convert("extract-text", pdf, json!({ "first_page": 99 }))?.refused(code::INVALID_ARGUMENTS);

    let converted = run(
        "pdf-to-markdown",
        Some(pdf),
        json!({}),
        &json!({ "max_pages": 1 }),
        None,
    )?;
    let markdown = std::str::from_utf8(converted.file()?)?;
    assert_eq!(converted.result()?.get("next_page"), Some(&json!(2)));
    assert_eq!(
        converted.result()?.get("bytes"),
        Some(&json!(markdown.len()))
    );
    assert!(
        markdown.starts_with("# Quarterly report\n\n## Summary\n\n"),
        "{markdown}"
    );
    assert!(markdown.contains(&"Synthetic numbers for a test. ".repeat(11)));
    assert!(markdown.contains("\n\n1. First point\n2. Second point"));
    assert!(markdown.contains("\n\n| Name | Value |\n| --- | --- |\n| Row 1 | Žluťoučký кůň |"));
    assert!(!markdown.contains("The end"));
    // A smaller page number must not turn the only sentence into a heading.
    let last = convert("pdf-to-markdown", pdf, json!({ "first_page": pages }))?;
    assert!(last.file()?.starts_with(b"The end\n\n"));
    run(
        "pdf-to-markdown",
        Some(pdf),
        json!({}),
        &json!({ "max_markdown_bytes": 64 }),
        None,
    )?
    .refused(code::LIMIT_EXCEEDED);

    let drawn = convert(
        "preview",
        pdf,
        json!({ "page_count": 2, "max_width": 300, "max_height": 300 }),
    )?;
    assert_eq!(drawn.files.len(), 2);
    let mut picture = png::Decoder::new(Cursor::new(drawn.file()?)).read_info()?;
    let mut pixels = vec![0; picture.output_buffer_size().ok_or("size")?];
    picture.next_frame(&mut pixels)?;
    assert_eq!(picture.info().size(), (212, 300));
    assert!(pixels.contains(&255) && pixels.iter().any(|value| *value < 64));
    Ok(())
}

/// A page whose content is compressed zeros, a thousand times larger unpacked.
fn bomb() -> Test<Vec<u8>> {
    let mut packer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::copy(
        &mut std::io::Read::take(std::io::repeat(b' '), 300 << 20),
        &mut packer,
    )?;
    let content = packer.finish()?;
    let mut pdf = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n\
        2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n\
        3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R>>endobj\n"
        .to_vec();
    let mut head = String::new();
    writeln!(
        head,
        "4 0 obj<</Filter/FlateDecode/Length {}>>stream",
        content.len()
    )?;
    pdf.extend(head.into_bytes());
    pdf.extend(content);
    pdf.extend(b"\nendstream endobj\ntrailer<</Root 1 0 R>>\n%%EOF");
    Ok(pdf)
}

#[test]
fn hostile_and_unwanted_work_ends_only_its_job() -> Test {
    let small = json!({ "max_memory_bytes": 128 << 20 });
    run("preview", Some(&bomb()?), json!({}), &small, None)?.refused(code::LIMIT_EXCEEDED);
    convert("extract-text", b"%PDF-1.7 broken", json!({}))?.refused(code::UNSUPPORTED_INPUT);

    let made = run("create-pdf", None, report(900), &json!({}), None)?;
    let args = json!({ "page_count": 20, "max_width": 4096, "max_height": 4096 });
    run(
        "preview",
        Some(made.file()?),
        args,
        &json!({}),
        Some("drawing"),
    )?
    .refused(code::CANCELLED);
    let few = json!({ "max_pages": 2 });
    run("create-pdf", None, report(900), &few, None)?.refused(code::LIMIT_EXCEEDED);
    Ok(())
}

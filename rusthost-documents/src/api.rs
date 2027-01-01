//! Arguments, results and settings. `RustHost` has checked the arguments
//! against the schemas, which also bound every number.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Settings {
    #[serde(rename = "max_input_bytes")]
    pub input_bytes: u64,
    #[serde(rename = "max_output_bytes")]
    pub output_bytes: u64,
    #[serde(rename = "max_memory_bytes")]
    pub memory_bytes: u64,
    #[serde(rename = "max_pages")]
    pub pages: usize,
    #[serde(rename = "max_markdown_bytes")]
    pub markdown_bytes: u64,
    #[serde(rename = "max_html_bytes")]
    pub html_bytes: usize,
}

#[derive(Serialize)]
pub struct Rendered {
    pub bytes: usize,
}

/// Which pages of a PDF to use.
#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Range {
    #[serde(default = "one")]
    pub first_page: usize,
    pub page_count: Option<usize>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    #[serde(default = "one")]
    pub first_page: usize,
    #[serde(default = "one")]
    pub page_count: usize,
    #[serde(default = "side")]
    pub max_width: u16,
    #[serde(default = "side")]
    pub max_height: u16,
}

const fn one() -> usize {
    1
}

const fn side() -> u16 {
    1024
}

/// What was done. `next_page` is set if pages of the request are left.
#[derive(Serialize)]
pub struct Pages {
    #[serde(rename = "pages")]
    pub total: usize,
    #[serde(rename = "first_page")]
    pub first: usize,
    #[serde(rename = "processed_pages")]
    pub processed: usize,
    #[serde(rename = "next_page", skip_serializing_if = "Option::is_none")]
    pub next: Option<usize>,
}

#[derive(Serialize)]
pub struct Previewed {
    #[serde(flatten)]
    pub range: Pages,
    pub images: Vec<Size>,
    /// Some fonts or images could not be drawn.
    pub incomplete: bool,
}

#[derive(Serialize)]
pub struct Size {
    pub width: u16,
    pub height: u16,
}

#[derive(Serialize)]
pub struct Extracted {
    #[serde(flatten)]
    pub range: Pages,
    pub characters: usize,
    pub empty_pages: Vec<usize>,
}

#[derive(Serialize)]
pub struct Converted {
    #[serde(flatten)]
    pub range: Pages,
    pub bytes: usize,
    pub empty_pages: Vec<usize>,
    pub image_pages: Vec<usize>,
    pub uncertain_pages: Vec<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compose {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub page_size: PageSize,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PageSize {
    #[default]
    A4,
    Letter,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Block {
    Heading {
        text: String,
        #[serde(default = "first")]
        level: u8,
    },
    Paragraph {
        text: String,
    },
    List {
        items: Vec<String>,
        #[serde(default)]
        ordered: bool,
    },
    Table {
        #[serde(default)]
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Code {
        text: String,
    },
    Rule,
    PageBreak,
}

const fn first() -> u8 {
    1
}

#[derive(Serialize)]
pub struct Composed {
    pub pages: usize,
    pub bytes: usize,
    pub replaced_characters: usize,
}

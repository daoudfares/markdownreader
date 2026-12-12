//! Markdown to HTML conversion and document type detection.

use std::collections::HashMap;
use std::path::Path;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd, html};

/// The kinds of document the reader can display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Markdown,
    Mermaid,
    D2,
}

impl Kind {
    /// Detects the document kind from the file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" | "mdown" | "mkd" => Some(Self::Markdown),
            "mmd" | "mermaid" => Some(Self::Mermaid),
            "d2" => Some(Self::D2),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Mermaid => "mermaid",
            Self::D2 => "d2",
        }
    }
}

/// Converts Markdown to HTML.
///
/// Headings get GitHub-style `id` attributes so that in-document links work.
/// Fenced code blocks tagged `mermaid` or `d2` become
/// `<pre class="diagram-src" data-kind="...">` placeholders that the frontend
/// replaces with the rendered diagram.
pub fn markdown_to_html(source: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;

    let mut events: Vec<Event> = Parser::new_ext(source, options).collect();
    add_heading_ids(&mut events);

    let mut output = String::with_capacity(source.len() * 2);
    html::push_html(&mut output, DiagramBlocks::new(events.into_iter()));
    output
}

/// Gives every heading without an explicit id a unique slug built from its text.
fn add_heading_ids(events: &mut [Event]) {
    let mut used: HashMap<String, usize> = HashMap::new();
    for start in 0..events.len() {
        if !matches!(events[start], Event::Start(Tag::Heading { id: None, .. })) {
            continue;
        }
        let mut text = String::new();
        for event in &events[start + 1..] {
            match event {
                Event::End(TagEnd::Heading(_)) => break,
                Event::Text(part) | Event::Code(part) => text.push_str(part),
                _ => {}
            }
        }
        let slug = unique_slug(&text, &mut used);
        if let Event::Start(Tag::Heading { id, .. }) = &mut events[start] {
            *id = Some(slug.into());
        }
    }
}

/// Builds a GitHub-style anchor: lowercase, punctuation removed, spaces as hyphens.
fn slugify(text: &str) -> String {
    text.trim()
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                Some(c.to_lowercase().next().unwrap_or(c))
            } else if c.is_whitespace() {
                Some('-')
            } else {
                None
            }
        })
        .collect()
}

fn unique_slug(text: &str, used: &mut HashMap<String, usize>) -> String {
    let base = slugify(text);
    let count = used.entry(base.clone()).or_insert(0);
    let slug = if *count == 0 {
        base
    } else {
        format!("{base}-{count}")
    };
    *count += 1;
    slug
}

/// Returns the diagram language of a fenced code block info string, if any.
fn diagram_kind(info: &str) -> Option<&'static str> {
    match info.split_whitespace().next()?.to_ascii_lowercase().as_str() {
        "mermaid" => Some("mermaid"),
        "d2" => Some("d2"),
        _ => None,
    }
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(c),
        }
    }
    escaped
}

/// Event adapter that replaces diagram code blocks with placeholders.
struct DiagramBlocks<'a, I: Iterator<Item = Event<'a>>> {
    inner: I,
}

impl<'a, I: Iterator<Item = Event<'a>>> DiagramBlocks<'a, I> {
    fn new(inner: I) -> Self {
        Self { inner }
    }
}

impl<'a, I: Iterator<Item = Event<'a>>> Iterator for DiagramBlocks<'a, I> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let event = self.inner.next()?;
        let kind = match &event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => diagram_kind(info),
            _ => None,
        };
        let Some(kind) = kind else {
            return Some(event);
        };

        let mut source = String::new();
        for inner in self.inner.by_ref() {
            match inner {
                Event::End(TagEnd::CodeBlock) => break,
                Event::Text(part) => source.push_str(&part),
                _ => {}
            }
        }
        let placeholder = format!(
            "<pre class=\"diagram-src\" data-kind=\"{kind}\">{}</pre>\n",
            escape_html(&source)
        );
        Some(Event::Html(placeholder.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_kind_from_extension() {
        assert_eq!(Kind::from_path(Path::new("a/README.MD")), Some(Kind::Markdown));
        assert_eq!(Kind::from_path(Path::new("flow.mmd")), Some(Kind::Mermaid));
        assert_eq!(Kind::from_path(Path::new("infra.d2")), Some(Kind::D2));
        assert_eq!(Kind::from_path(Path::new("notes.txt")), None);
        assert_eq!(Kind::from_path(Path::new("noext")), None);
    }

    #[test]
    fn headings_get_unique_slugs() {
        // Same anchors as GitHub, so links written for GitHub keep working.
        let html = markdown_to_html("# Mode nuit\n\n## Mode nuit\n\n## `code` & co\n\n## Prêt ?\n");
        assert!(html.contains("<h1 id=\"mode-nuit\">"), "{html}");
        assert!(html.contains("<h2 id=\"mode-nuit-1\">"), "{html}");
        assert!(html.contains("<h2 id=\"code--co\">"), "{html}");
        assert!(html.contains("<h2 id=\"prêt-\">"), "{html}");
    }

    #[test]
    fn diagram_blocks_become_placeholders() {
        let html = markdown_to_html("```mermaid\ngraph TD\n  A-->B\n```\n\n```d2\nx -> y: \"<b>\"\n```\n");
        assert!(
            html.contains("<pre class=\"diagram-src\" data-kind=\"mermaid\">graph TD\n  A--&gt;B\n</pre>"),
            "{html}"
        );
        assert!(
            html.contains("<pre class=\"diagram-src\" data-kind=\"d2\">x -&gt; y: &quot;&lt;b&gt;&quot;\n</pre>"),
            "{html}"
        );
    }

    #[test]
    fn regular_code_blocks_are_untouched() {
        let html = markdown_to_html("```rust\nfn main() {}\n```\n");
        assert!(html.contains("<pre><code class=\"language-rust\">fn main() {}\n</code></pre>"), "{html}");
    }

    #[test]
    fn front_matter_is_hidden_and_tables_render() {
        let html = markdown_to_html("---\ntitle: x\n---\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
        assert!(!html.contains("title: x"), "{html}");
        assert!(html.contains("<table>"), "{html}");
    }
}

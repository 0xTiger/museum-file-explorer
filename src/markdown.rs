//! Markdown for the preview panel: turns the source text into a flat list of
//! blocks that the HUD lays out. Only the built-in monospace font is
//! available, so bold, italics and the like are told apart by colour.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// How a run of inline text should look.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub strong: bool,
    pub emphasis: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    /// Raw HTML, image descriptions and similar that are shown but not rendered.
    pub dim: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// Level 1 to 6.
    Heading(u8, Vec<Span>),
    Paragraph(Vec<Span>),
    Code(String),
    Rule,
    /// The header row, then the rest, with every cell padded to its column.
    Table(String, String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub content: Content,
    /// How many lists this is nested in.
    pub indent: u8,
    /// How many block quotes this is nested in.
    pub quote: u8,
    /// The bullet or number, on the first block of a list item.
    pub marker: Option<String>,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    style: Style,
    /// Open inline tags, counted because they nest.
    strong: u32,
    emphasis: u32,
    strike: u32,
    link: u32,
    image: u32,
    /// The next number of each open list, or `None` for a bullet list.
    lists: Vec<Option<u64>>,
    quote: u8,
    marker: Option<String>,
    code: Option<String>,
    html: Option<String>,
    table: Option<Vec<Vec<String>>>,
}

impl Builder {
    fn emit(&mut self, content: Content) {
        self.blocks.push(Block {
            content,
            indent: self.lists.len().min(u8::MAX as usize) as u8,
            quote: self.quote,
            marker: self.marker.take(),
        });
    }

    /// Ends the paragraph being collected, if any. Items of a tight list
    /// have their text directly inside, without a paragraph around it.
    fn flush(&mut self) {
        let spans = trim(std::mem::take(&mut self.spans));
        if !spans.is_empty() {
            self.emit(Content::Paragraph(spans));
        }
    }

    fn current_style(&self) -> Style {
        Style {
            strong: self.strong > 0,
            emphasis: self.emphasis > 0,
            strike: self.strike > 0,
            link: self.link > 0,
            dim: self.image > 0,
            ..self.style
        }
    }

    fn text(&mut self, text: &str, style: Style) {
        if let Some(code) = &mut self.code {
            code.push_str(text);
        } else if let Some(cell) = self.table.as_mut().and_then(|t| t.last_mut()?.last_mut()) {
            cell.push_str(text);
        } else if let Some(last) = self.spans.last_mut().filter(|s| s.style == style) {
            last.text.push_str(text);
        } else if !text.is_empty() {
            self.spans.push(Span { text: text.into(), style });
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph | Tag::Heading { .. } => self.flush(),
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_add(1);
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::HtmlBlock => {
                self.flush();
                self.html = Some(String::new());
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.", *n - 1)
                    }
                    // The built-in font has no bullet glyph.
                    _ => "-".into(),
                });
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(t) = &mut self.table {
                    t.push(Vec::new());
                }
            }
            Tag::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|t| t.last_mut()) {
                    row.push(String::new());
                }
            }
            Tag::Emphasis => self.emphasis += 1,
            Tag::Strong => self.strong += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Link { .. } => self.link += 1,
            Tag::Image { .. } => {
                self.image += 1;
                let style = self.current_style();
                self.text("[image: ", style);
            }
            _ => self.flush(),
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph | TagEnd::Item => self.flush(),
            TagEnd::Heading(level) => {
                let spans = trim(std::mem::take(&mut self.spans));
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
                self.emit(Content::Heading(level, spans));
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                if let Some(code) = self.code.take() {
                    self.emit(Content::Code(code.trim_end().into()));
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html.take() {
                    let html = html.trim();
                    // Comments are not meant to be seen.
                    if !html.is_empty() && !(html.starts_with("<!--") && html.ends_with("-->")) {
                        let style = Style { dim: true, ..default_style() };
                        self.emit(Content::Paragraph(vec![Span { text: html.into(), style }]));
                    }
                }
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Table => {
                if let Some(rows) = self.table.take() {
                    let (head, body) = table_text(&rows);
                    self.emit(Content::Table(head, body));
                }
            }
            TagEnd::Emphasis => self.emphasis = self.emphasis.saturating_sub(1),
            TagEnd::Strong => self.strong = self.strong.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Link => self.link = self.link.saturating_sub(1),
            TagEnd::Image => {
                let style = self.current_style();
                self.text("]", style);
                self.image = self.image.saturating_sub(1);
            }
            _ => self.flush(),
        }
    }
}

fn default_style() -> Style {
    Style::default()
}

/// Drops the white space around a block's text.
fn trim(mut spans: Vec<Span>) -> Vec<Span> {
    if let Some(first) = spans.first_mut() {
        first.text = first.text.trim_start().into();
    }
    if let Some(last) = spans.last_mut() {
        last.text = last.text.trim_end().into();
    }
    spans.retain(|s| !s.text.is_empty());
    spans
}

/// Lines a table up in columns, which works because the font is monospace.
fn table_text(rows: &[Vec<String>]) -> (String, String) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|c| {
            rows.iter()
                .filter_map(|r| r.get(c))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |row: &Vec<String>| {
        let cells: Vec<String> = widths
            .iter()
            .enumerate()
            .map(|(c, w)| format!("{:<w$}", row.get(c).map_or("", |s| s.trim()), w = *w))
            .collect();
        cells.join("  ").trim_end().to_string()
    };
    let head = rows.first().map(line).unwrap_or_default();
    let rule: Vec<String> = widths.iter().map(|w| "-".repeat(*w)).collect();
    let mut body = vec![rule.join("  ")];
    body.extend(rows.iter().skip(1).map(line));
    (head, body.join("\n"))
}

/// Parses markdown source into the blocks to show, in order.
pub fn parse(source: &str) -> Vec<Block> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Start(tag) => b.start(tag),
            Event::End(tag) => b.end(tag),
            Event::Text(text) => {
                let style = b.current_style();
                b.text(&text, style);
            }
            Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                let style = Style { code: true, ..b.current_style() };
                b.text(&text, style);
            }
            Event::Html(text) => match &mut b.html {
                Some(html) => html.push_str(&text),
                None => b.text(&text, Style { dim: true, ..default_style() }),
            },
            Event::InlineHtml(text) => {
                // `<br>` is common enough to honour; other tags are shown as they are.
                let tag = text.to_ascii_lowercase().replace([' ', '/'], "");
                let style = b.current_style();
                if tag == "<br>" {
                    b.text("\n", style);
                } else {
                    b.text(&text, Style { dim: true, ..style });
                }
            }
            Event::FootnoteReference(text) => {
                let style = b.current_style();
                b.text(&format!("[{text}]"), style);
            }
            Event::SoftBreak => {
                let style = b.current_style();
                b.text(" ", style);
            }
            Event::HardBreak => {
                let style = b.current_style();
                b.text("\n", style);
            }
            Event::Rule => {
                b.flush();
                b.emit(Content::Rule);
            }
            Event::TaskListMarker(done) => {
                let style = Style { code: true, ..b.current_style() };
                b.text(if done { "[x] " } else { "[ ] " }, style);
            }
        }
    }
    b.flush();
    b.blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> Span {
        Span { text: text.into(), style: Style::default() }
    }

    #[test]
    fn headings_and_paragraphs() {
        let blocks = parse("# Title\n\nSome *words*\nhere.\n");
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].content, Content::Heading(1, vec![plain("Title")]));
        assert_eq!(
            blocks[1].content,
            Content::Paragraph(vec![
                plain("Some "),
                Span { text: "words".into(), style: Style { emphasis: true, ..Style::default() } },
                plain(" here."),
            ])
        );
    }

    #[test]
    fn nested_lists_keep_markers_and_depth() {
        let blocks = parse("1. one\n2. two\n   - inner\n\n- [x] done\n");
        let seen: Vec<(Option<&str>, u8)> =
            blocks.iter().map(|b| (b.marker.as_deref(), b.indent)).collect();
        assert_eq!(
            seen,
            [(Some("1."), 1), (Some("2."), 1), (Some("-"), 2), (Some("-"), 1)]
        );
        let Content::Paragraph(spans) = &blocks[3].content else {
            panic!("not a paragraph");
        };
        assert_eq!(spans[0].text, "[x] ");
        assert_eq!(spans[1].text, "done");
    }

    #[test]
    fn code_quotes_rules_and_tables() {
        let blocks = parse("```sh\nls -l\n```\n\n> quoted\n\n---\n\n| a | bb |\n|---|----|\n| ccc | d |\n");
        assert_eq!(blocks[0].content, Content::Code("ls -l".into()));
        assert_eq!(blocks[1].quote, 1);
        assert_eq!(blocks[2].content, Content::Rule);
        assert_eq!(
            blocks[3].content,
            Content::Table("a    bb".into(), "---  --\nccc  d".into())
        );
    }

    #[test]
    fn html_comments_are_hidden_and_images_described() {
        let blocks = parse("<!-- note -->\n\n![a cat](cat.png)\n");
        assert_eq!(blocks.len(), 1);
        let Content::Paragraph(spans) = &blocks[0].content else {
            panic!("not a paragraph");
        };
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].text, "[image: a cat]");
        assert!(spans[0].style.dim);
    }
}

use pulldown_cmark::{Event, Options, Parser, Tag};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
    pub(crate) paragraph: ParagraphStyle,
    pub(crate) size: Option<u16>,
    pub(crate) font: Option<String>,
    colour: Option<String>,
    inline: Vec<InlineStyle>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParagraphStyle {
    pub align: &'static str,
    pub size: u16,
    pub font: String,
}

const PARAGRAPH_PREFIX: &str = "<span data-wa-paragraph=\"";
const PARAGRAPH_CLOSE: &str = "</span>";
const INLINE_PREFIX: &str = "<font data-wa-style=\"";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InlineStyle {
    Bold(bool),
    Italic(bool),
    Underline(bool),
    Strike(bool),
    Colour(Option<String>),
    Size(u16),
    Font(String),
}

impl InlineStyle {
    pub(crate) fn from_action(
        action: &str,
        is_set: impl Fn(fn(&Style) -> bool) -> bool,
    ) -> Option<Self> {
        Some(match action {
            "bold" => Self::Bold(!is_set(|style| style.bold)),
            "italic" => Self::Italic(!is_set(|style| style.italic)),
            "underline" => Self::Underline(!is_set(|style| style.underline)),
            "strike" => Self::Strike(!is_set(|style| style.strike)),
            "colour:default" => Self::Colour(None),
            _ => match action.split_once(':')? {
                ("size", size) => Self::Size(font_size(size)?),
                ("font", font)
                    if font.chars().count() <= 100 && !font.chars().any(char::is_control) =>
                {
                    Self::Font(font.into())
                }
                ("colour", colour) if crate::settings::valid_colour(colour) => {
                    Self::Colour(Some(colour.into()))
                }
                _ => return None,
            },
        })
    }

    pub(crate) fn differs_from(&self, style: &Style) -> bool {
        match self {
            Self::Bold(on) => *on != style.bold,
            Self::Italic(on) => *on != style.italic,
            Self::Underline(on) => *on != style.underline,
            Self::Strike(on) => *on != style.strike,
            Self::Colour(colour) => colour != &style.colour,
            Self::Size(points) => *points != style.size.unwrap_or(style.paragraph.size),
            Self::Font(family) => family != style.font.as_ref().unwrap_or(&style.paragraph.font),
        }
    }

    fn read(value: &str) -> Option<Self> {
        let mut fields = url::form_urlencoded::parse(value.as_bytes());
        let (key, value) = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        let flag = || match value.as_ref() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        Some(match key.as_ref() {
            "b" => Self::Bold(flag()?),
            "i" => Self::Italic(flag()?),
            "u" => Self::Underline(flag()?),
            "k" => Self::Strike(flag()?),
            "c" if value.is_empty() => Self::Colour(None),
            "c" if crate::settings::valid_colour(&value) => Self::Colour(Some(value.into())),
            "s" => Self::Size(font_size(&value)?),
            "f" if value.chars().count() <= 100 && !value.chars().any(char::is_control) => {
                Self::Font(value.into())
            }
            _ => return None,
        })
    }

    pub(crate) fn opening(&self) -> String {
        let flag = |on| if on { "1" } else { "0" };
        let size;
        let (key, value) = match self {
            Self::Bold(on) => ("b", flag(*on)),
            Self::Italic(on) => ("i", flag(*on)),
            Self::Underline(on) => ("u", flag(*on)),
            Self::Strike(on) => ("k", flag(*on)),
            Self::Colour(value) => ("c", value.as_deref().unwrap_or("")),
            Self::Size(points) => {
                size = points.to_string();
                ("s", size.as_str())
            }
            Self::Font(family) => ("f", family.as_str()),
        };
        let value = url::form_urlencoded::Serializer::new(String::new())
            .append_pair(key, value)
            .finish();
        format!("{INLINE_PREFIX}{value}\">")
    }

    pub(crate) fn apply(&self, style: &mut Style) {
        match self {
            Self::Bold(on) => style.bold = *on,
            Self::Italic(on) => style.italic = *on,
            Self::Underline(on) => style.underline = *on,
            Self::Strike(on) => style.strike = *on,
            Self::Colour(colour) => style.colour.clone_from(colour),
            Self::Size(size) => style.size = Some(*size),
            Self::Font(font) => style.font = Some(font.clone()),
        }
    }
}

impl ParagraphStyle {
    fn read(value: &str) -> Option<Self> {
        let (align, rest) = value.split_once(';')?;
        let (size, font) = rest.split_once(';')?;
        Some(Self {
            align: alignment(align)?,
            size: font_size(size)?,
            font: url::form_urlencoded::parse(font.as_bytes())
                .next()?
                .1
                .into_owned(),
        })
    }

    pub fn from_prefix(text: &str) -> Option<(Self, usize)> {
        let tail = text.strip_prefix(PARAGRAPH_PREFIX)?;
        let (value, rest) = tail.split_once("\">")?;
        if !rest.starts_with(PARAGRAPH_CLOSE) {
            return None;
        }
        let style = Self::read(value)?;
        Some((
            style,
            PARAGRAPH_PREFIX.len() + value.len() + 2 + PARAGRAPH_CLOSE.len(),
        ))
    }

    pub fn marker(&self) -> String {
        if self == &Self::default() {
            return String::new();
        }
        let font = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("f", &self.font)
            .finish();
        format!(
            "{PARAGRAPH_PREFIX}{};{};{font}\">{PARAGRAPH_CLOSE}",
            self.align, self.size
        )
    }
}

pub fn alignment(value: &str) -> Option<&'static str> {
    match value {
        "" => Some(""),
        "left" => Some("left"),
        "center" => Some("center"),
        "right" => Some("right"),
        "justify" => Some("justify"),
        _ => None,
    }
}

pub fn font_size(value: &str) -> Option<u16> {
    value
        .parse()
        .ok()
        .filter(|size| *size == 0 || (8..=96).contains(size))
}

pub fn font_colour(tag: &str) -> Option<&str> {
    let value = tag.strip_prefix("<font color=\"")?.strip_suffix("\">")?;
    crate::settings::valid_colour(value).then_some(value)
}

impl Style {
    pub fn colour(&self) -> Option<&str> {
        self.colour.as_deref()
    }

    pub(crate) fn resolved(&self) -> Self {
        let mut result = Self {
            inline: Vec::new(),
            ..self.clone()
        };
        for change in &self.inline {
            change.apply(&mut result);
        }
        result
    }

    pub(crate) fn start(&mut self, tag: &Tag<'_>) {
        match tag {
            Tag::Strong => self.bold = true,
            Tag::Emphasis => self.italic = true,
            Tag::Strikethrough => self.strike = true,
            Tag::Link { dest_url, .. } => self.link = safe_link(dest_url),
            _ => (),
        }
    }

    pub(crate) fn service_tag(&mut self, tag: &str) -> bool {
        match tag {
            "<u>" => self.underline = true,
            "</u>" => self.underline = false,
            "</span>" => {}
            "</font>" => {
                self.inline.pop();
            }
            _ if tag.starts_with(PARAGRAPH_PREFIX) => {
                let Some(style) = tag
                    .strip_prefix(PARAGRAPH_PREFIX)
                    .and_then(|value| value.strip_suffix("\">"))
                    .and_then(ParagraphStyle::read)
                else {
                    return false;
                };
                self.paragraph = style;
            }
            _ => {
                let Some(style) = tag
                    .strip_prefix(INLINE_PREFIX)
                    .and_then(|value| value.strip_suffix("\">"))
                    .and_then(InlineStyle::read)
                    .or_else(|| {
                        font_colour(tag).map(|colour| InlineStyle::Colour(Some(colour.into())))
                    })
                else {
                    return false;
                };
                self.inline.push(style);
            }
        }
        true
    }
}

#[derive(Clone, Debug)]
pub struct Run {
    pub text: String,
    pub style: Style,
}
pub type Cell = Vec<Run>;
pub type Row = Vec<Cell>;

#[derive(Debug)]
pub enum Block {
    Paragraph(Vec<Run>),
    Heading(u8, Vec<Run>),
    Quote(Vec<Block>),
    List {
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Table {
        head: Row,
        rows: Vec<Row>,
    },
    Code(String),
    Rule,
}

enum Node<'a> {
    Container(Tag<'a>, Vec<Node<'a>>),
    Leaf(Event<'a>),
}

pub fn parse(markdown: &str) -> Vec<Block> {
    let mut root = Vec::new();
    let mut stack: Vec<(Tag<'_>, Vec<Node<'_>>)> = Vec::new();
    for event in parser(markdown) {
        let node = match event {
            Event::Start(tag) => {
                if stack.len() >= 64 {
                    return vec![Block::Paragraph(vec![Run {
                        text: markdown.into(),
                        style: Style::default(),
                    }])];
                }
                stack.push((tag, Vec::new()));
                continue;
            }
            Event::End(_) => {
                let Some((tag, children)) = stack.pop() else {
                    continue;
                };
                Node::Container(tag, children)
            }
            leaf => Node::Leaf(leaf),
        };
        stack
            .last_mut()
            .map_or(&mut root, |(_, children)| children)
            .push(node);
    }
    blocks(&root)
}

pub fn parser(markdown: &str) -> Parser<'_> {
    Parser::new_ext(
        markdown,
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS,
    )
}

pub fn paragraph_style(runs: &[Run]) -> Option<&ParagraphStyle> {
    runs.first()
        .map(|run| &run.style.paragraph)
        .filter(|style| **style != ParagraphStyle::default())
}

fn blocks(nodes: &[Node<'_>]) -> Vec<Block> {
    let mut result = Vec::new();
    let mut pending = Vec::new();
    let mut inline_style = Style::default();
    for node in nodes {
        let block = match node {
            Node::Container(Tag::Paragraph, children) => Block::Paragraph(runs(children)),
            Node::Container(Tag::Heading { level, .. }, children) => {
                Block::Heading(*level as u8, runs(children))
            }
            Node::Container(Tag::BlockQuote(_), children) => Block::Quote(blocks(children)),
            Node::Container(Tag::CodeBlock(_), children) => Block::Code(run_text(&runs(children))),
            Node::Container(Tag::List(start), children) => Block::List {
                start: *start,
                items: children
                    .iter()
                    .filter_map(|child| match child {
                        Node::Container(Tag::Item, children) => Some(blocks(children)),
                        _ => None,
                    })
                    .collect(),
            },
            Node::Container(Tag::Table(_), children) => {
                let mut head = Vec::new();
                let mut rows = Vec::new();
                for child in children {
                    match child {
                        Node::Container(Tag::TableHead, cells) => head = table_row(cells),
                        Node::Container(Tag::TableRow, cells) => rows.push(table_row(cells)),
                        _ => (),
                    }
                }
                Block::Table { head, rows }
            }
            Node::Leaf(Event::Rule) => Block::Rule,
            node => {
                append_runs(node, &mut inline_style, &mut pending);
                continue;
            }
        };
        if !pending.is_empty() {
            result.push(Block::Paragraph(std::mem::take(&mut pending)));
        }
        result.push(block);
    }
    if !pending.is_empty() {
        result.push(Block::Paragraph(pending));
    }
    result
}

fn table_row(nodes: &[Node<'_>]) -> Row {
    nodes
        .iter()
        .filter_map(|node| match node {
            Node::Container(Tag::TableCell, content) => Some(runs(content)),
            _ => None,
        })
        .collect()
}

fn runs(nodes: &[Node<'_>]) -> Vec<Run> {
    let mut result = Vec::new();
    let mut style = Style::default();
    for node in nodes {
        append_runs(node, &mut style, &mut result);
    }
    result
}

fn append_runs(node: &Node<'_>, style: &mut Style, result: &mut Vec<Run>) {
    let (text, run_style) = match node {
        Node::Container(tag, children) => {
            let mut styled = style.clone();
            styled.start(tag);
            for child in children {
                append_runs(child, &mut styled, result);
            }
            return;
        }
        Node::Leaf(Event::InlineHtml(tag)) if style.service_tag(tag) => return,
        Node::Leaf(Event::Text(text) | Event::Html(text) | Event::InlineHtml(text)) => {
            (text.to_string(), style.resolved())
        }
        Node::Leaf(Event::Code(text)) => (
            text.to_string(),
            Style {
                code: true,
                ..style.resolved()
            },
        ),
        Node::Leaf(Event::SoftBreak | Event::HardBreak) => ("\n".into(), style.resolved()),
        Node::Leaf(Event::TaskListMarker(done)) => {
            ((if *done { "☑ " } else { "☐ " }).into(), style.resolved())
        }
        _ => return,
    };
    if !text.is_empty() {
        result.push(Run {
            text,
            style: run_style,
        });
    }
}

fn safe_link(text: &str) -> Option<String> {
    let url = url::Url::parse(text).ok()?;
    matches!(url.scheme(), "http" | "https" | "mailto").then(|| url.to_string())
}

pub fn run_text(runs: &[Run]) -> String {
    runs.iter().map(|run| run.text.as_str()).collect()
}

pub fn plain(markdown: &str) -> String {
    fn write(blocks: &[Block], out: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Paragraph(runs) | Block::Heading(_, runs) => out.push(run_text(runs)),
                Block::List { items, .. } => items.iter().for_each(|item| write(item, out)),
                Block::Quote(children) => write(children, out),
                Block::Code(text) => out.push(text.clone()),
                Block::Table { head, rows } => {
                    out.extend(std::iter::once(head).chain(rows).map(|row| {
                        row.iter()
                            .map(|cell| run_text(cell))
                            .collect::<Vec<_>>()
                            .join("\t")
                    }))
                }
                Block::Rule => (),
            }
        }
    }
    let mut text = Vec::new();
    write(&parse(markdown), &mut text);
    text.join("\n\n")
}

pub fn xml(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t'
            | '\n'
            | '\r'
            | '\u{20}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}' => out.push(ch),
            _ => (),
        }
    }
    out
}

pub fn preview(markdown: &str) -> Vec<crate::WritingPreview> {
    fn styled(runs: &[Run], bold: bool) -> String {
        runs.iter()
            .map(|run| {
                let mut text = xml(&run.text);
                if run.style.code {
                    text = format!("`{}`", text.replace('`', "\\`"));
                } else {
                    for mark in ['\\', '*', '_', '`', '~', '[', ']', '!', '#', '|'] {
                        text = text.replace(mark, &format!("\\{mark}"));
                    }
                }
                if run.style.underline || run.style.link.is_some() {
                    text = format!("<u>{text}</u>");
                }
                if run.style.italic {
                    text = format!("*{text}*");
                }
                if run.style.bold || bold {
                    text = format!("**{text}**");
                }
                if run.style.strike {
                    text = format!("~~{text}~~");
                }
                if let Some(colour) = run.style.colour() {
                    text = format!("<font color=\"{colour}\">{text}</font>");
                }
                text.replace('\n', "  \n")
            })
            .collect()
    }
    fn row(markdown: &str, raw: String, kind: i32, indent: i32) -> crate::WritingPreview {
        crate::WritingPreview {
            markup: slint::StyledText::from_markdown(markdown)
                .unwrap_or_else(|_| slint::StyledText::from_plain_text(&raw)),
            raw: raw.into(),
            marker: "".into(),
            kind,
            indent,
            ..Default::default()
        }
    }
    fn draw(blocks: &[Block], indent: i32, out: &mut Vec<crate::WritingPreview>) {
        for block in blocks {
            let mut line = match block {
                Block::Paragraph(runs) => row(&styled(runs, false), run_text(runs), 0, indent),
                Block::Heading(level, runs) => row(
                    &styled(runs, true),
                    run_text(runs),
                    i32::from(*level),
                    indent,
                ),
                Block::Code(text) => row("", text.clone(), 7, indent),
                Block::Rule => row("", String::new(), 8, indent),
                Block::Quote(blocks) => {
                    draw(blocks, indent + 1, out);
                    continue;
                }
                Block::List { items, start } => {
                    for (index, item) in items.iter().enumerate() {
                        let at = out.len();
                        draw(item, indent + 1, out);
                        if let Some(first) = out.get_mut(at) {
                            let marker = start.map_or("•".into(), |start| {
                                format!("{}.", start.saturating_add(index as u64))
                            });
                            first.marker = format!("{marker} ").into();
                        }
                    }
                    continue;
                }
                Block::Table { head, rows } => {
                    for cells in std::iter::once(head).chain(rows) {
                        let line = cells
                            .iter()
                            .map(|cell| styled(cell, false))
                            .collect::<Vec<_>>()
                            .join("  │  ");
                        let raw = cells
                            .iter()
                            .map(|cell| run_text(cell))
                            .collect::<Vec<_>>()
                            .join("  │  ");
                        out.push(row(&line, raw, 0, indent));
                    }
                    continue;
                }
            };
            if let Block::Paragraph(runs) | Block::Heading(_, runs) = block {
                if let Some(style) = paragraph_style(runs) {
                    line.font = style.font.as_str().into();
                    line.size = i32::from(style.size);
                    line.alignment = match style.align {
                        "center" => 1,
                        "right" => 2,
                        _ => 0,
                    };
                }
            }
            out.push(line);
        }
    }
    let mut rows = Vec::new();
    draw(&parse(markdown), 0, &mut rows);
    rows
}

use crate::manuscript_format::{self as format, InlineStyle, Style};
use pulldown_cmark::{Event, Tag, TagEnd};
use std::ops::Range;

#[derive(Clone, Debug)]
pub(crate) struct Span {
    pub visible: Range<usize>,
    raw: Range<usize>,
    pub style: Style,
    pub heading: u8,
}

#[derive(Default)]
pub(crate) struct Projection {
    pub text: String,
    pub spans: Vec<Span>,
    source_len: usize,
}

pub(crate) fn edit_ranges(before: &str, after: &str, caret: i32) -> (Range<usize>, Range<usize>) {
    let caret = after.floor_char_boundary((caret.max(0) as usize).min(after.len()));
    let suffix = if before.ends_with(&after[caret..]) {
        after.len() - caret
    } else {
        before
            .bytes()
            .rev()
            .zip(after.bytes().rev())
            .take_while(|(a, b)| a == b)
            .count()
    };
    let before_end = before.ceil_char_boundary(before.len() - suffix);
    let after_end = after.ceil_char_boundary(after.len() - suffix);
    let start = before.floor_char_boundary(
        before[..before_end]
            .bytes()
            .zip(after[..after_end].bytes())
            .take_while(|(a, b)| a == b)
            .count(),
    );
    (start..before_end, start..after_end)
}

impl Projection {
    pub fn new(source: &str) -> Self {
        let mut projection = Self {
            source_len: source.len(),
            ..Self::default()
        };
        let mut source_end = 0;
        let mut heading = 0;
        let mut style = Style::default();
        let mut inline = Vec::new();
        let mut lists = Vec::new();
        let mut in_cell = false;
        for (event, range) in format::parser(source).into_offset_iter() {
            match event {
                Event::Start(Tag::Heading { level, .. }) => {
                    style = Style::default();
                    heading = level as u8;
                }
                Event::End(TagEnd::Heading(_)) => heading = 0,
                Event::Start(Tag::Paragraph | Tag::TableCell) => style = Style::default(),
                Event::Start(Tag::CodeBlock(_)) => {
                    style = Style::default();
                    style.code = true;
                }
                Event::End(TagEnd::CodeBlock) => style = Style::default(),
                Event::Start(Tag::List(start)) => lists.push(start),
                Event::End(TagEnd::List(_)) => {
                    lists.pop();
                }
                Event::Start(Tag::Item) => {
                    style = Style::default();
                    let item = &source[range.clone()];
                    let marker_len = item.find([' ', '\t']).unwrap_or(0);
                    if marker_len > 0 {
                        let prefix = range.start..range.start + marker_len + 1;
                        let marker = match lists.last_mut() {
                            Some(Some(number)) => {
                                let marker = format!("{number}. ");
                                *number = number.saturating_add(1);
                                marker
                            }
                            _ => "• ".into(),
                        };
                        projection.gap(source, source_end..prefix.start);
                        source_end = prefix.end;
                        projection.push(&marker, prefix, Style::default(), 0);
                    }
                }
                Event::Start(Tag::TableRow | Tag::TableHead) => in_cell = false,
                Event::End(TagEnd::TableCell) => in_cell = true,
                Event::Start(
                    ref tag @ (Tag::Strong | Tag::Emphasis | Tag::Strikethrough | Tag::Link { .. }),
                ) => {
                    inline.push(style.clone());
                    style.start(tag);
                }
                Event::End(
                    TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link,
                ) => {
                    if let Some(previous) = inline.pop() {
                        style = previous;
                    }
                }
                Event::InlineHtml(tag) if style.service_tag(&tag) => {
                    projection.gap(source, source_end..range.start);
                    source_end = range.end;
                }
                Event::Text(text)
                | Event::InlineHtml(text)
                | Event::Html(text)
                | Event::Code(text) => {
                    let mut style = style.resolved();
                    let supplied = &source[range.clone()];
                    let raw = if let Some(offset) = supplied.find(text.as_ref()) {
                        range.start + offset..range.start + offset + text.len()
                    } else {
                        range.clone()
                    };
                    projection.gap(source, source_end..range.start);
                    if in_cell {
                        let separator = source_end.min(range.start)..range.start;
                        if !separator.is_empty() {
                            projection.push(" │ ", separator, Style::default(), 0);
                        }
                        in_cell = false;
                    }
                    style.code |= supplied.starts_with('`') && raw != range;
                    projection.push(&text, raw, style, heading);
                    source_end = range.end;
                }
                Event::SoftBreak | Event::HardBreak => {
                    projection.gap(source, source_end..range.start);
                    projection.push("\n", range.clone(), Style::default(), 0);
                    source_end = range.end;
                }
                Event::Rule | Event::TaskListMarker(_) => {
                    projection.gap(source, source_end..range.start);
                    let marker = match event {
                        Event::Rule => "────────",
                        Event::TaskListMarker(true) => "☑",
                        _ => "☐",
                    };
                    projection.push(marker, range.clone(), Style::default(), 0);
                    source_end = range.end;
                }
                _ => {}
            }
        }
        projection.gap(source, source_end..source.len());
        projection
    }

    fn push(&mut self, text: &str, raw: Range<usize>, style: Style, heading: u8) {
        if !text.is_empty() {
            let start = self.text.len();
            self.text.push_str(text);
            self.spans.push(Span {
                visible: start..self.text.len(),
                raw,
                style,
                heading,
            });
        }
    }

    fn gap(&mut self, source: &str, raw: Range<usize>) {
        if raw.is_empty()
            || !source.is_char_boundary(raw.start)
            || !source.is_char_boundary(raw.end)
        {
            return;
        }
        let gap = &source[raw.clone()];
        if !gap.contains('\r') && gap.chars().all(char::is_whitespace) {
            self.push(gap, raw, Style::default(), 0);
        } else {
            for (offset, _) in gap.match_indices('\n') {
                let at = raw.start + offset;
                self.push("\n", at..at + 1, Style::default(), 0);
            }
        }
    }

    pub fn visual_offset(&self, raw: usize) -> usize {
        let index = self.spans.partition_point(|span| span.raw.end <= raw);
        self.spans.get(index).map_or(self.text.len(), |span| {
            if span.raw.len() == span.visible.len() && raw > span.raw.start {
                self.text
                    .floor_char_boundary(span.visible.start + raw - span.raw.start)
            } else {
                span.visible.start
            }
        })
    }

    pub fn raw_range(&self, range: Range<usize>) -> Range<usize> {
        if range.is_empty() {
            let index = self
                .spans
                .partition_point(|span| span.visible.end < range.start);
            let at = self
                .spans
                .get(index)
                .map_or(self.source_len, |span| span.raw_offset(range.start, true));
            return at..at;
        }
        let mut parts = self.parts(range);
        let Some((_, first)) = parts.next() else {
            return self.source_len..self.source_len;
        };
        first.start..parts.last().map_or(first.end, |(_, last)| last.end)
    }

    fn parts(&self, range: Range<usize>) -> impl DoubleEndedIterator<Item = (&Span, Range<usize>)> {
        let first = self
            .spans
            .partition_point(|span| span.visible.end <= range.start);
        let last = self
            .spans
            .partition_point(|span| span.visible.start < range.end);
        self.spans[first.min(last)..last].iter().map(move |span| {
            (
                span,
                span.raw_offset(range.start, false)..span.raw_offset(range.end, true),
            )
        })
    }

    pub fn replace(&self, source: &str, range: Range<usize>, value: &str) -> String {
        self.replace_ranges(source, &[range], value)
    }

    pub fn replace_ranges(&self, source: &str, ranges: &[Range<usize>], value: &str) -> String {
        let value = escape(value);
        if ranges == [0..self.text.len()] && !self.text.is_empty() {
            return value;
        }
        let mut result = source.to_owned();
        for range in ranges.iter().cloned().rev() {
            let parts = self
                .parts(range.clone())
                .map(|(_, raw)| raw)
                .collect::<Vec<_>>();
            let at = parts
                .first()
                .map_or_else(|| self.raw_range(range).start, |raw| raw.start);
            for raw in parts.into_iter().rev() {
                result.replace_range(raw, "");
            }
            result.insert_str(at, &value);
        }
        result
    }

    pub fn format(&self, source: &str, range: Range<usize>, action: &str) -> Option<String> {
        if range.is_empty() {
            return None;
        }
        let change = InlineStyle::from_action(action, |flag| self.has_mark(range.clone(), flag))?;
        Some(self.apply_styles(source, range, &[change]))
    }

    fn text_parts(
        &self,
        range: Range<usize>,
    ) -> impl DoubleEndedIterator<Item = (&Span, Range<usize>)> {
        self.parts(range).filter(|(span, _)| {
            !span.style.code
                && !self.text[span.visible.clone()]
                    .trim_matches('\n')
                    .is_empty()
        })
    }

    pub fn style_at(&self, position: usize) -> Style {
        let index = self
            .spans
            .partition_point(|span| span.visible.end < position);
        self.spans
            .get(index)
            .filter(|span| {
                !self.text[span.visible.clone()]
                    .trim_matches('\n')
                    .is_empty()
            })
            .map_or_else(Style::default, |span| span.style.clone())
    }

    pub fn has_mark(&self, range: Range<usize>, flag: fn(&Style) -> bool) -> bool {
        if range.is_empty() {
            return flag(&self.style_at(range.start));
        }
        let mut pieces = self.text_parts(range);
        pieces.next().is_some_and(|(span, _)| flag(&span.style))
            && pieces.all(|(span, _)| flag(&span.style))
    }

    pub fn apply_styles(
        &self,
        source: &str,
        range: Range<usize>,
        changes: &[InlineStyle],
    ) -> String {
        let openings: Vec<_> = changes.iter().map(InlineStyle::opening).collect();
        let mut result = source.to_owned();
        for (span, raw) in self.text_parts(range).rev() {
            let mut prefix = String::new();
            let mut count = 0;
            for (change, opening) in changes.iter().zip(&openings) {
                if change.differs_from(&span.style) {
                    prefix.push_str(opening);
                    count += 1;
                }
            }
            if count > 0 {
                result.insert_str(raw.end, &"</font>".repeat(count));
                result.insert_str(raw.start, &prefix);
            }
        }
        result
    }
}

impl Span {
    fn raw_offset(&self, offset: usize, end: bool) -> usize {
        if offset <= self.visible.start {
            return self.raw.start;
        }
        if offset >= self.visible.end {
            return self.raw.end;
        }
        if self.visible.len() == self.raw.len() {
            self.raw.start + offset - self.visible.start
        } else if end {
            self.raw.end
        } else {
            self.raw.start
        }
    }
}

fn escape(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars() {
        match ch {
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '&' => result.push_str("&amp;"),
            '\\' | '*' | '_' | '`' | '~' | '!' | '#' | '[' | ']' | '|' | '-' | '+' => {
                use std::fmt::Write as _;
                let _ = write!(result, "&#{};", ch as u32);
            }
            _ => result.push(ch),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_a_formatted_cyrillic_selection_without_touching_neighbors() {
        let body = "<span data-wa-paragraph=\"center;22;f=\"></span>До **слова** после.";
        let first = Projection::new(body);
        assert_eq!(first.text, "До слова после.");
        let at = first.text.find("лова").unwrap();
        let selected = at..at + "лова".len();
        let body = first.format(body, selected.clone(), "size:72").unwrap();
        let formatted = Projection::new(&body);
        assert_eq!(formatted.text, first.text);
        let changed = formatted
            .spans
            .iter()
            .find(|span| span.style.size == Some(72))
            .unwrap();
        assert_eq!(&formatted.text[changed.visible.clone()], "лова");
        assert!(changed.style.bold);
        assert_eq!(changed.style.paragraph.align, "center");
        let body = formatted.format(&body, selected.clone(), "bold").unwrap();
        let updated = Projection::new(&body);
        assert!(updated
            .spans
            .iter()
            .any(|span| span.style.bold && &updated.text[span.visible.clone()] == "с"));
        assert!(updated
            .spans
            .iter()
            .any(|span| !span.style.bold && &updated.text[span.visible.clone()] == "лова"));
        let replaced = updated.replace(&body, selected, "НЕ & <сюда>");
        assert_eq!(Projection::new(&replaced).text, "До сНЕ & <сюда> после.");
    }

    #[test]
    fn retains_lone_spaces_blank_lines_and_markdown_literals() {
        for sample in [" ", "\n\n", "слово\n\nword", "a & b < c # d * e", "-", "+"] {
            let source = Projection::new("").replace("", 0..0, sample);
            assert_eq!(Projection::new(&source).text, sample);
        }
    }

    #[test]
    fn uses_the_typing_position_inside_repeated_characters() {
        assert_eq!(edit_ranges("ааа", "аааа", 4), (2..2, 2..4));
        assert_eq!(edit_ranges("abc", "abXc", 2), (2..2, 2..3));
    }
}

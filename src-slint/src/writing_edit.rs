use std::{collections::VecDeque, ops::Range};

const HISTORY_BYTES: usize = 12 * 1024 * 1024;

#[derive(Clone)]
struct Change {
    at: usize,
    before: String,
    after: String,
}

#[derive(Default)]
pub struct History {
    undo: VecDeque<Change>,
    redo: Vec<Change>,
    bytes: usize,
}

impl History {
    pub fn record(&mut self, before: &str, after: &str) {
        if before == after {
            return;
        }
        let prefix = before
            .bytes()
            .zip(after.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let first = before.floor_char_boundary(prefix);
        let tail = before[first..]
            .bytes()
            .rev()
            .zip(after[first..].bytes().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let end_before = before.ceil_char_boundary(before.len() - tail);
        let end_after = after.ceil_char_boundary(after.len() - tail);
        let change = Change {
            at: first,
            before: before[first..end_before].to_owned(),
            after: after[first..end_after].to_owned(),
        };
        self.bytes = self
            .bytes
            .saturating_sub(self.redo.iter().map(Change::bytes).sum());
        self.redo.clear();
        self.bytes += change.bytes();
        self.undo.push_back(change);
        while self.undo.len() > 1 && (self.undo.len() > 150 || self.bytes > HISTORY_BYTES) {
            if let Some(old) = self.undo.pop_front() {
                self.bytes -= old.bytes();
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, text: &mut String) -> Option<Range<usize>> {
        let change = self.undo.back()?;
        let selection = change.apply(text, true)?;
        self.redo.push(self.undo.pop_back()?);
        Some(selection)
    }

    pub fn redo(&mut self, text: &mut String) -> Option<Range<usize>> {
        let change = self.redo.last()?;
        let selection = change.apply(text, false)?;
        self.undo.push_back(self.redo.pop()?);
        Some(selection)
    }
}

impl Change {
    fn bytes(&self) -> usize {
        self.before.len() + self.after.len()
    }

    fn apply(&self, text: &mut String, backwards: bool) -> Option<Range<usize>> {
        let (old, new) = if backwards {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        let range = self.at..self.at + old.len();
        if text.get(range.clone())? != old {
            return None;
        }
        text.replace_range(range, new);
        Some(self.at..self.at + new.len())
    }
}

pub fn selection(text: &str, anchor: i32, caret: i32) -> Range<usize> {
    let bounded =
        |position: i32| text.floor_char_boundary((position.max(0) as usize).min(text.len()));
    let (a, b) = (bounded(anchor), bounded(caret));
    a.min(b)..a.max(b)
}

pub fn format(text: &mut String, range: Range<usize>, action: &str) -> Option<Range<usize>> {
    if let Some((field, value)) = action.split_once(':') {
        return match field {
            "colour" => paint(text, range, value),
            "align" | "font" | "size" | "paragraph" => paragraph(text, range, field, value),
            _ => None,
        };
    }
    let inline = match action {
        "bold" => Some(("**", "**")),
        "italic" => Some(("*", "*")),
        "underline" => Some(("<u>", "</u>")),
        "strike" => Some(("~~", "~~")),
        _ => None,
    };
    if let Some((before, after)) = inline {
        if let Some(inner) = text[range.clone()]
            .strip_prefix(before)
            .and_then(|value| value.strip_suffix(after))
        {
            let inner = inner.to_owned();
            text.replace_range(range.clone(), &inner);
            return Some(range.start..range.start + inner.len());
        }
        if text[..range.start].ends_with(before) && text[range.end..].starts_with(after) {
            text.replace_range(range.end..range.end + after.len(), "");
            text.replace_range(range.start - before.len()..range.start, "");
            return Some(range.start - before.len()..range.end - before.len());
        }
        let replacement = format!("{before}{}{after}", &text[range.clone()]);
        let selected = range.start + before.len()..range.end + before.len();
        text.replace_range(range, &replacement);
        return Some(selected);
    }
    if action == "link" {
        let label = if range.is_empty() {
            "Ссылка"
        } else {
            &text[range.clone()]
        };
        let prefix = format!("[{label}](");
        let url = "https://example.org";
        let caret = range.start + prefix.len();
        text.replace_range(range, &format!("{prefix}{url})"));
        return Some(caret..caret + url.len());
    }
    let start = text[..range.start].rfind('\n').map_or(0, |index| index + 1);
    let last = if range.end > range.start && text[..range.end].ends_with('\n') {
        range.end - 1
    } else {
        range.end
    };
    let end = text[last..]
        .find('\n')
        .map_or(text.len(), |index| last + index);
    if matches!(action, "rule" | "table") {
        let insert = if action == "rule" {
            "\n\n---\n\n"
        } else {
            "\n\n| Название | Значение |\n| --- | --- |\n|  |  |\n\n"
        };
        text.insert_str(end, insert);
        return Some(end + insert.len()..end + insert.len());
    }
    let prefix = match action {
        "h1" => "# ",
        "h2" => "## ",
        "h3" => "### ",
        "bullet" => "- ",
        "number" => "1. ",
        "quote" => "> ",
        _ => return None,
    };
    let lines = &text[start..end];
    let remove = lines.lines().all(|line| {
        if action == "number" {
            numbered(line).is_some()
        } else {
            line.starts_with(prefix)
        }
    });
    let replacement = lines
        .split('\n')
        .enumerate()
        .map(|(index, line)| {
            if action == "number" {
                let rest = numbered(line).unwrap_or(line);
                if remove {
                    rest.to_owned()
                } else {
                    format!("{}. {rest}", index + 1)
                }
            } else if remove {
                line.strip_prefix(prefix).unwrap_or(line).to_owned()
            } else if matches!(action, "h1" | "h2" | "h3") {
                let headings = line.trim_start_matches('#');
                let rest = if headings.len() != line.len() {
                    headings.strip_prefix(' ').unwrap_or(line)
                } else {
                    line
                };
                format!("{prefix}{rest}")
            } else {
                format!("{prefix}{line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    text.replace_range(start..end, &replacement);
    let end = start + replacement.len();
    Some(if range.is_empty() {
        end..end
    } else {
        start..end
    })
}

fn paint(text: &mut String, range: Range<usize>, colour: &str) -> Option<Range<usize>> {
    use crate::{
        manuscript_format::{font_colour, parser},
        settings::valid_colour,
    };
    use pulldown_cmark::Event;
    let reset = colour == "default";
    if !reset && !valid_colour(colour) {
        return None;
    }
    if range.is_empty() {
        return Some(range);
    }
    let open = format!("<font color=\"{colour}\">");
    let close = "</font>";
    let mut edits = Vec::new();
    for (event, source) in parser(text).into_offset_iter() {
        if !matches!(event, Event::Text(_)) {
            continue;
        }
        let a = source.start.max(range.start);
        let b = source.end.min(range.end);
        if a >= b {
            continue;
        }
        let enclosing = source
            .start
            .checked_sub("<font color=\"#000000\">".len())
            .filter(|&start| {
                text.get(start..source.start)
                    .and_then(font_colour)
                    .is_some()
                    && text[source.end..].starts_with(close)
            });
        if !reset || enclosing.is_some() {
            let slice = &text[a..b];
            let mut replacement = String::new();
            let target = if let Some(start) = enclosing {
                let tag = &text[start..source.start];
                if a > source.start {
                    replacement.push_str(tag);
                    replacement.push_str(&text[source.start..a]);
                    replacement.push_str(close);
                }
                start..source.end + close.len()
            } else {
                a..b
            };
            if !reset {
                replacement.push_str(&open);
            }
            let prefix = replacement.len();
            replacement.push_str(slice);
            if !reset {
                replacement.push_str(close);
            }
            if let Some(start) = enclosing.filter(|_| b < source.end) {
                replacement.push_str(&text[start..source.start]);
                replacement.push_str(&text[b..source.end]);
                replacement.push_str(close);
            }
            edits.push((target, replacement, prefix, slice.len()));
        }
    }
    let mut selection = range;
    for (target, replacement, prefix, len) in edits.into_iter().rev() {
        let shift = |index: usize, inner: usize| {
            if index < target.start {
                index
            } else if index > target.end {
                index - target.len() + replacement.len()
            } else {
                target.start + prefix + inner
            }
        };
        selection = shift(selection.start, 0)..shift(selection.end, len);
        text.replace_range(target, &replacement);
    }
    Some(selection)
}

fn paragraph(
    text: &mut String,
    mut selection: Range<usize>,
    field: &str,
    value: &str,
) -> Option<Range<usize>> {
    use crate::manuscript_format::{alignment, font_size, parser, ParagraphStyle};
    use pulldown_cmark::{Event, Tag};
    use std::collections::BTreeSet;

    enum Update<'a> {
        Align(&'static str),
        Size(u16),
        Font(&'a str),
        Clear,
    }
    let update = match field {
        "align" => Update::Align(alignment(value)?),
        "size" => Update::Size(font_size(value)?),
        "font" if value.chars().count() <= 100 && !value.chars().any(char::is_control) => {
            Update::Font(value)
        }
        "paragraph" if value == "clear" => Update::Clear,
        _ => return None,
    };
    let mut starts = BTreeSet::new();
    for (event, range) in parser(text).into_offset_iter() {
        if !matches!(
            event,
            Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::Item)
        ) {
            continue;
        }
        let line = text[range.clone()].split('\n').next().unwrap_or("");
        let start = match event {
            Event::Start(Tag::Paragraph) => range.start,
            Event::Start(Tag::Heading { .. }) => {
                let heading = line.trim_start();
                let content = heading.trim_start_matches('#').trim_start();
                range.start + line.len() - content.len()
            }
            Event::Start(Tag::Item) => {
                let item = line.trim_start();
                let Some((prefix, content)) = item.split_once(char::is_whitespace) else {
                    continue;
                };
                let list_marker = matches!(prefix, "-" | "+" | "*")
                    || prefix.strip_suffix(['.', ')']).is_some_and(|number| {
                        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                    });
                if !list_marker || content.trim().is_empty() {
                    continue;
                }
                range.start + line.len() - content.trim_start().len()
            }
            _ => continue,
        };
        let end = if matches!(event, Event::Start(Tag::Item)) {
            range.start + line.len()
        } else {
            range.end
        };
        if start < end
            && selection.start <= end.saturating_sub(usize::from(text[..end].ends_with('\n')))
            && (selection.end > range.start
                || selection.is_empty() && selection.start == range.start)
        {
            starts.insert(start);
        }
    }
    for start in starts.into_iter().rev() {
        let (mut style, old_len) = ParagraphStyle::from_prefix(&text[start..]).unwrap_or_default();
        match update {
            Update::Align(align) => style.align = align,
            Update::Size(size) => style.size = size,
            Update::Font(font) => style.font = font.into(),
            Update::Clear => style = ParagraphStyle::default(),
        }
        let marker = style.marker();
        let shift = |index: usize| {
            if index < start {
                index
            } else if index >= start + old_len {
                index - old_len + marker.len()
            } else {
                start + marker.len()
            }
        };
        selection = shift(selection.start)..shift(selection.end);
        text.replace_range(start..start + old_len, &marker);
    }
    Some(selection)
}

fn numbered(line: &str) -> Option<&str> {
    let (digits, rest) = line.split_once(". ")?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(rest)
}

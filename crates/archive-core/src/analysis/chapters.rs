use std::ops::RangeInclusive;

#[derive(Debug, PartialEq, Eq)]
pub struct Chapter {
    pub number: u32,
    pub title: String,
    pub paragraphs: RangeInclusive<u32>,
}

pub fn find(body: &str) -> Vec<Chapter> {
    let mut headings = Vec::new();
    let mut epilogues = Vec::new();
    let mut count = 0;
    for line in body.lines().map(str::trim).filter(|line| !line.is_empty()) {
        count += 1;
        let heading = line.trim_matches(['#', '*', '_', ' ']);
        if let Some(number) = number(heading) {
            headings.push((count, number, heading));
        } else if heading.eq_ignore_ascii_case("epilogue")
            || (heading.len() == "эпилог".len() && heading.to_lowercase() == "эпилог")
        {
            epilogues.push(count);
        }
    }

    // Imported EPUBs can contain a contiguous list of headings followed by the book itself.
    let contents = headings
        .windows(2)
        .take_while(|pair| pair[1].0 == pair[0].0 + 1 && pair[1].1 >= pair[0].1)
        .count()
        + 1;
    if contents >= 2
        && contents < headings.len()
        && headings[contents..]
            .iter()
            .take(2)
            .any(|later| later.1 == headings[0].1)
    {
        headings.drain(..contents);
    }

    // Some EPUBs repeat the opening heading around the title page.
    if let [first, second, ..] = headings.as_slice() {
        if first.0 <= 20
            && first.1 == second.1
            && second.0 - first.0 <= 2
            && body
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .skip(first.0 as usize)
                .take((second.0 - first.0 - 1) as usize)
                .all(|s| s.chars().count() <= 80 && !s.ends_with(['.', '!', '?']))
        {
            headings.remove(1);
        }
    }

    headings
        .iter()
        .enumerate()
        .map(|(index, &(start, number, title))| {
            let next = headings.get(index + 1).map_or(count + 1, |entry| entry.0);
            let first_epilogue = epilogues.partition_point(|&paragraph| paragraph <= start);
            let end = epilogues
                .get(first_epilogue)
                .copied()
                .unwrap_or(next)
                .min(next)
                - 1;
            Chapter {
                number,
                title: title.into(),
                paragraphs: start..=end,
            }
        })
        .collect()
}

pub fn select(chapters: &[Chapter], input: &str) -> Result<Vec<RangeInclusive<u32>>, String> {
    let locate = |value: &str| {
        let number = value
            .trim()
            .parse::<u32>()
            .map_err(|_| "Укажите номера и диапазоны глав через запятую, например 1, 3–5.")?;
        let mut matches = chapters
            .iter()
            .enumerate()
            .filter(|(_, chapter)| chapter.number == number);
        let index = matches
            .next()
            .ok_or("Один из номеров глав не найден в источнике.")?
            .0;
        if matches.next().is_some() {
            return Err("Номер главы повторяется. Выберите главу или диапазон из списка.");
        }
        Ok(index)
    };
    input
        .split(',')
        .map(|part| {
            let (first, last) = part.split_once(['-', '–', '—']).unwrap_or((part, part));
            let first = locate(first)?;
            let last = locate(last)?;
            if last < first {
                return Err(
                    "Конечная глава должна идти после начальной или совпадать с ней.".into(),
                );
            }
            Ok(*chapters[first].paragraphs.start()..=*chapters[last].paragraphs.end())
        })
        .collect()
}

fn number(line: &str) -> Option<u32> {
    let line = line.trim_matches(['#', '*', '_', ' ']);
    let rest = if line.starts_with(['c', 'C']) {
        let (prefix, rest) = line.split_at_checked("chapter ".len())?;
        prefix.eq_ignore_ascii_case("chapter ").then_some(rest)?
    } else if line.starts_with(['г', 'Г']) {
        let (prefix, rest) = line.split_at_checked("глава ".len())?;
        (prefix.to_lowercase() == "глава ").then_some(rest)?
    } else {
        return None;
    }
    .trim_start();
    let boundary = rest
        .find(['.', ':', '-', '—', '–', '·'])
        .unwrap_or(rest.len());
    let label = rest[..boundary].trim().to_lowercase().replace('ё', "е");
    label
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .or_else(|| ordinal(&label))
}

fn ordinal(label: &str) -> Option<u32> {
    const FIRST: [&str; 19] = [
        "первая",
        "вторая",
        "третья",
        "четвертая",
        "пятая",
        "шестая",
        "седьмая",
        "восьмая",
        "девятая",
        "десятая",
        "одиннадцатая",
        "двенадцатая",
        "тринадцатая",
        "четырнадцатая",
        "пятнадцатая",
        "шестнадцатая",
        "семнадцатая",
        "восемнадцатая",
        "девятнадцатая",
    ];
    const TENS: [(&str, &str); 8] = [
        ("двадцать", "двадцатая"),
        ("тридцать", "тридцатая"),
        ("сорок", "сороковая"),
        ("пятьдесят", "пятидесятая"),
        ("шестьдесят", "шестидесятая"),
        ("семьдесят", "семидесятая"),
        ("восемьдесят", "восьмидесятая"),
        ("девяносто", "девяностая"),
    ];
    if let Some(index) = FIRST.iter().position(|word| *word == label) {
        return Some(index as u32 + 1);
    }
    TENS.iter()
        .enumerate()
        .find_map(|(index, &(cardinal, ordinal))| {
            let tens = 20 + 10 * index as u32;
            if label == ordinal {
                return Some(tens);
            }
            let unit = label.strip_prefix(cardinal)?.strip_prefix(' ')?;
            FIRST[..9]
                .iter()
                .position(|word| *word == unit)
                .map(|pos| tens + pos as u32 + 1)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_opening_heading_around_book_title_keeps_one_chapter() {
        let chapters = find("Глава 1\nНазвание\nГлава 1\nСцена.\nГлава 2\nПродолжение.");
        assert_eq!(select(&chapters, "1").unwrap(), vec![1..=4]);
        assert_eq!(find("Глава 1\nСцена.\nГлава 1\nВторая сцена.").len(), 2);
    }

    #[test]
    fn skips_epub_contents_and_preserves_original_paragraph_numbers() {
        let text = "Оглавление\nГлава первая. Дом\nГлава вторая. Сад\nНазвание книги\n\nГлава первая. Дом\nСцена.\n\n# Глава вторая. Сад\nНовая сцена.\nЭпилог\nФинал.";
        let chapters = find(text);
        assert_eq!(chapters.len(), 2);
        assert_eq!(chapters[0].paragraphs, 5..=6);
        assert_eq!(chapters[1].paragraphs, 7..=8);
        assert_eq!(chapters[1].number, 2);
        assert_eq!(number("Глава двадцать четвёртая. Крыша"), Some(24));
        assert_eq!(number("### Chapter 12: North"), Some(12));
    }

    #[test]
    fn skips_long_contents_with_decimal_interludes() {
        let mut parts = vec!["Аннотация".to_owned()];
        for chapter in 1..=36 {
            parts.push(format!("Глава {chapter}"));
            if [16, 26, 36].contains(&chapter) {
                parts.push(format!("Глава {chapter}.5"));
            }
        }
        parts.push("Глава 1\n\nПервый абзац настоящей главы.".into());
        let chapters = find(&parts.join("\n\n"));
        assert_eq!(chapters.len(), 1);
        assert_eq!(chapters[0].paragraphs, 41..=42);
    }

    #[test]
    fn selects_numbers_and_ranges_without_selecting_intervening_chapters() {
        let chapters = find("Глава 1\nДом\nГлава 2\nРека\nГлава 3\nСад\nГлава 4\nБашня");
        assert_eq!(select(&chapters, "1, 3–4").unwrap(), vec![1..=2, 5..=8]);
        assert!(select(&chapters, "4–2").is_err());
        assert!(select(&chapters, "7").is_err());
    }
}

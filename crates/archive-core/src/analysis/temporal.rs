use crate::{model::RelativeOrder, storage::catalog_key};

const YEAR_WORDS: &[&str] = &[
    "г", "год", "year", "jahr", "anno", "année", "annee", "año", "ano",
];
const MONTH_WORDS: &[&str] = &[
    "январ",
    "феврал",
    "март",
    "апрел",
    "май",
    "мая",
    "июн",
    "июл",
    "август",
    "сентябр",
    "октябр",
    "ноябр",
    "декабр",
    "jan",
    "feb",
    "mar",
    "apr",
    "may",
    "jun",
    "jul",
    "aug",
    "sep",
    "oct",
    "nov",
    "dec",
    "january",
    "february",
    "march",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "févr",
    "fevr",
    "avril",
    "juil",
    "août",
    "aout",
    "enero",
    "febrero",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "diciembre",
    "januar",
    "februar",
    "märz",
    "maerz",
    "juni",
    "juli",
    "dezember",
    "gennaio",
    "febbraio",
    "marzo",
    "aprile",
    "maggio",
    "giugno",
    "luglio",
    "settembre",
    "ottobre",
    "novembre",
    "dicembre",
    "janeiro",
    "fevereiro",
    "março",
    "marco",
    "maio",
    "junho",
    "julho",
    "setembro",
    "outubro",
    "novembro",
    "dezembro",
];
const CENTURY_WORDS: &[&str] = &[
    "век",
    "столет",
    "century",
    "centur",
    "jahrhundert",
    "siècle",
    "siecle",
    "siglo",
    "secolo",
];
const ERA_WORDS: &[&str] = &[
    "эра",
    "эпох",
    "летосчисл",
    "era",
    "epoch",
    "age",
    "ère",
    "ere",
    "époque",
    "epoque",
    "ära",
    "ara",
    "epoche",
    "época",
    "epoca",
];
const BEFORE_WORDS: &[&str] = &[
    "до",
    "перед",
    "раньше",
    "ранее",
    "накануне",
    "before",
    "earlier",
    "prior",
    "avant",
    "vor",
    "antes",
    "prima",
    "veille",
];
const AFTER_WORDS: &[&str] = &[
    "после",
    "позже",
    "спустя",
    "следом",
    "after",
    "later",
    "following",
    "après",
    "apres",
    "nach",
    "después",
    "despues",
    "depois",
    "dopo",
];

pub(super) fn years(label: &str) -> Option<(i32, Option<i32>, bool)> {
    let folded = catalog_key(label);
    if folded.trim().is_empty() {
        return None;
    }
    if has_any_word(&folded, CENTURY_WORDS) {
        return century(&folded).map(|(start, end)| (start, Some(end), true));
    }
    let values = numbers(&folded)?;
    if values.is_empty() {
        return spelled_number(&folded).and_then(|year| {
            i32::try_from(year)
                .ok()
                .map(|year| (year, None, approximate(&folded)))
        });
    }
    if values.contains(&0) {
        return None;
    }
    let negative = is_bce(&folded);
    if values.len() == 1 && values[0].abs() >= 1000 && is_decade(&folded, values[0]) {
        let start = signed(values[0], negative);
        return Some((start, Some(start + 9), true));
    }
    let era = has_era_word(&folded);
    let numeric_date = (values.iter().any(|value| value.abs() >= 1000)
        || (values.len() >= 3 && values.iter().any(|value| value.abs() > 31)))
        && folded
            .chars()
            .any(|character| matches!(character, '.' | '/' | '-' | '–'));
    let calendar_year = fictional_calendar_year(&values, &folded, numeric_date, era);
    let marked = has_any_word(&folded, YEAR_WORDS)
        || has_any_word(&folded, MONTH_WORDS)
        || era
        || folded.contains("н.э")
        || is_bce(&folded);
    if !marked && !numeric_date && calendar_year.is_none() {
        return None;
    }
    let (start, end) = if let Some(year) = calendar_year {
        (year, None)
    } else if values.iter().filter(|value| value.abs() >= 1000).count() == 1 {
        (
            values.iter().copied().find(|value| value.abs() >= 1000)?,
            None,
        )
    } else if values.len() <= 2 {
        (values[0], values.get(1).copied())
    } else {
        return None;
    };
    let start = signed(start, negative);
    let end = end.map(|value| signed(value, negative));
    if end.is_some_and(|end| end < start) {
        return None;
    }
    Some((start, end, approximate(&folded)))
}

fn approximate(text: &str) -> bool {
    has_any_word(
        text,
        &[
            "около",
            "примерно",
            "приблиз",
            "about",
            "approx",
            "circa",
            "environ",
            "around",
            "um",
        ],
    ) || text.contains('~')
        || text.contains("ca.")
}

pub(super) fn relative_order(label: &str) -> Option<RelativeOrder> {
    let folded = catalog_key(label);
    let before = has_any_word(&folded, BEFORE_WORDS);
    let after = has_any_word(&folded, AFTER_WORDS);
    match (before, after) {
        (true, false) => return Some(RelativeOrder::Before),
        (false, true) => return Some(RelativeOrder::After),
        (true, true) => return None,
        (false, false) => {}
    }
    let time_unit = has_any_word(
        &folded,
        &[
            "день",
            "ночь",
            "недел",
            "месяц",
            "год",
            "лет",
            "час",
            "минут",
            "секунд",
            "сутк",
            "day",
            "night",
            "week",
            "month",
            "year",
            "hour",
            "minute",
            "second",
            "jour",
            "nuit",
            "semaine",
            "mois",
            "année",
            "annee",
            "heure",
            "tag",
            "woche",
            "monat",
            "jahr",
            "stunde",
            "día",
            "dia",
            "semana",
            "mes",
            "año",
            "ano",
            "hora",
        ],
    );
    if !time_unit {
        return None;
    }
    let before = has_any_word(&folded, &["за"])
        || folded
            .split(|character: char| !character.is_alphanumeric())
            .any(|word| word == "ago");
    let numeric = numbers(&folded).is_some_and(|values| !values.is_empty());
    let after = has_any_word(&folded, &["через"])
        || (has_any_word(&folded, &["in"])
            && (numeric
                || has_any_word(
                    &folded,
                    &[
                        "a",
                        "an",
                        "one",
                        "two",
                        "three",
                        "four",
                        "five",
                        "six",
                        "seven",
                        "eight",
                        "nine",
                        "ten",
                        "один",
                        "одна",
                        "одно",
                        "одну",
                        "два",
                        "две",
                        "три",
                        "четыре",
                        "пять",
                        "шесть",
                        "семь",
                        "восемь",
                        "девять",
                        "десять",
                        "несколько",
                    ],
                )));
    match (before, after) {
        (true, false) => Some(RelativeOrder::Before),
        (false, true) => Some(RelativeOrder::After),
        _ => None,
    }
}

fn has_any_word(text: &str, prefixes: &[&str]) -> bool {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| prefixes.iter().any(|prefix| word_has_prefix(token, prefix)))
}

fn word_has_prefix(token: &str, prefix: &str) -> bool {
    let token_length = token.chars().count();
    let prefix_length = prefix.chars().count();
    token.starts_with(prefix)
        && match prefix_length {
            0..=2 => token_length == prefix_length,
            3 => token_length <= 5,
            _ => true,
        }
}

fn has_era_word(text: &str) -> bool {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| {
            ERA_WORDS.iter().any(|prefix| {
                if *prefix == "age" {
                    token == "age"
                } else {
                    word_has_prefix(token, prefix)
                }
            })
        })
}

fn numbers(text: &str) -> Option<Vec<i32>> {
    let mut values = Vec::new();
    let mut current = String::new();
    for character in text.chars().chain(std::iter::once(' ')) {
        if character.is_ascii_digit() && current.len() < 4 {
            current.push(character);
        } else {
            if !current.is_empty() && character.is_ascii_digit() {
                return None;
            }
            if !current.is_empty() {
                values.push(current.parse::<i32>().ok()?);
                current.clear();
            }
        }
    }
    Some(values)
}

pub(super) fn spelled_number(text: &str) -> Option<i64> {
    let folded = catalog_key(text);
    let mut total = 0_i64;
    let mut group = 0_i64;
    let mut values = Vec::new();
    for token in folded
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
    {
        match token {
            "and" | "и" => continue,
            "thousand" | "тысяча" | "тысячи" | "тысяч" => {
                total += if group == 0 { 1000 } else { group * 1000 };
                group = 0;
                continue;
            }
            "hundred" => {
                group = if group == 0 { 100 } else { group * 100 };
                continue;
            }
            _ => {}
        }
        let Some(value) = number_word(token) else {
            continue;
        };
        group += value;
        values.push(value);
    }
    let combined = total + group;
    if combined == 0 {
        return None;
    }
    let compound_year = !folded.chars().any(|c| matches!(c, 'а'..='я' | 'ё'))
        && match values.as_slice() {
            [first, second] => (10..=99).contains(first) && (0..=99).contains(second),
            [first, second, third] => {
                (10..=99).contains(first) && (0..=99).contains(second) && second + third < 100
            }
            _ => false,
        };
    let year = match values.as_slice() {
        [first, second] if compound_year => first * 100 + second,
        [first, second, third] if compound_year => first * 100 + second + third,
        _ => combined,
    };
    let marker = has_any_word(&folded, YEAR_WORDS) || is_bce(&folded);
    (marker || year >= 1000 || compound_year).then_some(if is_bce(&folded) { -year } else { year })
}

/// Read a year from the continuous number phrase next to a calendar marker.
/// The generic date parser can also recognise bare numbers in a time label.
/// Evidence in prose needs a marker so an age, quantity, or duration cannot
/// become a calendar year.
pub(super) fn spelled_year_in_quote(quote: &str) -> Option<i32> {
    let mut years = quote
        .split(['.', ',', ';', '!', '?', '…'])
        .flat_map(spelled_years);
    let year = years.next()?;
    years.all(|other| other == year).then_some(year)
}

fn spelled_years(quote: &str) -> Vec<i32> {
    let folded = catalog_key(quote);
    let words = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    for (index, word) in words.iter().enumerate() {
        if !matches!(*word, "год" | "года" | "году" | "годом" | "year") {
            continue;
        }
        let mut start = index;
        while start > 0
            && (number_word(words[start - 1]).is_some()
                || matches!(
                    words[start - 1],
                    "hundred" | "thousand" | "тысяча" | "тысячи" | "тысяч"
                )
                || words[start - 1] == "and" && start < index)
        {
            start -= 1;
        }
        if start == index
            || matches!(words[start], "and")
            || start.checked_sub(1).is_some_and(|p| {
                matches!(
                    words[p],
                    "через"
                        | "спустя"
                        | "за"
                        | "целый"
                        | "еще"
                        | "another"
                        | "for"
                        | "примерно"
                        | "около"
                        | "приблизительно"
                        | "about"
                        | "around"
                )
            })
            || words.get(index + 1).is_some_and(|word| {
                matches!(
                    *word,
                    "спустя"
                        | "назад"
                        | "службы"
                        | "жизни"
                        | "обучения"
                        | "работы"
                        | "плена"
                        | "подряд"
                        | "срока"
                )
            })
        {
            continue;
        }
        // In Russian calendar references the final numeral is ordinal. A
        // cardinal followed by «год» can describe a duration.
        let last = words[index - 1];
        if last.chars().any(|c| matches!(c, 'а'..='я' | 'ё'))
            && !["ый", "ий", "ой", "ого", "его", "ем", "ом"]
                .iter()
                .any(|suffix| last.ends_with(suffix))
        {
            continue;
        }
        let end = if words.get(index + 1..index + 4) == Some(&["до", "нашей", "эры"]) {
            index + 4
        } else if words
            .get(index + 1)
            .is_some_and(|word| matches!(*word, "bce" | "bc"))
        {
            index + 2
        } else {
            index + 1
        };
        let phrase = words[start..end].join(" ");
        let Some(year) = spelled_number(&phrase).and_then(|year| i32::try_from(year).ok()) else {
            continue;
        };
        result.push(year);
    }
    result
}

fn number_word(token: &str) -> Option<i64> {
    const WORDS: &[(&str, i64)] = &[
        ("один", 1),
        ("одна", 1),
        ("одно", 1),
        ("перв", 1),
        ("два", 2),
        ("две", 2),
        ("втор", 2),
        ("три", 3),
        ("трет", 3),
        ("четыре", 4),
        ("четверт", 4),
        ("пять", 5),
        ("пят", 5),
        ("шесть", 6),
        ("шест", 6),
        ("семь", 7),
        ("седьм", 7),
        ("восемь", 8),
        ("восьм", 8),
        ("девять", 9),
        ("девят", 9),
        ("десять", 10),
        ("десят", 10),
        ("одиннадцать", 11),
        ("одиннадцат", 11),
        ("двенадцать", 12),
        ("двенадцат", 12),
        ("тринадцать", 13),
        ("тринадцат", 13),
        ("четырнадцать", 14),
        ("четырнадцат", 14),
        ("пятнадцать", 15),
        ("пятнадцат", 15),
        ("шестнадцать", 16),
        ("шестнадцат", 16),
        ("семнадцать", 17),
        ("семнадцат", 17),
        ("восемнадцать", 18),
        ("восемнадцат", 18),
        ("девятнадцать", 19),
        ("девятнадцат", 19),
        ("двадцать", 20),
        ("двадцат", 20),
        ("тридцать", 30),
        ("тридцат", 30),
        ("сорок", 40),
        ("сороков", 40),
        ("пятьдесят", 50),
        ("пятидесят", 50),
        ("шестьдесят", 60),
        ("шестидесят", 60),
        ("семьдесят", 70),
        ("семидесят", 70),
        ("восемьдесят", 80),
        ("восьмидесят", 80),
        ("девяносто", 90),
        ("девяност", 90),
        ("сто", 100),
        ("сот", 100),
        ("двести", 200),
        ("двухсот", 200),
        ("триста", 300),
        ("трехсот", 300),
        ("трёхсот", 300),
        ("четыреста", 400),
        ("четырёхсот", 400),
        ("пятьсот", 500),
        ("пятисот", 500),
        ("шестьсот", 600),
        ("шестисот", 600),
        ("семьсот", 700),
        ("семисот", 700),
        ("восемьсот", 800),
        ("восьмисот", 800),
        ("девятьсот", 900),
        ("девятисот", 900),
        ("двухтысяч", 2000),
        ("трехтысяч", 3000),
        ("трёхтысяч", 3000),
        ("четырёхтысяч", 4000),
        ("пятитысяч", 5000),
        ("шеститысяч", 6000),
        ("семитысяч", 7000),
        ("восьмитысяч", 8000),
        ("девятитысяч", 9000),
        ("one", 1),
        ("first", 1),
        ("two", 2),
        ("second", 2),
        ("three", 3),
        ("third", 3),
        ("four", 4),
        ("fourth", 4),
        ("five", 5),
        ("fifth", 5),
        ("six", 6),
        ("sixth", 6),
        ("seven", 7),
        ("seventh", 7),
        ("eight", 8),
        ("eighth", 8),
        ("nine", 9),
        ("ninth", 9),
        ("ten", 10),
        ("tenth", 10),
        ("eleven", 11),
        ("eleventh", 11),
        ("twelve", 12),
        ("twelfth", 12),
        ("thirteen", 13),
        ("thirteenth", 13),
        ("fourteen", 14),
        ("fourteenth", 14),
        ("fifteen", 15),
        ("fifteenth", 15),
        ("sixteen", 16),
        ("sixteenth", 16),
        ("seventeen", 17),
        ("seventeenth", 17),
        ("eighteen", 18),
        ("eighteenth", 18),
        ("nineteen", 19),
        ("nineteenth", 19),
        ("twenty", 20),
        ("twentieth", 20),
        ("thirty", 30),
        ("thirtieth", 30),
        ("forty", 40),
        ("fortieth", 40),
        ("fifty", 50),
        ("fiftieth", 50),
        ("sixty", 60),
        ("sixtieth", 60),
        ("seventy", 70),
        ("seventieth", 70),
        ("eighty", 80),
        ("eightieth", 80),
        ("ninety", 90),
        ("ninetieth", 90),
        ("hundredth", 100),
        ("thousandth", 1000),
    ];
    if let Some((_, value)) = WORDS.iter().find(|(word, _)| *word == token) {
        return Some(*value);
    }
    for suffix in ["ый", "ий", "ой", "ого", "его", "ем", "ом"] {
        if let Some(stem) = token.strip_suffix(suffix) {
            if let Some((_, value)) = WORDS.iter().find(|(word, _)| *word == stem) {
                return Some(*value);
            }
        }
    }
    None
}

fn fictional_calendar_year(
    values: &[i32],
    text: &str,
    numeric_date: bool,
    era: bool,
) -> Option<i32> {
    let large: Vec<_> = values
        .iter()
        .copied()
        .filter(|value| value.abs() > 31)
        .collect();
    if large.len() != 1 {
        return None;
    }
    if values.len() == 1 {
        return era.then_some(large[0]);
    }
    let has_small = values.iter().any(|value| value.abs() <= 31);
    let separator = between_numbers(text);
    let direct_range = separator.is_some_and(|between| {
        between
            .chars()
            .any(|character| matches!(character, '-' | '–'))
            && !between.chars().any(char::is_alphabetic)
    });
    let named_calendar = separator.is_some_and(|between| between.chars().any(char::is_alphabetic));
    (has_small && !direct_range && (era || named_calendar || (numeric_date && values.len() >= 3)))
        .then_some(large[0])
}

fn between_numbers(text: &str) -> Option<&str> {
    let mut first_end = None;
    let mut second_start = None;
    let mut in_digits = false;
    for (index, character) in text.char_indices() {
        if character.is_ascii_digit() {
            if !in_digits {
                if first_end.is_some() && second_start.is_none() {
                    second_start = Some(index);
                }
                in_digits = true;
            }
        } else if in_digits {
            if first_end.is_none() {
                first_end = Some(index);
            }
            in_digits = false;
        }
    }
    Some(&text[first_end?..second_start?])
}

pub(super) fn calendar_day(label: &str) -> Option<(i32, u8, u8)> {
    let folded = catalog_key(label);
    if is_bce(&folded) {
        return None;
    }
    let numeric: Vec<_> = folded
        .split(|character: char| !character.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    if numeric.len() == 3
        && folded.chars().all(|character| {
            character.is_ascii_digit()
                || character.is_whitespace()
                || matches!(character, '.' | '/' | '-' | '–')
        })
    {
        let values = numeric
            .iter()
            .map(|part| part.parse::<i32>().ok())
            .collect::<Option<Vec<_>>>()?;
        let (year, month, day) = if numeric[0].len() == 4 {
            (values[0], values[1], values[2])
        } else if numeric[2].len() == 4 {
            (values[2], values[1], values[0])
        } else {
            return None;
        };
        return valid_calendar_day(year, month, day);
    }
    let values = numbers(&folded)?;
    if values.len() != 2 {
        return None;
    }
    let (day, year) = if values[0].abs() > 31 {
        (values[1], values[0])
    } else {
        (values[0], values[1])
    };
    let month = folded
        .split(|character: char| !character.is_alphanumeric())
        .find_map(|token| {
            const MONTHS: &[(&[&str], u8)] = &[
                (&["январ", "jan"], 1),
                (&["феврал", "feb"], 2),
                (&["март", "march", "mar"], 3),
                (&["апрел", "apr"], 4),
                (&["май", "мая", "may"], 5),
                (&["июн", "june", "jun"], 6),
                (&["июл", "july", "jul"], 7),
                (&["август", "aug"], 8),
                (&["сентябр", "sep"], 9),
                (&["октябр", "oct"], 10),
                (&["ноябр", "nov"], 11),
                (&["декабр", "dec"], 12),
            ];
            MONTHS.iter().find_map(|(names, month)| {
                names
                    .iter()
                    .any(|name| word_has_prefix(token, name))
                    .then_some(*month)
            })
        })?;
    valid_calendar_day(year, month.into(), day)
}

fn valid_calendar_day(year: i32, month: i32, day: i32) -> Option<(i32, u8, u8)> {
    if year.abs() <= 31 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    (day <= days).then_some((year, month as u8, day as u8))
}

fn has_phrase(text: &str, phrase: &str) -> bool {
    let phrase: Vec<_> = phrase.split_whitespace().collect();
    let words: Vec<_> = text
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words.windows(phrase.len()).any(|words| words == phrase)
}

fn is_bce(text: &str) -> bool {
    text.contains("до н.э")
        || text.contains("av. j")
        || text.contains("v. chr")
        || has_any_word(text, &["bce", "bc"])
        || has_phrase(text, "до нашей эры")
        || has_phrase(text, "before christ")
        || has_phrase(text, "avant jesus christ")
        || has_phrase(text, "vor christus")
}

fn signed(value: i32, negative: bool) -> i32 {
    if negative {
        -value
    } else {
        value
    }
}

fn is_decade(text: &str, year: i32) -> bool {
    let year = year.to_string();
    text.contains(&format!("{year}s"))
        || ["-е", "-х", "-ми"]
            .iter()
            .any(|suffix| text.contains(&format!("{year}{suffix}")))
}

fn century(text: &str) -> Option<(i32, i32)> {
    let numeric = numbers(text)?;
    let value = numeric
        .first()
        .copied()
        .filter(|value| (1..=50).contains(value))
        .or_else(|| {
            text.split(|character: char| !character.is_alphanumeric())
                .filter(|token| !token.is_empty())
                .find_map(roman)
        })
        .filter(|value| (1..=50).contains(value))?;
    let bce = is_bce(text);
    let (start, end) = if bce {
        (-value * 100, -value * 100 + 99)
    } else {
        ((value - 1) * 100, (value - 1) * 100 + 99)
    };
    Some((start, end))
}

fn roman(token: &str) -> Option<i32> {
    if token.is_empty() || token.chars().count() > 8 {
        return None;
    }
    let mut values = Vec::new();
    for character in token.chars() {
        values.push(match character {
            'i' => 1,
            'v' => 5,
            'x' => 10,
            'l' => 50,
            'c' => 100,
            _ => return None,
        });
    }
    let mut total = 0;
    let mut previous = 0;
    for value in values.into_iter().rev() {
        if value < previous {
            total -= value;
        } else {
            total += value;
            previous = value;
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_unambiguous_numeric_and_textual_dates() {
        assert_eq!(years("2026-07-09"), Some((2026, None, false)));
        assert_eq!(years("08.09.2004"), Some((2004, None, false)));
        assert_eq!(years("9 July 2026"), Some((2026, None, false)));
        assert_eq!(years("9 juillet 2026"), Some((2026, None, false)));
        assert_eq!(years("9 июля 2026 года"), Some((2026, None, false)));
        assert_eq!(years("2020–2022"), Some((2020, Some(2022), false)));
        assert_eq!(years("415 год"), Some((415, None, false)));
        assert_eq!(years("Версия 1.2"), None);
        assert_eq!(years("Партия 2026"), None);
        assert_eq!(years("another 2026"), None);
        assert_eq!(years("September 2026"), Some((2026, None, false)));
        assert_eq!(years("415 г."), Some((415, None, false)));
    }

    #[test]
    fn reads_spelled_out_years_without_treating_durations_as_dates() {
        assert_eq!(
            spelled_year_in_quote(
                "На дворе был тысяча девятьсот девяносто девятый год, и мне было шесть лет."
            ),
            Some(1999)
        );
        assert_eq!(
            spelled_year_in_quote("В триста двенадцатом году"),
            Some(312)
        );
        assert_eq!(spelled_year_in_quote("В девяносто девятом году"), Some(99));
        assert_eq!(
            spelled_year_in_quote("В семьдесят первом году до нашей эры"),
            Some(-71)
        );
        assert_eq!(spelled_year_in_quote("через год"), None);
        assert_eq!(
            spelled_year_in_quote("полный двести первый год службы"),
            None
        );
        assert_eq!(spelled_year_in_quote("Он простоял двадцать один год"), None);
        assert_eq!(
            spelled_year_in_quote("В триста первом году, потом в триста пятом году"),
            None
        );
        assert_eq!(
            years("тысяча девятьсот девяносто девятый год"),
            Some((1999, None, false))
        );
        assert_eq!(years("nineteen ninety-nine"), Some((1999, None, false)));
        assert_eq!(
            years("two thousand and twenty-six"),
            Some((2026, None, false))
        );
        assert_eq!(
            years("две тысячи двадцать шестой"),
            Some((2026, None, false))
        );
        assert_eq!(years("пятьсот лет до нашей эры"), Some((-500, None, false)));
        assert_eq!(spelled_number("one hundred and five"), None);
        assert_eq!(years("через неделю"), None);
    }

    #[test]
    fn fictional_calendars_use_structure_without_gregorian_month_rules() {
        assert_eq!(years("17 Эрры 342 года"), Some((342, None, false)));
        assert_eq!(years("17 Актар 752"), Some((752, None, false)));
        assert_eq!(years("342 год Эпохи Пепла"), Some((342, None, false)));
        assert_eq!(years("752, Third Age"), Some((752, None, false)));
        assert_eq!(years("17.03.342"), Some((342, None, false)));
        assert_eq!(years("342.17.03"), Some((342, None, false)));
        assert_eq!(years("17–342"), None);
        assert_eq!(years("Версия 1 2026"), None);
    }

    #[test]
    fn reads_decades_centuries_and_eras_as_approximate_periods() {
        assert_eq!(years("1990s"), Some((1990, Some(1999), true)));
        assert_eq!(years("1990-е"), Some((1990, Some(1999), true)));
        assert_eq!(years("XIX век"), Some((1800, Some(1899), true)));
        assert_eq!(years("19th century"), Some((1800, Some(1899), true)));
        assert_eq!(years("V century BCE"), Some((-500, Some(-401), true)));
        assert_eq!(
            years("Около 450–440 до н.э."),
            Some((-450, Some(-440), true))
        );
    }

    #[test]
    fn spelled_out_bce_uses_negative_years() {
        assert_eq!(years("V век до нашей эры"), Some((-500, Some(-401), true)));
        assert_eq!(
            years("17 Актар 752 года до нашей эры"),
            Some((-752, None, false))
        );
    }

    #[test]
    fn unrelated_words_do_not_become_eras() {
        assert_eq!(years("average 2026"), None);
        assert_eq!(years("agent 2026"), None);
        assert_eq!(years("752, Third Age"), Some((752, None, false)));
    }

    #[test]
    fn recognizes_relative_time_without_inventing_a_duration() {
        assert_eq!(
            relative_order("за три дня до Битвы"),
            Some(RelativeOrder::Before)
        );
        assert_eq!(
            relative_order("three days after the battle"),
            Some(RelativeOrder::After)
        );
        assert_eq!(
            relative_order("la veille de la bataille"),
            Some(RelativeOrder::Before)
        );
        assert_eq!(relative_order("договор о битве"), None);
        assert_eq!(
            relative_order("avant la bataille"),
            Some(RelativeOrder::Before)
        );
        assert_eq!(
            relative_order("después de la batalla"),
            Some(RelativeOrder::After)
        );
        assert_eq!(relative_order("до и после одновременно"), None);
    }

    #[test]
    fn relative_durations_require_explicit_time_units() {
        assert_eq!(relative_order("через неделю"), Some(RelativeOrder::After));
        assert_eq!(relative_order("за неделю"), Some(RelativeOrder::Before));
        assert_eq!(relative_order("in three days"), Some(RelativeOrder::After));
        assert_eq!(
            relative_order("three days ago"),
            Some(RelativeOrder::Before)
        );
        assert_eq!(relative_order("через портал"), None);
        assert_eq!(relative_order("за столом"), None);
        assert_eq!(relative_order("in the week"), None);
    }

    #[test]
    fn only_known_real_calendars_define_a_comparable_day() {
        assert_eq!(calendar_day("9 августа 2026 года"), Some((2026, 8, 9)));
        assert_eq!(calendar_day("March 9, 2026"), Some((2026, 3, 9)));
        assert_eq!(calendar_day("2026-08-09"), Some((2026, 8, 9)));
        assert_eq!(calendar_day("13.09.2026"), Some((2026, 9, 13)));
        assert_eq!(calendar_day("2028-02-29"), Some((2028, 2, 29)));
        assert_eq!(calendar_day("2026-02-29"), None);
        assert_eq!(calendar_day("17 Актар 752 года"), None);
        assert_eq!(calendar_day("17.03.342"), None);
        assert_eq!(calendar_day("Версия 1.2.2026"), None);
    }
}

use crate::{settings::Result, view, App, ArchiveWindow, ShortcutRow};
use slint::{Model, SharedString};
use std::collections::{BTreeMap, HashSet};

const ACTIONS: [(&str, &str, &str); 11] = [
    ("save", "Сохранить текущие изменения", "Ctrl+S"),
    ("undo", "Отменить действие", "Ctrl+Z"),
    ("redo", "Повторить действие", "Ctrl+Y"),
    ("find", "Поиск", "Ctrl+F"),
    ("select", "Отметить все предложения", "Ctrl+A"),
    ("sidebar", "Свернуть или развернуть меню", "Ctrl+Shift+B"),
    ("new", "Новая запись или рукопись", "Ctrl+N"),
    ("export", "Экспорт проекта", "Ctrl+Shift+E"),
    ("bold", "Полужирный", "Ctrl+B"),
    ("italic", "Курсив", "Ctrl+I"),
    ("underline", "Подчёркнутый", "Ctrl+U"),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Chord {
    key: char,
    command: bool,
    shift: bool,
    alt: bool,
}

impl Chord {
    fn parse(text: &str) -> Option<Self> {
        let mut pieces: Vec<_> = text.split('+').map(str::trim).collect();
        let key = pieces.pop()?;
        let mut chars = key.chars();
        let key = chars.next()?.to_ascii_uppercase();
        if chars.next().is_some() || !key.is_ascii_alphanumeric() {
            return None;
        }
        let mut chord = Self {
            key,
            command: false,
            shift: false,
            alt: false,
        };
        for piece in pieces {
            let flag = match piece.to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" | "control" | "command" => &mut chord.command,
                "alt" | "option" => &mut chord.alt,
                "shift" => &mut chord.shift,
                _ => return None,
            };
            if std::mem::replace(flag, true) {
                return None;
            }
        }
        chord.command.then_some(chord)
    }

    fn label(self) -> String {
        format!(
            "Ctrl+{}{}{}",
            if self.alt { "Alt+" } else { "" },
            if self.shift { "Shift+" } else { "" },
            self.key
        )
    }
}

fn keyboard_key(event: &str) -> Option<char> {
    let mut chars = event.chars();
    let key = chars.next()?.to_lowercase().next()?;
    if chars.next().is_some() {
        return None;
    }
    if key.is_ascii_alphanumeric() {
        return Some(key.to_ascii_uppercase());
    }
    "йцукенгшщзхъфывапролджэячсмитьбюё"
        .chars()
        .position(|letter| letter == key)
        .and_then(|index| "QWERTYUIOP[]ASDFGHJKL;'ZXCVBNM,.\x60".chars().nth(index))
}

impl App {
    pub fn show_shortcuts(&self, window: &ArchiveWindow) {
        window.set_shortcut_rows(view::rows(
            ACTIONS
                .iter()
                .map(|(id, label, default)| ShortcutRow {
                    label: (*label).into(),
                    binding: self
                        .preferences
                        .shortcuts
                        .get(*id)
                        .map_or(*default, String::as_str)
                        .into(),
                })
                .collect(),
        ));
    }

    pub fn save_shortcuts(&mut self, window: &ArchiveWindow, reset: bool) -> Result<()> {
        let mut bindings = BTreeMap::new();
        let mut used = HashSet::new();
        if !reset {
            for ((id, _, _), row) in ACTIONS.iter().zip(window.get_shortcut_rows().iter()) {
                let value = row.binding.trim();
                if value.is_empty() {
                    bindings.insert((*id).into(), String::new());
                    continue;
                }
                let chord = Chord::parse(value)
                    .ok_or("Введите сочетание с Ctrl или Cmd и латинской буквой или цифрой.")?;
                if !used.insert(chord) {
                    return Err("Одно сочетание назначено нескольким действиям.".into());
                }
                bindings.insert((*id).into(), chord.label());
            }
        }
        let mut next = self.preferences.clone();
        next.shortcuts = bindings;
        self.persist(next)?;
        self.show_shortcuts(window);
        window.set_status("Горячие клавиши сохранены.".into());
        Ok(())
    }

    pub fn shortcut_action(
        &self,
        key: &str,
        command: bool,
        shift: bool,
        alt: bool,
    ) -> SharedString {
        if !command {
            return SharedString::default();
        }
        let Some(key) = keyboard_key(key) else {
            return SharedString::default();
        };
        let event = Chord {
            key,
            command,
            shift,
            alt,
        };
        ACTIONS
            .iter()
            .find(|(id, _, default)| {
                let binding = self
                    .preferences
                    .shortcuts
                    .get(*id)
                    .map_or(*default, String::as_str);
                Chord::parse(binding) == Some(event)
            })
            .map_or_else(
                || {
                    if key == 'Z'
                        && shift
                        && !alt
                        && self
                            .preferences
                            .shortcuts
                            .get("redo")
                            .is_none_or(|value| value == "Ctrl+Y")
                    {
                        "redo".into()
                    } else {
                        SharedString::default()
                    }
                },
                |(id, _, _)| (*id).into(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_latin_and_cyrillic_keyboard_positions() {
        assert_eq!(keyboard_key("Ы"), Some('S'));
        assert_eq!(keyboard_key("я"), Some('Z'));
        assert_eq!(
            Chord::parse("Cmd + shift + B"),
            Chord::parse("Ctrl+Shift+b")
        );
        assert!(Chord::parse("Alt+B").is_none());
    }
}

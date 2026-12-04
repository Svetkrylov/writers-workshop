use crate::{i18n, settings::Appearance, Item};
use slint::{Color, ModelRc, SharedString, VecModel};
use std::{
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, HashMap, HashSet},
    rc::Rc,
};
use writer_archive_core::model::{Kind, Record, RelativeOrder, World};

pub fn claim_description(claim: &writer_archive_core::analysis::Claim) -> String {
    let mut description = format!("{} — {}", claim.field, claim.value);
    if claim.status != writer_archive_core::analysis::ClaimStatus::Stated {
        description.push_str(" · ");
        description.push_str(&i18n::text(claim.status.label()));
    }
    if let Some(who) = &claim.attributed_to {
        description.push_str(&i18n::text(&format!(" · по словам {who}")));
    }
    if let Some(time) = &claim.time {
        description.push_str(&format!(" · {time}"));
    }
    description
}

#[derive(Clone, Copy)]
pub struct TypeOption<'a> {
    pub kind: Kind,
    pub custom_id: Option<&'a str>,
    pub label: &'a str,
}

impl<'a> TypeOption<'a> {
    pub fn display_label(self) -> String {
        if self.custom_id.is_some() {
            self.label.to_owned()
        } else {
            i18n::text(self.label)
        }
    }

    pub fn key(self) -> &'a str {
        type_key(self.kind, self.custom_id)
    }
}

pub fn type_key(kind: Kind, custom_id: Option<&str>) -> &str {
    custom_id.unwrap_or(kind.as_str())
}

pub fn record_types(world: &World) -> impl Iterator<Item = TypeOption<'_>> {
    Kind::ALL
        .into_iter()
        .map(|kind| TypeOption {
            kind,
            custom_id: None,
            label: kind.label(),
        })
        .chain(world.custom_record_types.iter().map(|entry| TypeOption {
            kind: entry.base_kind,
            custom_id: Some(&entry.id),
            label: &entry.name,
        }))
}

pub fn type_label(world: &World, kind: Kind, id: Option<&str>) -> String {
    id.and_then(|id| {
        world
            .custom_record_types
            .iter()
            .find(|entry| entry.id == id)
    })
    .map_or_else(|| i18n::text(kind.label()), |entry| entry.name.clone())
}

pub fn rows<T: Clone + 'static>(data: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(data)).into()
}

pub fn strings(data: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    rows(data.into_iter().map(SharedString::from).collect())
}

pub fn color(value: &str) -> Color {
    Color::from_argb_encoded(
        0xFF000000 | u32::from_str_radix(value.trim_start_matches('#'), 16).unwrap_or(0),
    )
}

pub fn hex(colour: Color) -> String {
    format!(
        "#{:02X}{:02X}{:02X}",
        colour.red(),
        colour.green(),
        colour.blue()
    )
}

pub fn tag(name: &str) -> String {
    format!("#{}", name.trim_start_matches('#'))
}

pub fn tags(names: &[String]) -> String {
    names
        .iter()
        .map(|name| tag(name))
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn kind_index(kind: Kind) -> usize {
    Kind::ALL
        .iter()
        .position(|value| *value == kind)
        .unwrap_or(0)
}

pub fn date(record: &Record, world: &World, narrative: bool) -> String {
    let timing = &record.timing;
    if narrative {
        return timing.chapter.map_or_else(
            || i18n::text("Без номера главы"),
            |chapter| i18n::text(&format!("Глава {chapter}")),
        );
    }
    if !timing.label.is_empty() {
        return timing.label.clone();
    }
    if let Some(start) = timing.year {
        let period = timing.end_year.map_or_else(
            || i18n::text(&format!("{start} г.")),
            |end| i18n::text(&format!("{start}–{end} гг.")),
        );
        return if timing.approximate {
            i18n::text(&format!("Около {period}"))
        } else {
            period
        };
    }
    if let Some(anchor) = world
        .records
        .iter()
        .find(|entry| Some(&entry.id) == timing.anchor_id.as_ref())
    {
        return format!(
            "{} «{}»",
            if timing.order == Some(RelativeOrder::Before) {
                i18n::text("До")
            } else {
                i18n::text("После")
            },
            anchor.title
        );
    }
    i18n::text("Дата неизвестна")
}

pub fn item(record: &Record, world: &World, appearance: &Appearance, narrative: bool) -> Item {
    let index = kind_index(record.kind);
    let mut description = record.summary.clone();
    for (key, value) in &record.properties {
        if !description.is_empty() {
            description.push('\n');
        }
        description.push_str(&format!("{key} — {value}"));
    }
    for fact in &record.facts {
        if !description.is_empty() {
            description.push('\n');
        }
        description.push_str(&claim_description(&fact.claim));
        if let Some(source) = world
            .sources
            .iter()
            .find(|source| source.id == fact.source_id)
        {
            description.push_str(&format!(" · {}", source.title));
        }
        for excerpt in &fact.claim.evidence {
            description.push_str(&format!("\n§{} · «{}»", excerpt.paragraph, excerpt.quote));
        }
    }
    if let Some(source) = world
        .sources
        .iter()
        .find(|source| Some(&source.id) == record.source_id.as_ref())
    {
        description.push_str(&i18n::text(&format!("\nИсточник — {}", source.title)));
        if let Some(line) = record.source_paragraph {
            description.push_str(&i18n::text(&format!(", абзац {line}")));
        }
    }
    let label = type_label(world, record.kind, record.custom_type_id.as_deref());
    let category = world
        .subcategories
        .iter()
        .find(|entry| Some(&entry.id) == record.subcategory_id.as_ref())
        .map_or_else(
            || label.to_owned(),
            |entry| format!("{label} / {}", entry.name),
        );
    Item {
        key: record.id.clone().into(),
        title: record.title.clone().into(),
        category: if record.archived {
            i18n::text(&format!("{category} · архив")).into()
        } else {
            category.into()
        },
        summary: description.into(),
        aliases: record.aliases.join(" · ").into(),
        tags: tags(&record.tags).into(),
        archived: record.archived,
        source_key: record.source_id.as_deref().unwrap_or_default().into(),
        source_paragraph: record
            .source_paragraph
            .and_then(|number| i32::try_from(number).ok())
            .unwrap_or(0),
        tint: color(&appearance.palette()[index + 7]),
        stamp: if record.kind == Kind::Event {
            date(record, world, narrative).into()
        } else {
            "".into()
        },
        ..Default::default()
    }
}

pub fn events(world: &World, narrative: bool) -> Vec<&Record> {
    let mut remaining: Vec<_> = world
        .records
        .iter()
        .filter(|record| record.kind == Kind::Event && !record.archived)
        .collect();
    if narrative {
        remaining.sort_by_key(|record| record.timing.chapter.unwrap_or(u32::MAX));
        return remaining;
    }
    let years: HashMap<_, _> = world
        .records
        .iter()
        .filter_map(|record| Some((record.id.as_str(), record.timing.year?)))
        .collect();
    remaining.sort_by_key(|record| {
        record
            .timing
            .year
            .or_else(|| {
                record
                    .timing
                    .anchor_id
                    .as_deref()
                    .and_then(|id| years.get(id).copied())
            })
            .unwrap_or(i32::MAX)
    });
    let positions: HashMap<_, _> = remaining
        .iter()
        .enumerate()
        .map(|(index, record)| (record.id.as_str(), index))
        .collect();
    let mut successors = vec![Vec::new(); remaining.len()];
    let mut pending = vec![0_u32; remaining.len()];
    for (from, to) in anchors(world) {
        if let (Some(&from), Some(&to)) = (positions.get(from), positions.get(to)) {
            successors[from].push(to);
            pending[to] += 1;
        }
    }
    let mut ready: BinaryHeap<_> = pending
        .iter()
        .enumerate()
        .filter_map(|(index, &pending)| (pending == 0).then_some(Reverse(index)))
        .collect();
    let mut emitted = vec![false; remaining.len()];
    let mut first = 0;
    let mut ordered = Vec::with_capacity(remaining.len());
    while ordered.len() < remaining.len() {
        let index = ready.pop().map_or_else(
            || {
                // Imported projects can have cycles. Use the first unplaced event to break a tie.
                while emitted[first] {
                    first += 1;
                }
                first
            },
            |Reverse(index)| index,
        );
        emitted[index] = true;
        ordered.push(remaining[index]);
        for &after in &successors[index] {
            if !emitted[after] {
                pending[after] -= 1;
                if pending[after] == 0 {
                    ready.push(Reverse(after));
                }
            }
        }
    }
    ordered
}

pub(crate) fn anchors(world: &World) -> Vec<(&str, &str)> {
    world
        .records
        .iter()
        .filter_map(|record| {
            let anchor = record.timing.anchor_id.as_deref()?;
            match record.timing.order? {
                RelativeOrder::Before => Some((record.id.as_str(), anchor)),
                RelativeOrder::After => Some((anchor, record.id.as_str())),
            }
        })
        .collect()
}

fn reachable<'a>(
    pairs: impl Iterator<Item = (&'a str, &'a str)>,
    moment: &'a str,
) -> HashSet<&'a str> {
    let mut successors = HashMap::<_, Vec<_>>::new();
    for (from, to) in pairs {
        successors.entry(from).or_default().push(to);
    }
    let mut pending = vec![moment];
    let mut seen = HashSet::new();
    while let Some(id) = pending.pop() {
        if seen.insert(id) {
            pending.extend(successors.get(id).into_iter().flatten().copied());
        }
    }
    seen
}

pub(crate) fn compare_to_event<'a>(world: &'a World, event: &'a str) -> HashMap<&'a str, Ordering> {
    let pairs = anchors(world);
    let before = reachable(pairs.iter().map(|&(from, to)| (to, from)), event);
    let after = reachable(pairs.into_iter(), event);
    let moment = world
        .records
        .iter()
        .find(|record| record.id == event)
        .map(|record| &record.timing);
    world
        .records
        .iter()
        .filter_map(|record| {
            let id = record.id.as_str();
            let order = if id == event {
                Ordering::Equal
            } else if before.contains(id) {
                Ordering::Less
            } else if after.contains(id) {
                Ordering::Greater
            } else {
                let a = &record.timing;
                let b = moment?;
                if a.approximate || b.approximate {
                    return None;
                }
                if a.end_year.or(a.year)? < b.year? {
                    Ordering::Less
                } else if b.end_year.or(b.year)? < a.year? {
                    Ordering::Greater
                } else {
                    return None;
                }
            };
            Some((id, order))
        })
        .collect()
}

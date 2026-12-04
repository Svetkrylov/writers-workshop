use crate::{view, ArchiveWindow, Item, TimelineMoment};
use serde::{Deserialize, Serialize};
use slint::Model;
use std::collections::{HashMap, HashSet};
use writer_archive_core::model::{Kind, Record, World};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Period {
    pub start: Option<String>,
    pub end: Option<String>,
}

impl Period {
    pub fn boundary_indices(&self, ordered: &[&Record]) -> (Option<usize>, Option<usize>) {
        let index =
            |id: Option<&str>| id.and_then(|id| ordered.iter().position(|event| event.id == id));
        let start = index(self.start.as_deref());
        let end = index(self.end.as_deref());
        // After reordering, keep the cutoff when the lower boundary moves past it.
        if start.zip(end).is_some_and(|(start, end)| start > end) {
            (None, end)
        } else {
            (start, end)
        }
    }

    pub fn select(&mut self, ordered: &[&Record], end: bool, index: i32) {
        let selection = usize::try_from(index)
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| ordered.get(index));
        if end {
            self.end = selection.map(|event| event.id.clone());
            if self.start.is_some() && self.boundary_indices(ordered).0.is_none() {
                self.start = None;
            }
        } else {
            self.start = selection.map(|event| event.id.clone());
            if self.start.is_some() && self.boundary_indices(ordered).0.is_none() {
                self.end = None;
            }
        }
    }

    pub fn active(&self) -> bool {
        self.start.is_some() || self.end.is_some()
    }

    pub fn filter_context(&self, mut world: World) -> World {
        if !self.active() {
            return world;
        }
        let ordered = view::events(&world, false);
        let (start, end) = self.boundary_indices(&ordered);
        if start.is_none() && end.is_none() {
            return world;
        }
        let indices: HashMap<_, _> = ordered
            .iter()
            .enumerate()
            .map(|(index, event)| (event.id.clone(), index))
            .collect();
        world.records.retain(|record| {
            record.kind != Kind::Event
                || indices
                    .get(&record.id)
                    .is_some_and(|&index| includes(index, start, end))
        });
        let records: HashSet<_> = world
            .records
            .iter()
            .map(|record| record.id.as_str())
            .collect();
        world.relations.retain(|edge| {
            let starts = edge.start_event_id.as_ref().and_then(|id| indices.get(id));
            let ends = edge.end_event_id.as_ref().and_then(|id| indices.get(id));
            records.contains(edge.source_id.as_str())
                && records.contains(edge.target_id.as_str())
                && !starts.zip(end).is_some_and(|(&index, end)| index > end)
                && !ends
                    .zip(start)
                    .is_some_and(|(&index, start)| index <= start)
        });
        world
    }
}

fn includes(index: usize, start: Option<usize>, end: Option<usize>) -> bool {
    start.is_none_or(|start| index >= start) && end.is_none_or(|end| index <= end)
}

#[derive(PartialEq, Eq, Hash)]
enum MomentKey {
    Chapter(u32),
    Time(Option<i32>, Option<i32>, bool, String),
    Separate(String),
}

fn moment(event: &Record, narrative: bool) -> MomentKey {
    let timing = &event.timing;
    if narrative {
        return timing
            .chapter
            .map_or_else(|| MomentKey::Separate(event.id.clone()), MomentKey::Chapter);
    }
    if timing.year.is_some() || !timing.label.trim().is_empty() {
        MomentKey::Time(
            timing.year,
            timing.end_year,
            timing.approximate,
            timing.label.trim().to_lowercase(),
        )
    } else {
        MomentKey::Separate(event.id.clone())
    }
}

impl crate::App {
    pub(crate) fn period(&self, project: &str) -> Period {
        self.preferences
            .timeline_periods
            .get(project)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn show_timeline(&self, window: &ArchiveWindow, world: &World, ordered: &[&Record]) {
        let (start, end) = self.period(&world.project.id).boundary_indices(ordered);
        let options: Vec<_> = ordered
            .iter()
            .map(|event| format!("{} · {}", event.title, view::date(event, world, false)))
            .collect();
        window.set_timeline_starts(view::strings(
            std::iter::once(crate::i18n::text("С начала")).chain(options.iter().cloned()),
        ));
        window.set_timeline_ends(view::strings(
            std::iter::once(crate::i18n::text("До конца")).chain(options),
        ));
        window.set_timeline_start(start.map_or(0, |index| index as i32 + 1));
        window.set_timeline_end(end.map_or(0, |index| index as i32 + 1));
        window.set_timeline_scoped(start.is_some() || end.is_some());
        let narrative = window.get_narrative();
        let visible_ids: HashSet<_> = ordered
            .iter()
            .enumerate()
            .filter(|(index, _)| includes(*index, start, end))
            .map(|(_, record)| record.id.as_str())
            .collect();
        let ordered = if narrative {
            view::events(world, true)
        } else {
            ordered.to_vec()
        };
        let visible = ordered
            .into_iter()
            .filter(|event| visible_ids.contains(event.id.as_str()));
        let mut items = Vec::new();
        let mut grouped: Vec<Vec<Item>> = Vec::new();
        let mut indices = HashMap::new();
        for event in visible {
            let item = Item {
                summary: event.summary.as_str().into(),
                ..self.pictured_item(event, world, narrative)
            };
            let index = *indices.entry(moment(event, narrative)).or_insert_with(|| {
                grouped.push(Vec::new());
                grouped.len() - 1
            });
            grouped[index].push(item.clone());
            items.push(item);
        }
        window.set_timeline(view::rows(items));
        window.set_timeline_moments(view::rows(
            grouped
                .into_iter()
                .map(|events| TimelineMoment {
                    key: events[0].key.clone(),
                    label: events[0].stamp.clone(),
                    tint: events[0].tint,
                    events: view::rows(events),
                })
                .collect(),
        ));
        self.select_timeline_moment(window, &window.get_timeline_moment());
    }

    pub(crate) fn select_timeline_moment(&self, window: &ArchiveWindow, id: &str) {
        let group = window
            .get_timeline_moments()
            .iter()
            .find(|group| group.key == id);
        window.set_timeline_moment(
            group
                .as_ref()
                .map(|group| group.key.clone())
                .unwrap_or_default(),
        );
        window.set_timeline_moment_events(group.map(|group| group.events).unwrap_or_default());
    }

    pub(crate) fn select_timeline_boundary(
        &mut self,
        window: &ArchiveWindow,
        end: bool,
        index: i32,
    ) -> crate::Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let ordered = view::events(world, false);
        let mut period = self.period(&world.project.id);
        period.select(&ordered, end, index);
        let mut next = self.preferences.clone();
        if period.active() {
            next.timeline_periods
                .insert(world.project.id.clone(), period);
        } else {
            next.timeline_periods.remove(&world.project.id);
        }
        self.persist(next)?;
        window.set_map_payload("".into());
        self.refresh(window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use writer_archive_core::model::{Project, Relation, Timing};

    #[test]
    fn limits_events_and_relationships_in_a_detached_context() {
        let record = |id: &str, kind, year| Record {
            id: id.into(),
            kind,
            custom_type_id: None,
            title: id.into(),
            summary: String::new(),
            aliases: Vec::new(),
            tags: Vec::new(),
            subcategory_id: None,
            properties: Default::default(),
            facts: Vec::new(),
            timing: Timing {
                year,
                ..Default::default()
            },
            source_id: None,
            source_paragraph: None,
            archived: false,
            updated_at: String::new(),
        };
        let link = |id: &str, start: Option<&str>, end: Option<&str>, target: &str| Relation {
            id: id.into(),
            source_id: "hero".into(),
            target_id: target.into(),
            label: id.into(),
            directed: true,
            start_event_id: start.map(str::to_owned),
            end_event_id: end.map(str::to_owned),
            end_unknown: false,
            evidence: None,
        };
        let world = World {
            project: Project {
                id: "project".into(),
                name: "World".into(),
                description: String::new(),
                sample: false,
            },
            records: vec![
                record("before", Kind::Event, Some(1)),
                record("first", Kind::Event, Some(2)),
                record("last", Kind::Event, Some(3)),
                record("later", Kind::Event, Some(4)),
                record("hero", Kind::Character, None),
                record("friend", Kind::Character, None),
            ],
            relations: vec![
                link("expired", Some("before"), Some("first"), "friend"),
                link("active", Some("first"), Some("later"), "friend"),
                link("future", Some("later"), None, "friend"),
                link("event", None, None, "later"),
            ],
            sources: Vec::new(),
            subcategories: Vec::new(),
            tags: Vec::new(),
            custom_record_types: Vec::new(),
        };
        let mut period = Period::default();
        let ordered = view::events(&world, false);
        period.select(&ordered, true, 3);
        period.select(&ordered, false, 2);
        let scoped = period.filter_context(world.clone());
        assert_eq!(
            scoped
                .records
                .iter()
                .map(|record| record.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "last", "hero", "friend"]
        );
        assert_eq!(
            scoped
                .relations
                .iter()
                .map(|link| link.id.as_str())
                .collect::<Vec<_>>(),
            ["active"]
        );
        assert_eq!(world.records.len(), 6);
        period.select(&ordered, true, 1);
        assert_eq!(period.boundary_indices(&ordered), (None, Some(0)));
        period.select(&ordered, false, 4);
        assert_eq!(period.boundary_indices(&ordered), (Some(3), None));
    }
}

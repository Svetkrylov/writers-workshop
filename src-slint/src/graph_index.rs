use crate::{graph_filters::Scope, settings::GraphPosition, view};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, VecDeque},
};
use writer_archive_core::{
    model::{Record, Relation, World},
    storage::catalog_key,
};

const MAX_NODES: usize = 72;
const MAX_EDGES: usize = 240;

pub(crate) struct Neighbourhood<'a> {
    pub nodes: Vec<(&'a Record, i32)>,
    pub edges: Vec<(&'a Relation, bool)>,
    pub truncated: bool,
}

struct Link {
    index: usize,
    from: usize,
    to: usize,
    label: String,
}

#[derive(Default)]
pub(crate) struct GraphIndex {
    records: HashMap<String, usize>,
    pub(crate) periods: HashMap<String, writer_archive_core::analysis::encyclopedia::Period>,
    roots: Vec<usize>,
    events: Vec<usize>,
    links: Vec<Link>,
    neighbours: Vec<Vec<(usize, usize)>>,
}

impl GraphIndex {
    pub fn new(world: &World) -> Self {
        let records: HashMap<_, _> = world
            .records
            .iter()
            .enumerate()
            .filter(|(_, record)| !record.archived)
            .map(|(index, record)| (record.id.clone(), index))
            .collect();
        let mut roots: Vec<_> = records.values().copied().collect();
        let card_key = |index: usize| {
            let record = &world.records[index];
            (record.title.as_str(), record.id.as_str())
        };
        roots.sort_unstable_by_key(|&index| card_key(index));
        let events = view::events(world, false)
            .iter()
            .map(|event| records[&event.id])
            .collect();
        let mut links: Vec<_> = world
            .relations
            .iter()
            .enumerate()
            .filter_map(|(index, edge)| {
                let (from, to) = (
                    *records.get(&edge.source_id)?,
                    *records.get(&edge.target_id)?,
                );
                (from != to).then(|| Link {
                    index,
                    from,
                    to,
                    label: catalog_key(&edge.label),
                })
            })
            .collect();
        links.sort_unstable_by_key(|link| {
            let edge = &world.relations[link.index];
            (
                card_key(link.from).0,
                card_key(link.to).0,
                edge.label.as_str(),
                edge.id.as_str(),
            )
        });
        let mut neighbours = vec![Vec::new(); world.records.len()];
        for (link, edge) in links.iter().enumerate() {
            neighbours[edge.from].push((edge.to, link));
            neighbours[edge.to].push((edge.from, link));
        }
        for list in &mut neighbours {
            list.sort_unstable_by_key(|&(other, link)| {
                (
                    card_key(other),
                    world.relations[links[link].index].id.as_str(),
                )
            });
        }
        Self {
            records,
            roots,
            events,
            links,
            neighbours,
            periods: HashMap::new(),
        }
    }

    pub fn events<'a>(&self, world: &'a World) -> Vec<&'a Record> {
        self.events
            .iter()
            .map(|&index| &world.records[index])
            .collect()
    }

    pub fn roots<'a>(&self, world: &'a World, scope: &Scope<'_>) -> Vec<&'a Record> {
        self.roots
            .iter()
            .map(|&index| &world.records[index])
            .filter(|record| scope.focus_allowed(record))
            .collect()
    }

    pub fn record<'a>(&self, world: &'a World, id: &str) -> Option<&'a Record> {
        self.records.get(id).map(|&index| &world.records[index])
    }

    pub fn neighbourhood<'a>(
        &self,
        world: &'a World,
        root: &'a Record,
        scope: &Scope<'_>,
        snapshot: Option<&str>,
        depth: i32,
        directional: bool,
        placements: Option<&BTreeMap<String, Option<GraphPosition>>>,
    ) -> Neighbourhood<'a> {
        let root_index = self.records[&root.id];
        let eligible: Vec<_> = world
            .records
            .iter()
            .map(|card| card.id == root.id || scope.matches_card(card))
            .collect();
        let time_order = snapshot.map(|moment| view::compare_to_event(world, moment));
        let year = snapshot
            .and_then(|id| self.record(world, id))
            .and_then(|r| r.timing.year.filter(|_| !r.timing.approximate));
        let mut results = vec![None; self.links.len()];
        let mut check_link = |index: usize| -> Option<bool> {
            *results[index].get_or_insert_with(|| {
                let link = &self.links[index];
                let edge = &world.relations[link.index];
                if !eligible[link.from]
                    || !eligible[link.to]
                    || !scope.matches_link(edge, &link.label)
                {
                    return None;
                }
                let mut uncertain = edge.end_unknown;
                if let Some(time_order) = &time_order {
                    let compare = |boundary: &str| time_order.get(boundary).copied();
                    if let Some(t) = self.periods.get(&edge.id) {
                        if let Some(y) = year {
                            if t.hidden(y) {
                                return None;
                            }
                            uncertain |= t.uncertain(y);
                        }
                        if let Some(obs) = &t.observation {
                            uncertain |= compare(obs) != Some(Ordering::Equal);
                        }
                    }
                    let start = edge
                        .start_event_id
                        .as_deref()
                        .map_or(Some(Ordering::Less), compare);
                    let end = edge
                        .end_event_id
                        .as_deref()
                        .map_or(Some(Ordering::Greater), compare);
                    if start == Some(Ordering::Greater)
                        || matches!(end, Some(Ordering::Less | Ordering::Equal))
                    {
                        return None;
                    }
                    uncertain |= start.is_none() || end.is_none();
                }
                Some(uncertain)
            })
        };
        let mut direction = HashMap::<_, u8>::new();
        if directional {
            for &(other, index) in &self.neighbours[root_index] {
                let link = &self.links[index];
                if world.relations[link.index].directed && check_link(index).is_some() {
                    *direction.entry(other).or_default() |=
                        if link.from == root_index { 1 } else { 2 };
                }
            }
        }
        let mut seen = vec![false; world.records.len()];
        seen[root_index] = true;
        let mut nodes = vec![(root_index, 0)];
        let mut pending = VecDeque::from([(root_index, 0_i32)]);
        let mut discovery = vec![false; self.links.len()];
        let mut discovery_count = 0;
        let mut truncated = false;
        while let Some((id, rank)) = pending.pop_front() {
            if rank.abs() >= depth {
                continue;
            }
            let mut candidates: Vec<_> = self.neighbours[id]
                .iter()
                .filter_map(|&(other, index)| {
                    if seen[other] {
                        return None;
                    }
                    check_link(index).map(|uncertain| (other, index, uncertain))
                })
                .collect();
            candidates.sort_by_key(|&(_, _, uncertain)| uncertain);
            for (other, index, _) in candidates {
                if seen[other] {
                    continue;
                }
                if nodes.len() == MAX_NODES {
                    truncated = true;
                    break;
                }
                seen[other] = true;
                discovery[index] = true;
                discovery_count += 1;
                let side = if rank == 0 {
                    if direction.get(&other) == Some(&1) {
                        -1
                    } else {
                        1
                    }
                } else {
                    rank.signum()
                };
                pending.push_back((other, rank + side));
                nodes.push((other, rank + side));
            }
        }
        if let Some(placements) = placements.filter(|_| scope.include_pinned()) {
            for id in placements.keys() {
                if let Some(&node) = self
                    .records
                    .get(id)
                    .filter(|&&node| eligible[node] && !seen[node])
                {
                    if nodes.len() == MAX_NODES {
                        truncated = true;
                        break;
                    }
                    seen[node] = true;
                    nodes.push((node, 0));
                }
            }
        }
        let mut visible_links = Vec::new();
        for &(node, _) in &nodes {
            visible_links.extend(self.neighbours[node].iter().filter_map(|&(other, index)| {
                if self.links[index].from != node || !seen[other] {
                    return None;
                }
                check_link(index).map(|uncertain| (index, uncertain))
            }));
        }
        visible_links.sort_unstable_by_key(|&(index, _)| index);
        let mut cross_links_left = MAX_EDGES - discovery_count;
        let edges = visible_links
            .into_iter()
            .filter_map(|(index, uncertain)| {
                if !discovery[index] {
                    if cross_links_left == 0 {
                        truncated = true;
                        return None;
                    }
                    cross_links_left -= 1;
                }
                Some((&world.relations[self.links[index].index], uncertain))
            })
            .collect();
        Neighbourhood {
            nodes: nodes
                .into_iter()
                .map(|(index, rank)| (&world.records[index], rank))
                .collect(),
            edges,
            truncated,
        }
    }
}

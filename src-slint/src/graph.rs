use crate::{
    card_media::CardMedia,
    graph_filters::{Filters, Scope},
    graph_index::{GraphIndex, Neighbourhood},
    settings::{Appearance, GraphPosition, GraphPreferences, Result, GRAPH_PALETTE_NAMES},
    view, App, ArchiveWindow, GraphBand, GraphBoard, GraphColour, GraphDisplay, GraphEdge,
    GraphFilterState, GraphNode,
};
use slint::{Color, Model, ModelRc, SharedString};
use std::collections::HashMap;
use writer_archive_core::model::{Kind, Record, Relation, World};

fn focus<'a>(
    world: &'a World,
    scope: &Scope<'_>,
    preferred: &str,
    selection: &str,
) -> Option<&'a Record> {
    let active = || {
        world
            .records
            .iter()
            .filter(|record| scope.focus_allowed(record))
    };
    active()
        .find(|record| record.id == preferred)
        .or_else(|| active().find(|record| record.id == selection))
        .or_else(|| active().find(|record| record.kind == Kind::Character))
        .or_else(|| active().next())
}

fn update_options(
    current: ModelRc<SharedString>,
    values: impl IntoIterator<Item = String>,
    set: impl FnOnce(ModelRc<SharedString>),
) {
    let values: Vec<_> = values.into_iter().collect();
    if current.row_count() != values.len()
        || !current
            .iter()
            .zip(&values)
            .all(|(old, value)| old.as_str() == value)
    {
        set(view::strings(values));
    }
}

impl App {
    pub fn show_graph_display(&self, window: &ArchiveWindow) {
        let prefs = &self.preferences.graph;
        window.set_graph_display(GraphDisplay {
            cards: prefs.cards,
            directional: prefs.directional,
            incoming_on_right: prefs.incoming_on_right,
            depth: prefs.depth,
            zoom: prefs.zoom,
            min_zoom: GraphPreferences::MIN_ZOOM,
            max_zoom: GraphPreferences::MAX_ZOOM,
            wheel_zoom: prefs.wheel_zoom,
            grid: prefs.grid,
            labels: prefs.labels,
            adaptive_spacing: prefs.adaptive_spacing,
            layer_layout: prefs.layer_layout,
            horizontal_gap: prefs.horizontal_gap,
            vertical_gap: prefs.vertical_gap,
            card_width: prefs.card_width,
            card_height: prefs.card_height,
        });
        self.show_graph_palette(window);
    }

    pub fn show_graph_palette(&self, window: &ArchiveWindow) {
        window.set_graph_palette_names(view::strings(GRAPH_PALETTE_NAMES.map(crate::i18n::text)));
    }

    pub fn refresh_graph(&self, window: &ArchiveWindow, world: &World, ordered: &[&Record]) {
        let (world, graph_index, projected) = if let Some((w, idx)) = &self.library.projected {
            (w, idx, Some(idx.events(w)))
        } else {
            (world, &self.graph_index, None)
        };
        let ordered = projected.as_deref().unwrap_or(ordered);
        let prefs = &self.preferences.graph;
        window.set_graph_palette(view::rows(palette(prefs, self.appearance.is_dark())));
        update_options(
            window.get_graph_times(),
            std::iter::once(crate::i18n::text("Все состояния")).chain(
                ordered.iter().map(|record| {
                    format!("{} · {}", record.title, view::date(record, world, false))
                }),
            ),
            |values| window.set_graph_times(values),
        );
        let moment = self
            .graph_moment
            .as_ref()
            .and_then(|id| ordered.iter().position(|event| event.id == *id));
        window.set_graph_time_index(moment.map_or(0, |index| index as i32 + 1));
        let scope = self.graph_filters.scope(ordered);
        let (filters, bounds) = self.graph_filters.controls(world, ordered);
        let tags = self.graph_filters.tags(world);
        let previous_tags = window.get_graph_filter_tags();
        if previous_tags.row_count() != tags.len()
            || previous_tags
                .iter()
                .zip(&tags)
                .any(|(old, new)| old.name != new.name)
        {
            window.set_graph_filter_tags(view::rows(tags));
        } else {
            for (index, tag) in tags.into_iter().enumerate() {
                if previous_tags
                    .row_data(index)
                    .is_some_and(|old| old.assigned != tag.assigned)
                {
                    previous_tags.set_row_data(index, tag);
                }
            }
        }
        update_options(window.get_graph_filter_bounds(), bounds, |values| {
            window.set_graph_filter_bounds(values)
        });
        window.set_graph_filters(filters);
        let roots = graph_index.roots(world, &scope);
        update_options(
            window.get_graph_roots(),
            roots.iter().map(|record| {
                format!(
                    "{} · {}",
                    record.title,
                    view::type_label(world, record.kind, record.custom_type_id.as_deref())
                )
            }),
            |values| window.set_graph_roots(values),
        );
        let Some(root) = focus(world, &scope, &self.graph_focus, &self.selection) else {
            window.set_graph_root_index(-1);
            window.set_graph_edge_index(-1);
            window.set_graph_board(GraphBoard::default());
            return;
        };
        window.set_graph_root_index(
            roots
                .iter()
                .position(|entry| entry.id == root.id)
                .map_or(-1, |index| index as i32),
        );
        let previous = window.get_graph_board();
        let old_edge = usize::try_from(window.get_graph_edge_index())
            .ok()
            .and_then(|index| previous.edges.row_data(index));
        let next = board(
            world,
            graph_index,
            &self.appearance,
            prefs,
            root,
            &scope,
            moment.map(|index| ordered[index].id.as_str()),
            &self.card_media,
        );
        let edge_index = old_edge
            .and_then(|previous| next.edges.iter().position(|edge| edge.key == previous.key))
            .map_or_else(
                || if next.edges.row_count() == 0 { -1 } else { 0 },
                |index| index as i32,
            );
        window.set_graph_board(next);
        window.set_graph_edge_index(edge_index);
    }

    pub fn save_graph_display(&mut self, window: &ArchiveWindow) -> Result<()> {
        let display = window.get_graph_display();
        let mut next = self.preferences.clone();
        let graph = &mut next.graph;
        graph.cards = display.cards;
        graph.directional = display.directional;
        graph.incoming_on_right = display.incoming_on_right;
        graph.depth = display.depth;
        graph.zoom = display.zoom;
        graph.wheel_zoom = display.wheel_zoom;
        graph.grid = display.grid;
        graph.labels = display.labels;
        graph.adaptive_spacing = display.adaptive_spacing;
        graph.layer_layout = display.layer_layout;
        graph.horizontal_gap = display.horizontal_gap;
        graph.vertical_gap = display.vertical_gap;
        graph.card_width = display.card_width;
        graph.card_height = display.card_height;
        graph.normalize();
        self.persist(next)?;
        self.show_graph_display(window);
        self.update_graph(window)
    }

    pub(crate) fn update_graph(&self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        self.refresh_graph(window, world, &self.graph_index.events(world));
        Ok(())
    }

    pub fn save_graph_zoom(&mut self, window: &ArchiveWindow) -> Result<()> {
        let zoom = window
            .get_graph_display()
            .zoom
            .clamp(GraphPreferences::MIN_ZOOM, GraphPreferences::MAX_ZOOM);
        if self.preferences.graph.zoom != zoom {
            let mut next = self.preferences.clone();
            next.graph.zoom = zoom;
            self.persist(next)?;
        }
        Ok(())
    }

    pub fn select_graph_root(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let (world, graph_index) = self.graph_data()?;
        let ordered = graph_index.events(world);
        let scope = self.graph_filters.scope(&ordered);
        let roots = graph_index.roots(world, &scope);
        self.graph_focus = roots
            .get(index as usize)
            .ok_or("Карточка не найдена.")?
            .id
            .clone();
        self.update_graph(window)
    }

    pub fn set_graph_filters(
        &mut self,
        window: &ArchiveWindow,
        controls: GraphFilterState,
    ) -> Result<()> {
        let (world, graph_index) = self
            .library
            .projected
            .as_ref()
            .map(|(w, i)| (w, i))
            .unwrap_or((
                self.world.as_ref().ok_or("Откройте проект.")?,
                &self.graph_index,
            ));
        let ordered = graph_index.events(world);
        self.graph_filters.apply(&ordered, controls);
        self.refresh_graph(window, world, &ordered);
        Ok(())
    }

    pub fn set_graph_tag(
        &mut self,
        window: &ArchiveWindow,
        name: &str,
        checked: bool,
    ) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        if world.tags.iter().any(|tag| tag == name) {
            self.graph_filters.set_tag(name, checked);
        }
        self.update_graph(window)
    }

    pub fn reset_graph_filters(&mut self, window: &ArchiveWindow) -> Result<()> {
        self.graph_filters = Filters::default();
        window.set_world_year("".into());
        window.set_world_chapter(0);
        window.set_world_unknown(true);
        window.set_world_status_filter(0);
        window.set_world_origin(0);
        self.apply_world_cut(window)?;
        self.update_graph(window)
    }

    pub fn focus_graph_node(&mut self, window: &ArchiveWindow, id: &str) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let record = world
            .records
            .iter()
            .find(|record| record.id == id && !record.archived)
            .ok_or("Карточка не найдена.")?;
        self.graph_focus = record.id.clone();
        self.update_graph(window)
    }

    pub fn select_graph_moment(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let (world, graph_index) = self.graph_data()?;
        self.graph_moment = index
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| {
                graph_index
                    .events(world)
                    .get(index)
                    .map(|event| event.id.clone())
            });
        self.update_graph(window)
    }

    pub fn set_graph_colour(
        &mut self,
        window: &ArchiveWindow,
        index: i32,
        colour: &str,
    ) -> Result<()> {
        let mut next = self.preferences.clone();
        next.graph
            .set_colour(self.appearance.is_dark(), index as usize, colour.trim())?;
        self.persist(next)?;
        self.update_graph(window)
    }

    pub fn set_graph_card_colour(&mut self, window: &ArchiveWindow, colour: &str) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let root = window.get_graph_board().root;
        if root.is_empty() {
            return Err("Выберите карточку.".into());
        }
        let mut next = self.preferences.clone();
        let colour = colour.trim();
        next.graph.set_card_colour(
            &world.project.id,
            root.as_str(),
            (!colour.is_empty()).then_some(colour),
        )?;
        self.persist(next)?;
        self.update_graph(window)
    }

    pub fn reset_graph_palette(&mut self, window: &ArchiveWindow) -> Result<()> {
        let mut next = self.preferences.clone();
        next.graph.reset_palette(self.appearance.is_dark());
        self.persist(next)?;
        self.update_graph(window)
    }

    pub fn begin_graph_link(
        &mut self,
        window: &ArchiveWindow,
        source: &str,
        target: &str,
    ) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        if source == target
            || [source, target].into_iter().any(|id| {
                !world
                    .records
                    .iter()
                    .any(|record| record.id == id && !record.archived)
            })
        {
            return Err("Выберите две разные карточки.".into());
        }
        self.selection = source.to_owned();
        self.begin(window, 4)?;
        if let Some(index) = self.targets.iter().position(|id| id == target) {
            window.set_relation_target_index(index as i32);
        }
        Ok(())
    }

    pub fn pin_graph_card(&mut self, window: &ArchiveWindow, index: i32) -> Result<()> {
        let (world, graph_index) = self.graph_data()?;
        let ordered = graph_index.events(world);
        let scope = self.graph_filters.scope(&ordered);
        let records = graph_index.roots(world, &scope);
        let record = records.get(index as usize).ok_or("Карточка не найдена.")?;
        let mut next = self.preferences.clone();
        next.graph.pin(&world.project.id, &record.id);
        self.persist(next)?;
        self.update_graph(window)
    }

    pub fn reset_graph_positions(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let mut next = self.preferences.clone();
        next.graph.clear_placements(&world.project.id);
        self.persist(next)?;
        self.update_graph(window)
    }

    pub fn move_graph_card(
        &mut self,
        window: &ArchiveWindow,
        id: &str,
        x: f32,
        y: f32,
        commit: bool,
    ) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let mut shown = window.get_graph_board();
        let Some((index, mut dragged)) = shown
            .nodes
            .iter()
            .enumerate()
            .find(|(_, node)| node.key == id)
        else {
            return Ok(());
        };
        if !x.is_finite() || !y.is_finite() {
            return Ok(());
        }
        let root = world
            .records
            .iter()
            .find(|record| record.id == shown.root.as_str())
            .ok_or("Выберите карточку.")?;
        let (min_x, min_y) = if self.preferences.graph.directional {
            (-20_000.0, -20_000.0)
        } else {
            (24.0, 28.0)
        };
        let position = GraphPosition {
            x: x.clamp(min_x, 20_000.0),
            y: y.clamp(min_y, 20_000.0),
        };
        if commit {
            let mut next = self.preferences.clone();
            let position = next.graph.orient_position(position, dragged.width);
            next.graph
                .move_card(&world.project.id, &root.id, id, position);
            if let Err(error) = self.persist(next) {
                self.update_graph(window)?;
                return Err(error);
            }
            return self.update_graph(window);
        }
        if dragged.x == position.x && dragged.y == position.y {
            return Ok(());
        }
        dragged.x = position.x;
        dragged.y = position.y;
        shown.nodes.set_row_data(index, dragged.clone());
        move_wires(&mut shown, &dragged, &self.preferences.graph);
        window.set_graph_board(shown);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
}

struct Curve {
    start: Point,
    end: Point,
    from_control: Point,
    to_control: Point,
}

impl Curve {
    fn between(from: Point, to: Point, half_width: f32, spread: f32) -> Self {
        let same_column = (from.x - to.x).abs() < 2.0 * half_width + 16.0;
        let side = if from.x <= to.x { 1.0 } else { -1.0 };
        let to_side = if same_column { side } else { -side };
        let start = Point {
            x: from.x + side * half_width,
            y: from.y,
        };
        let end = Point {
            x: to.x + to_side * half_width,
            y: to.y,
        };
        let distance = if same_column {
            82.0 + (spread * 0.45).clamp(-12.0, 12.0)
        } else {
            (end.x - start.x).abs() * 0.46
        };
        Self {
            start,
            end,
            from_control: Point {
                x: start.x + side * distance,
                y: start.y + spread,
            },
            to_control: Point {
                x: end.x + to_side * distance,
                y: end.y + spread,
            },
        }
    }

    fn middle(&self) -> Point {
        let Self {
            start,
            end,
            from_control: a,
            to_control: b,
        } = *self;
        Point {
            x: (start.x + 3.0 * a.x + 3.0 * b.x + end.x) / 8.0,
            y: (start.y + 3.0 * a.y + 3.0 * b.y + end.y) / 8.0,
        }
    }

    fn edge(self, directed: bool, label: Point) -> GraphEdge {
        let middle = self.middle();
        let Self {
            start,
            end,
            from_control: a,
            to_control: b,
        } = self;
        let half = |a: Point, b: Point| Point {
            x: (a.x + b.x) / 2.0,
            y: (a.y + b.y) / 2.0,
        };
        let shift = |point: Point| Point {
            x: point.x + label.x - middle.x,
            y: point.y + label.y - middle.y,
        };
        let first = half(start, a);
        let last = half(end, b);
        let inner = half(a, b);
        let joins = [shift(half(first, inner)), shift(half(inner, last))];
        let points = [start, end, a, b, label, joins[0], joins[1]];
        let left = points
            .iter()
            .map(|p| p.x)
            .reduce(f32::min)
            .unwrap_or_default()
            - 12.0;
        let top = points
            .iter()
            .map(|p| p.y)
            .reduce(f32::min)
            .unwrap_or_default()
            - 12.0;
        let right = points
            .iter()
            .map(|p| p.x)
            .reduce(f32::max)
            .unwrap_or_default()
            + 12.0;
        let bottom = points
            .iter()
            .map(|p| p.y)
            .reduce(f32::max)
            .unwrap_or_default()
            + 12.0;
        let coords = |p: Point| format!("{:.1} {:.1}", p.x - left, p.y - top);
        let command = if label.x == middle.x && label.y == middle.y {
            format!(
                "M {} C {} {} {}",
                coords(start),
                coords(a),
                coords(b),
                coords(end)
            )
        } else {
            format!(
                "M {} C {} {} {} C {} {} {}",
                coords(start),
                coords(first),
                coords(joins[0]),
                coords(label),
                coords(joins[1]),
                coords(last),
                coords(end)
            )
        };
        let arrow = if directed {
            let dx = end.x - b.x;
            let dy = end.y - b.y;
            let length = dx.hypot(dy).max(1.0);
            let along = Point {
                x: dx / length,
                y: dy / length,
            };
            let tail = |side: f32| Point {
                x: end.x - 12.0 * along.x - side * 5.0 * along.y,
                y: end.y - 12.0 * along.y + side * 5.0 * along.x,
            };
            format!(
                "M {} L {} L {}",
                coords(tail(-1.0)),
                coords(end),
                coords(tail(1.0))
            )
        } else {
            String::new()
        };
        GraphEdge {
            command: command.into(),
            arrow: arrow.into(),
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
            label_x: label.x,
            label_y: label.y,
            ..Default::default()
        }
    }
}

struct Rect {
    centre: Point,
    width: f32,
    height: f32,
}

impl Rect {
    fn card(node: &GraphNode) -> Self {
        Self {
            centre: Point {
                x: node.x + node.width / 2.0,
                y: node.y + node.height / 2.0,
            },
            width: node.width,
            height: node.height,
        }
    }

    fn label(edge: &GraphEdge) -> Self {
        Self {
            centre: Point {
                x: edge.label_x,
                y: edge.label_y,
            },
            width: edge.label_width,
            height: edge.label_height,
        }
    }
}

fn route_wire(
    mut edge: GraphEdge,
    from: Point,
    to: Point,
    width: f32,
    prefs: &GraphPreferences,
    occupied: &mut Vec<Rect>,
) -> GraphEdge {
    let curve = Curve::between(from, to, width / 2.0, edge.spread);
    let text_width = label_text_width(&edge.label) + if edge.uncertain { 12.8 } else { 0.0 };
    let natural = (text_width + 16.0).clamp(54.0, 445.0);
    let gap = (to.x - from.x).abs() - width;
    let label_width = if gap >= 70.0 {
        natural.min(gap - 12.0)
    } else {
        natural
    };
    let lines = (text_width / (label_width - 12.0)).ceil().max(1.0);
    let mut label = Rect {
        centre: curve.middle(),
        width: label_width,
        height: 6.0 + lines * 14.0,
    };
    if prefs.labels {
        if prefs.adaptive_spacing && (from.x - to.x).abs() < width + 16.0 {
            let beside = from.x.max(to.x) + width / 2.0 + label.width / 2.0 + 8.0;
            label.centre.x = label.centre.x.max(beside);
        }
        place_label(&mut label, occupied, prefs.directional);
    }
    let path = curve.edge(edge.directed, label.centre);
    edge.command = path.command;
    edge.arrow = path.arrow;
    edge.x = path.x;
    edge.y = path.y;
    edge.width = path.width;
    edge.height = path.height;
    edge.label_x = path.label_x;
    edge.label_y = path.label_y;
    edge.label_width = label.width;
    edge.label_height = label.height;
    if prefs.labels {
        occupied.push(label);
    }
    edge
}

fn move_wires(board: &mut GraphBoard, dragged: &GraphNode, prefs: &GraphPreferences) {
    let nodes: Vec<_> = board.nodes.iter().collect();
    let centres: HashMap<_, _> = nodes
        .iter()
        .map(|node| (node.key.as_str(), Rect::card(node).centre))
        .collect();
    let incident = |edge: &GraphEdge| edge.from_key == dragged.key || edge.to_key == dragged.key;
    let edges: Vec<_> = board.edges.iter().collect();
    let mut occupied: Vec<_> = nodes.iter().map(Rect::card).collect();
    if prefs.labels {
        occupied.extend(edges.iter().filter(|edge| !incident(edge)).map(Rect::label));
    }
    let mut right = (board.left + board.width).max(dragged.x + dragged.width + 26.0);
    let mut bottom = (board.top + board.height).max(dragged.y + dragged.height + 34.0);
    if prefs.directional {
        board.left = board.left.min(dragged.x - 24.0);
        board.top = board.top.min(dragged.y - 28.0);
    }
    if dragged.focused {
        let centre = Rect::card(dragged).centre;
        board.focus_x = centre.x;
        board.focus_y = centre.y;
    }
    for (index, edge) in edges
        .into_iter()
        .enumerate()
        .filter(|(_, edge)| incident(edge))
    {
        let from = centres[edge.from_key.as_str()];
        let to = centres[edge.to_key.as_str()];
        let wire = route_wire(edge, from, to, dragged.width, prefs, &mut occupied);
        let label = Rect::label(&wire);
        if prefs.directional {
            board.left = board
                .left
                .min(wire.x - 10.0)
                .min(label.centre.x - label.width / 2.0 - 4.0);
            board.top = board
                .top
                .min(wire.y - 12.0)
                .min(label.centre.y - label.height / 2.0 - 4.0);
        }
        right = right
            .max(wire.x + wire.width + 10.0)
            .max(label.centre.x + label.width / 2.0 + 4.0);
        bottom = bottom
            .max(wire.y + wire.height + 12.0)
            .max(label.centre.y + label.height / 2.0 + 4.0);
        board.edges.set_row_data(index, wire);
    }
    board.width = right - board.left;
    board.height = bottom - board.top;
}

fn place_label(label: &mut Rect, occupied: &[Rect], directional: bool) {
    const CLEARANCE: f32 = 7.0;
    let min_y = if directional {
        f32::NEG_INFINITY
    } else {
        label.height / 2.0 + 2.0
    };
    if !directional {
        label.centre.x = label.centre.x.max(label.width / 2.0 + 2.0);
        label.centre.y = label.centre.y.max(min_y);
    }
    let mut blocked: Vec<_> = occupied
        .iter()
        .filter(|rect| {
            (rect.centre.x - label.centre.x).abs() < (rect.width + label.width) / 2.0 + CLEARANCE
        })
        .map(|rect| {
            let radius = (rect.height + label.height) / 2.0 + CLEARANCE;
            (rect.centre.y - radius, rect.centre.y + radius)
        })
        .collect();
    blocked.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (from, to) in blocked {
        match merged.last_mut() {
            Some(last) if from < last.1 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    if let Some((from, to)) = merged
        .into_iter()
        .find(|&(from, to)| from < label.centre.y && label.centre.y < to)
    {
        label.centre.y = if from >= min_y && label.centre.y - from <= to - label.centre.y {
            from
        } else {
            to
        };
    }
}

const COLUMNS: usize = (2 * GraphPreferences::MAX_DEPTH + 1) as usize;
const CENTRE: usize = GraphPreferences::MAX_DEPTH as usize;

fn column(rank: i32) -> usize {
    (rank + GraphPreferences::MAX_DEPTH) as usize
}

struct LayerGeometry {
    counts: [usize; COLUMNS],
    centres: [f32; COLUMNS],
    pitches: [f32; COLUMNS],
    lanes: [usize; COLUMNS],
    inner_pitch: f32,
}

impl LayerGeometry {
    fn width(&self, layer: usize, card: f32) -> f32 {
        card + (self.lanes[layer] - 1) as f32 * self.inner_pitch
    }

    fn position(
        &self,
        layer: usize,
        slot: usize,
        card: (f32, f32),
        id: &str,
        prefs: &GraphPreferences,
    ) -> GraphPosition {
        let (width, height) = card;
        let lanes = self.lanes[layer];
        let rows = self.counts[layer].div_ceil(lanes);
        let pitch_y = self.pitches[layer];
        let lane = slot % lanes;
        let mut dx = lane as f32 * self.inner_pitch - self.width(layer, width) / 2.0;
        let mut dy = (slot / lanes) as f32 * pitch_y;
        if lanes > 1 {
            if prefs.layer_layout == 2 && lane % 2 == 1 {
                dy += pitch_y / 2.0;
            } else if prefs.layer_layout == 3 {
                let seed = id.bytes().fold(2_166_136_261_u32, |hash, byte| {
                    (hash ^ u32::from(byte)).wrapping_mul(16_777_619)
                });
                dx += (seed % 33) as f32 - 16.0;
                dy += (seed / 33 % 33) as f32 - 16.0;
            }
        }
        if prefs.directional {
            let stagger = if prefs.layer_layout == 2 && lanes > 1 {
                pitch_y / 4.0
            } else {
                0.0
            };
            let centre = if layer == CENTRE {
                0.0
            } else {
                (rows - 1) as f32 * pitch_y / 2.0 + stagger
            };
            GraphPosition {
                x: self.centres[layer] + dx,
                y: dy - centre - height / 2.0,
            }
        } else {
            let max_rows = self
                .counts
                .iter()
                .zip(self.lanes)
                .map(|(&count, lanes)| count.div_ceil(lanes))
                .max()
                .unwrap_or(1);
            let leading = (max_rows - rows).min(2) as f32 * pitch_y / 2.0;
            GraphPosition {
                x: 24.0 + width / 2.0 + self.centres[layer] + dx,
                y: 28.0
                    + leading
                    + dy
                    + if prefs.layer_layout == 3 && lanes > 1 {
                        16.0
                    } else {
                        0.0
                    },
            }
        }
    }
}

fn spacing(
    graph: &Neighbourhood<'_>,
    prefs: &GraphPreferences,
    width: f32,
    height: f32,
) -> LayerGeometry {
    let mut counts = [0_usize; COLUMNS];
    let mut columns = HashMap::new();
    for (record, rank) in &graph.nodes {
        let column = column(*rank);
        counts[column] += 1;
        columns.insert(record.id.as_str(), column);
    }
    let mut gaps = [prefs.horizontal_gap as f32; COLUMNS - 1];
    let mut rows = [height + prefs.vertical_gap as f32; COLUMNS];
    if prefs.adaptive_spacing && prefs.labels {
        let mut crossings = [0_u32; COLUMNS - 1];
        let mut incidence = [0_usize; COLUMNS];
        for (edge, uncertain) in &graph.edges {
            let from = columns[edge.source_id.as_str()];
            let to = columns[edge.target_id.as_str()];
            incidence[from] += 1;
            if from != to {
                incidence[to] += 1;
            }
            let label = if *uncertain {
                format!("? {}", edge.label)
            } else {
                edge.label.clone()
            };
            for gap in from.min(to)..from.max(to) {
                crossings[gap] += 1;
                gaps[gap] = gaps[gap].max(label_width(&label) + 26.0);
            }
        }
        for (gap, crossings) in gaps.iter_mut().zip(crossings) {
            *gap += ((crossings.saturating_sub(1) as f32).sqrt() * 10.0).min(160.0);
        }
        for i in 0..COLUMNS {
            let density = (counts[i].saturating_sub(1) as f32).sqrt() * 8.0
                + (incidence[i].saturating_sub(counts[i]) as f32).sqrt() * 5.0;
            rows[i] = rows[i].max(height + 26.0 + density.min(128.0));
        }
    }
    let mut lanes = [1; COLUMNS];
    let inner_pitch = width + if prefs.layer_layout == 3 { 100.0 } else { 72.0 };
    if prefs.layer_layout != 0 {
        for i in 0..COLUMNS {
            if i != CENTRE {
                lanes[i] = counts[i].div_ceil(6).clamp(1, 4);
                if lanes[i] > 1 && prefs.layer_layout == 3 {
                    rows[i] = rows[i].max(height + 48.0);
                }
            }
        }
    }
    let advance = |i| width + (lanes[i] + lanes[i + 1] - 2) as f32 * inner_pitch / 2.0 + gaps[i];
    let mut centres = [0.0; COLUMNS];
    for i in CENTRE..COLUMNS - 1 {
        centres[i + 1] = centres[i] + advance(i);
    }
    for i in (0..CENTRE).rev() {
        centres[i] = centres[i + 1] - advance(i);
    }
    LayerGeometry {
        counts,
        centres,
        pitches: rows,
        lanes,
        inner_pitch,
    }
}

fn single_line(text: &str, limit: usize) -> String {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((end, _)) = cleaned.char_indices().nth(limit) {
        format!("{}…", &cleaned[..end])
    } else {
        cleaned
    }
}

fn label_text_width(label: &str) -> f32 {
    label
        .chars()
        .map(|ch| if ch.is_ascii() { 6.4 } else { 8.5 })
        .sum()
}

fn label_width(label: &str) -> f32 {
    (label_text_width(label) + 16.0).clamp(54.0, 445.0)
}

fn ink(background: Color) -> Color {
    let linear = |value: u8| {
        let s = f32::from(value) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * linear(background.red())
        + 0.7152 * linear(background.green())
        + 0.0722 * linear(background.blue());
    Color::from_argb_encoded(if luminance > 0.179 {
        0xFF10181D
    } else {
        0xFFFFFFFF
    })
}

pub fn palette(preferences: &GraphPreferences, dark: bool) -> Vec<GraphColour> {
    preferences
        .palette(dark)
        .into_iter()
        .map(|hex| GraphColour {
            hex: hex.into(),
            colour: view::color(hex),
        })
        .collect()
}

fn board(
    world: &World,
    index: &GraphIndex,
    appearance: &Appearance,
    prefs: &GraphPreferences,
    root: &Record,
    scope: &Scope<'_>,
    snapshot: Option<&str>,
    media: &CardMedia,
) -> GraphBoard {
    let placements = prefs.placements(&world.project.id);
    let graph = index.neighbourhood(
        world,
        root,
        scope,
        snapshot,
        prefs.depth,
        prefs.directional,
        placements,
    );
    let (width, height) = if prefs.cards {
        (prefs.card_width as f32, prefs.card_height as f32)
    } else {
        (154.0, 38.0)
    };
    let layers = spacing(&graph, prefs, width, height);
    let mut band_limits = [(f32::INFINITY, f32::NEG_INFINITY); COLUMNS];
    let mut slots = [0; COLUMNS];
    let mut positions = HashMap::new();
    let mut nodes = Vec::with_capacity(graph.nodes.len());
    let mut extent_width = 0.0_f32;
    let mut extent_height = 0.0_f32;
    let mut left = 0.0_f32;
    let mut top = 0.0_f32;
    let mut focus_point = Point { x: 0.0, y: 0.0 };
    for (record, rank) in graph.nodes {
        let index = column(rank);
        let row = slots[index];
        slots[index] += 1;
        let automatic = layers.position(index, row, (width, height), &record.id, prefs);
        band_limits[index].0 = band_limits[index].0.min(automatic.y - 28.0);
        band_limits[index].1 = band_limits[index].1.max(automatic.y + height + 12.0);
        let position = prefs.orient_position(
            prefs
                .position(&world.project.id, &root.id, &record.id)
                .unwrap_or(automatic),
            width,
        );
        let point = Point {
            x: position.x + width / 2.0,
            y: position.y + height / 2.0,
        };
        if record.id == root.id {
            focus_point = point;
        }
        if prefs.directional {
            left = left.min(position.x - 24.0);
            top = top.min(position.y - 28.0);
        }
        extent_width = extent_width.max(point.x + width / 2.0 + 26.0);
        extent_height = extent_height.max(point.y + height / 2.0 + 34.0);
        positions.insert(record.id.as_str(), (point, record.title.as_str()));
        let colour = prefs
            .card_colour(&world.project.id, &record.id)
            .unwrap_or(appearance.palette()[7 + view::kind_index(record.kind)]);
        let tint = view::color(colour);
        let summary = if record.summary.trim().is_empty() {
            record
                .facts
                .first()
                .map_or("", |fact| fact.claim.value.as_str())
        } else {
            &record.summary
        };
        nodes.push(GraphNode {
            key: record.id.as_str().into(),
            title: record.title.as_str().into(),
            kind: view::type_label(world, record.kind, record.custom_type_id.as_deref()).into(),
            summary: single_line(summary, 156).into(),
            tags: single_line(&view::tags(&record.tags), 95).into(),
            x: point.x - width / 2.0,
            y: point.y - height / 2.0,
            width,
            height,
            tint,
            header_ink: ink(tint),
            focused: record.id == root.id,
            picture: media.cover(&record.id),
        });
    }
    let mut seen_pairs = HashMap::new();
    let mut pair_counts = HashMap::new();
    fn pair(edge: &Relation) -> (&str, &str) {
        let from = edge.source_id.as_str();
        let to = edge.target_id.as_str();
        if from <= to {
            (from, to)
        } else {
            (to, from)
        }
    }
    for (edge, _) in &graph.edges {
        *pair_counts.entry(pair(edge)).or_insert(0_u32) += 1;
    }
    let event_title = |event: Option<&str>| {
        event
            .and_then(|id| index.record(world, id))
            .map_or("", |record| record.title.as_str())
    };
    let mut edges = Vec::with_capacity(graph.edges.len());
    let mut names = Vec::with_capacity(graph.edges.len());
    let mut occupied: Vec<_> = positions
        .values()
        .map(|&(centre, _)| Rect {
            centre,
            width,
            height,
        })
        .collect();
    for (edge, uncertain) in graph.edges {
        let pair = pair(edge);
        let lane = seen_pairs.entry(pair).or_insert(0_u32);
        let gap = if prefs.adaptive_spacing && prefs.labels {
            36.0
        } else {
            (26.0_f32).min(150.0 / pair_counts[&pair] as f32)
        };
        let spread = (*lane as f32 - (pair_counts[&pair] - 1) as f32 / 2.0) * gap;
        *lane += 1;
        let (from, from_name) = positions[edge.source_id.as_str()];
        let (to, to_name) = positions[edge.target_id.as_str()];
        let mut wire = route_wire(
            GraphEdge {
                key: edge.id.as_str().into(),
                from_key: edge.source_id.as_str().into(),
                to_key: edge.target_id.as_str().into(),
                directed: edge.directed,
                uncertain,
                spread,
                label: single_line(&edge.label, 80).into(),
                ..Default::default()
            },
            from,
            to,
            width,
            prefs,
            &mut occupied,
        );
        if prefs.directional {
            left = left
                .min(wire.x - 10.0)
                .min(wire.label_x - wire.label_width / 2.0 - 4.0);
            top = top
                .min(wire.y - 12.0)
                .min(wire.label_y - wire.label_height / 2.0 - 4.0);
        }
        extent_width = extent_width
            .max(wire.x + wire.width + 10.0)
            .max(wire.label_x + wire.label_width / 2.0 + 4.0);
        extent_height = extent_height
            .max(wire.y + wire.height + 12.0)
            .max(wire.label_y + wire.label_height / 2.0 + 4.0);
        let heading = format!(
            "{from_name} {} {to_name} · {}",
            if edge.directed { "→" } else { "↔" },
            edge.label
        );
        names.push(heading.clone());
        wire.heading = heading.into();
        let start = event_title(edge.start_event_id.as_deref());
        let finish = event_title(edge.end_event_id.as_deref());
        wire.period = format!(
            "Начало · {}   Окончание · {}{}",
            if start.is_empty() {
                crate::i18n::text("не указано")
            } else {
                start.to_owned()
            },
            if !finish.is_empty() {
                finish.to_owned()
            } else if edge.end_unknown {
                crate::i18n::text("не установлено")
            } else {
                crate::i18n::text("без отметки конца")
            },
            if uncertain && snapshot.is_some() {
                crate::i18n::text("   На выбранный момент период неясен")
            } else {
                String::new()
            }
        )
        .into();
        if let Some(period) = index.periods.get(&edge.id) {
            let label = period.label();
            let at = event_title(period.observation.as_deref());
            if !label.is_empty() {
                wire.period = label.into();
            }
            if !at.is_empty() {
                wire.period = format!(
                    "{} · {} · {}",
                    wire.period,
                    crate::i18n::text("Наблюдение"),
                    at
                )
                .into();
            }
        }
        if let Some(evidence) = &edge.evidence {
            if world
                .sources
                .iter()
                .any(|source| source.id == evidence.source_id)
            {
                wire.source_key = evidence.source_id.as_str().into();
                wire.source_paragraph = i32::try_from(evidence.paragraph).unwrap_or_default();
            }
        }
        edges.push(wire);
    }
    let [background, grid, surface, edge, uncertain, focused_edge] =
        prefs.palette(appearance.is_dark()).map(view::color);
    let total = if graph.truncated {
        crate::i18n::text(" · показана часть связей и карточек")
    } else {
        String::new()
    };
    let bands = band_limits
        .into_iter()
        .enumerate()
        .filter_map(|(layer, (y, bottom))| {
            if prefs.layer_layout == 0 || layer == CENTRE || !y.is_finite() {
                return None;
            }
            let width_in_layer =
                layers.width(layer, width) + if prefs.layer_layout == 3 { 52.0 } else { 24.0 };
            let x = layers.centres[layer] - width_in_layer / 2.0
                + if prefs.directional {
                    0.0
                } else {
                    24.0 + width / 2.0
                };
            let x = prefs
                .orient_position(GraphPosition { x, y }, width_in_layer)
                .x;
            left = left.min(x - 6.0);
            top = top.min(y - 6.0);
            extent_width = extent_width.max(x + width_in_layer + 6.0);
            extent_height = extent_height.max(bottom + 6.0);
            Some(GraphBand {
                x,
                y,
                width: width_in_layer,
                height: bottom - y,
                steps: layer.abs_diff(CENTRE) as i32,
            })
        })
        .collect();
    GraphBoard {
        focused_tint: nodes
            .iter()
            .find(|node| node.focused)
            .map_or(surface, |node| node.tint),
        status: format!("Карточек {} · связей {}{total}", nodes.len(), edges.len()).into(),
        root: root.id.as_str().into(),
        title: root.title.as_str().into(),
        nodes: view::rows(nodes),
        edges: view::rows(edges),
        edge_names: view::strings(names),
        bands: view::rows(bands),
        width: extent_width - left,
        height: extent_height - top,
        left,
        top,
        focus_x: focus_point.x,
        focus_y: focus_point.y,
        background,
        grid,
        surface,
        edge,
        uncertain,
        focused_edge,
        ink: ink(surface),
        custom_colour: prefs
            .card_colour(&world.project.id, &root.id)
            .unwrap_or("")
            .into(),
    }
}

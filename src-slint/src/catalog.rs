use crate::{i18n, view, ArchiveWindow, TagChoice};
use std::collections::HashSet;
use writer_archive_core::{
    model::{Kind, Record, Subcategory, World},
    storage::catalog_key,
};

#[derive(Default)]
pub struct Filters {
    pub kind: Option<String>,
    pub subcategory: SubcategoryFilter,
    pub tag: Option<String>,
}

#[derive(Default)]
pub enum SubcategoryFilter {
    #[default]
    All,
    Unassigned,
    Assigned(String),
}

impl Filters {
    pub fn matches(&self, record: &Record) -> bool {
        self.kind.as_deref().is_none_or(|kind| {
            kind == view::type_key(record.kind, record.custom_type_id.as_deref())
        }) && match &self.subcategory {
            SubcategoryFilter::All => true,
            SubcategoryFilter::Unassigned => record.subcategory_id.is_none(),
            SubcategoryFilter::Assigned(id) => record.subcategory_id.as_ref() == Some(id),
        } && self
            .tag
            .as_ref()
            .is_none_or(|tag| record.tags.iter().any(|name| catalog_key(name) == *tag))
    }

    pub fn show(&self, world: &World, window: &ArchiveWindow) {
        let categories = subcategories(world, self.kind.as_deref());
        let names = subcategories(world, self.kind.as_deref()).map(|entry| {
            if self.kind.is_some() {
                entry.name.clone()
            } else {
                format!(
                    "{} / {}",
                    view::type_label(world, entry.kind, entry.custom_type_id.as_deref()),
                    entry.name
                )
            }
        });
        window.set_catalog_subcategories(view::strings(
            [
                i18n::text("Все подкатегории"),
                i18n::text("Без подкатегории"),
            ]
            .into_iter()
            .chain(names),
        ));
        window.set_catalog_tags(view::strings(
            std::iter::once(i18n::text("Все теги"))
                .chain(world.tags.iter().map(|name| view::tag(name))),
        ));
        window.set_catalog_kinds(view::strings(
            std::iter::once(i18n::text("Все типы"))
                .chain(view::record_types(world).map(view::TypeOption::display_label)),
        ));
        window.set_catalog_kind_index(
            self.kind
                .as_ref()
                .and_then(|kind| view::record_types(world).position(|entry| entry.key() == kind))
                .map_or(0, |index| 1 + index as i32),
        );
        window.set_catalog_subcategory_index(match &self.subcategory {
            SubcategoryFilter::All => 0,
            SubcategoryFilter::Unassigned => 1,
            SubcategoryFilter::Assigned(id) => categories
                .enumerate()
                .find(|(_, entry)| &entry.id == id)
                .map_or(0, |(index, _)| index as i32 + 2),
        });
        window.set_catalog_tag_index(
            self.tag
                .as_ref()
                .and_then(|tag| {
                    world
                        .tags
                        .iter()
                        .position(|entry| catalog_key(entry) == *tag)
                })
                .map_or(0, |index| index as i32 + 1),
        );
    }
}

pub fn subcategories<'a>(
    world: &'a World,
    kind: Option<&'a str>,
) -> impl Iterator<Item = &'a Subcategory> {
    world.subcategories.iter().filter(move |entry| {
        kind.is_none_or(|kind| kind == view::type_key(entry.kind, entry.custom_type_id.as_deref()))
    })
}

pub fn draft_subcategories(
    world: &World,
    window: &ArchiveWindow,
    kind: &str,
    selected: Option<&str>,
) {
    let entries = subcategories(world, Some(kind));
    window.set_draft_subcategories(view::strings(
        std::iter::once(i18n::text("Без подкатегории"))
            .chain(entries.map(|entry| entry.name.clone())),
    ));
    window.set_draft_subcategory_index(
        subcategories(world, Some(kind))
            .enumerate()
            .find(|(_, entry)| Some(entry.id.as_str()) == selected)
            .map_or(0, |(index, _)| index as i32 + 1),
    );
}

pub fn draft_types(
    world: &World,
    base: Option<Kind>,
) -> impl Iterator<Item = view::TypeOption<'_>> {
    view::record_types(world).filter(move |entry| base.is_none_or(|kind| entry.kind == kind))
}

pub fn draft_tags(world: &World, window: &ArchiveWindow, selected: &HashSet<String>) {
    window.set_draft_tags(view::rows(
        world
            .tags
            .iter()
            .map(|name| TagChoice {
                name: name.as_str().into(),
                assigned: selected.contains(&catalog_key(name)),
            })
            .collect(),
    ));
}

pub fn manager_categories(world: &World, window: &ArchiveWindow) {
    let kind = view::record_types(world)
        .nth(window.get_manager_kind_index() as usize)
        .map(|entry| entry.key());
    window.set_manager_subcategories(view::strings(
        subcategories(world, kind).map(|entry| entry.name.clone()),
    ));
}

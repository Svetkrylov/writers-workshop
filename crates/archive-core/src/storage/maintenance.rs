use super::*;
use crate::analysis::maintenance::{MaintenanceAction, MaintenanceReport};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AppliedMaintenance {
    pub merges: usize,
    pub relations_added: usize,
    pub relations_removed: usize,
    pub relations_updated: usize,
    pub timings: usize,
}

impl Archive {
    pub fn apply_maintenance(
        &self,
        project_id: &str,
        report: &MaintenanceReport,
        keys: &HashSet<String>,
    ) -> Result<AppliedMaintenance> {
        if keys.is_empty() {
            return Err(invalid("Отметьте хотя бы одно предложение проверки."));
        }
        let actions: Vec<_> = report
            .items
            .iter()
            .filter(|item| keys.contains(&item.key))
            .filter_map(|item| item.action.as_ref())
            .collect();
        if actions.len() != keys.len() {
            return Err(invalid(
                "Состав предложений изменился. Повторите проверку картотеки.",
            ));
        }
        let mut db = self.connection(project_id)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for action in actions.iter().copied() {
            if let MaintenanceAction::MergeRecords { keep, duplicate } = action {
                for expected in [keep, duplicate] {
                    let current = load_record(&tx, &expected.id)?
                        .filter(|record| !record.archived)
                        .ok_or_else(|| {
                            invalid("Карточка изменилась или архивирована. Повторите проверку.")
                        })?;
                    if serde_json::to_string(&current)? != serde_json::to_string(expected)? {
                        return Err(invalid(
                            "Карточка изменилась после проверки. Повторите анализ картотеки.",
                        ));
                    }
                }
            }
        }
        let mut applied = AppliedMaintenance::default();
        for action in actions.iter().copied() {
            if let MaintenanceAction::UpdateTiming { record, timing } = action {
                let mut current = load_record(&tx, &record.id)?
                    .filter(|current| !current.archived && current.kind == Kind::Event)
                    .ok_or_else(|| {
                        invalid("Событие изменилось или архивировано. Повторите проверку.")
                    })?;
                if current.timing != record.timing {
                    return Err(invalid(
                        "Дата события изменилась после проверки. Повторите анализ картотеки.",
                    ));
                }
                if current.kind != record.kind
                    || catalog_key(&current.title) != catalog_key(&record.title)
                {
                    return Err(invalid("Карточка события изменилась. Повторите проверку."));
                }
                current.timing = timing.clone();
                write_record(&tx, current)?;
                applied.timings += 1;
            }
        }
        for action in actions.iter().copied() {
            match action {
                MaintenanceAction::AddRelation { relation } => {
                    let mut relation = relation.clone();
                    relation.id.clear();
                    let signature = relation_signature(&relation);
                    let duplicates = query_all(&tx, SELECT_RELATIONS, [], read_relation)?
                        .iter()
                        .any(|current| relation_signature(current) == signature);
                    if !duplicates {
                        write_relation(&tx, relation)?;
                        applied.relations_added += 1;
                    }
                }
                MaintenanceAction::UpdateRelation { before, after } => {
                    if before.id != after.id {
                        return Err(invalid(
                            "Исправление связи не может менять её идентификатор.",
                        ));
                    }
                    let current = load_relation(&tx, &before.id)?
                        .ok_or_else(|| invalid("Связь удалена. Повторите проверку картотеки."))?;
                    if serde_json::to_string(&current)? != serde_json::to_string(before)? {
                        return Err(invalid(
                            "Связь изменилась после проверки. Повторите анализ картотеки.",
                        ));
                    }
                    write_relation(&tx, after.clone())?;
                    applied.relations_updated += 1;
                }
                MaintenanceAction::RemoveRelation { relation } => {
                    let current = load_relation(&tx, &relation.id)?.ok_or_else(|| {
                        invalid("Повторная связь уже удалена. Повторите проверку.")
                    })?;
                    if serde_json::to_string(&current)? != serde_json::to_string(relation)? {
                        return Err(invalid(
                            "Связь изменилась после проверки. Повторите анализ картотеки.",
                        ));
                    }
                    tx.execute("DELETE FROM relations WHERE id=?1", [&relation.id])?;
                    journal(
                        &tx,
                        "relation",
                        &relation.id,
                        Some(&current),
                        None::<&Relation>,
                    )?;
                    applied.relations_removed += 1;
                }
                _ => {}
            }
        }
        for action in actions {
            if let MaintenanceAction::MergeRecords { keep, duplicate } = action {
                merge_records(&tx, keep, duplicate)?;
                applied.merges += 1;
            }
        }
        tx.commit()?;
        Ok(applied)
    }
}

fn relation_signature(relation: &Relation) -> String {
    let (source, target) = if !relation.directed && relation.target_id < relation.source_id {
        (&relation.target_id, &relation.source_id)
    } else {
        (&relation.source_id, &relation.target_id)
    };
    format!(
        "{source}\0{target}\0{}\0{}\0{:?}\0{:?}\0{}\0{:?}",
        crate::analysis::maintenance::name_key(&relation.label),
        relation.directed,
        relation.start_event_id,
        relation.end_event_id,
        relation.end_unknown,
        relation.evidence
    )
}

fn merge_records(
    tx: &Transaction<'_>,
    expected_keep: &Record,
    expected_duplicate: &Record,
) -> Result<()> {
    let mut keep = load_record(tx, &expected_keep.id)?
        .filter(|record| !record.archived)
        .ok_or_else(|| {
            invalid("Основная карточка изменилась или архивирована. Повторите проверку.")
        })?;
    let mut duplicate = load_record(tx, &expected_duplicate.id)?
        .filter(|record| !record.archived)
        .ok_or_else(|| invalid("Дубль изменился или архивирован. Повторите проверку."))?;
    if keep.id == duplicate.id
        || keep.kind != duplicate.kind
        || keep.kind != expected_keep.kind
        || duplicate.kind != expected_duplicate.kind
        || catalog_key(&keep.title) != catalog_key(&expected_keep.title)
        || catalog_key(&duplicate.title) != catalog_key(&expected_duplicate.title)
    {
        return Err(invalid(
            "Карточки больше не образуют выбранную пару. Повторите проверку.",
        ));
    }

    if keep.summary.trim().is_empty() {
        keep.summary = duplicate.summary.clone();
    }
    for (field, value) in &duplicate.properties {
        keep.properties
            .entry(field.clone())
            .or_insert_with(|| value.clone());
    }
    let keep_name = catalog_key(&keep.title);
    keep.aliases.extend(duplicate.aliases.iter().cloned());
    if catalog_key(&duplicate.title) != keep_name {
        keep.aliases.push(duplicate.title.clone());
    }
    keep.aliases.retain(|alias| catalog_key(alias) != keep_name);
    keep.tags.extend(duplicate.tags.iter().cloned());
    if keep.timing.anchor_id.as_deref() == Some(duplicate.id.as_str()) {
        keep.timing.anchor_id = None;
        keep.timing.order = None;
    }
    let before = keep.clone();
    let keep = write_record(tx, keep)?;

    let copied = tx.execute(
        "INSERT INTO record_facts (record_id,source_id,data)
         SELECT ?1,source_id,data FROM record_facts WHERE record_id=?2
         ON CONFLICT(record_id,source_id,data) DO NOTHING",
        params![keep.id, duplicate.id],
    )?;
    if copied > 0 {
        let after = load_record(tx, &keep.id)?.ok_or_else(|| invalid("Запись не сохранилась."))?;
        reindex_record(tx, &after)?;
        journal(tx, "record", &keep.id, Some(&before), Some(&after))?;
    }

    let affected = query_all(
        tx,
        &format!("{SELECT_RELATIONS} WHERE source_id=?1 OR target_id=?1 OR start_event_id=?1 OR end_event_id=?1"),
        [&duplicate.id],
        read_relation,
    )?;
    for mut relation in affected {
        let before = relation.clone();
        for id in [&mut relation.source_id, &mut relation.target_id] {
            if *id == duplicate.id {
                *id = keep.id.clone();
            }
        }
        for id in [&mut relation.start_event_id, &mut relation.end_event_id]
            .into_iter()
            .flatten()
        {
            if *id == duplicate.id {
                *id = keep.id.clone();
            }
        }
        let duplicate_relation = if relation.source_id == relation.target_id {
            true
        } else {
            let signature = relation_signature(&relation);
            query_all(tx, SELECT_RELATIONS, [], read_relation)?
                .iter()
                .any(|current| {
                    current.id != relation.id && relation_signature(current) == signature
                })
        };
        if duplicate_relation {
            tx.execute("DELETE FROM relations WHERE id=?1", [&relation.id])?;
            journal(
                tx,
                "relation",
                &relation.id,
                Some(&before),
                None::<&Relation>,
            )?;
        } else {
            write_relation(tx, relation)?;
        }
    }

    let anchored = query_all(
        tx,
        &format!("{SELECT_RECORDS} WHERE id<>?1"),
        [&keep.id],
        read_record,
    )?;
    for mut record in anchored
        .into_iter()
        .filter(|record| record.timing.anchor_id.as_deref() == Some(duplicate.id.as_str()))
    {
        record.timing.anchor_id = Some(keep.id.clone());
        write_record(tx, record)?;
    }
    tx.execute(
        "DELETE FROM map_markers WHERE record_id=?2 AND map_id IN (SELECT map_id FROM map_markers WHERE record_id=?1)",
        params![keep.id, duplicate.id],
    )?;
    tx.execute(
        "UPDATE map_markers SET record_id=?1 WHERE record_id=?2",
        params![keep.id, duplicate.id],
    )?;
    tx.execute(
        "UPDATE record_gallery SET record_id=?1 WHERE record_id=?2",
        params![keep.id, duplicate.id],
    )?;
    duplicate.archived = true;
    write_record(tx, duplicate)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::{
        maintenance::{self, MaintenanceOptions},
        Claim, ClaimStatus, Excerpt,
    };

    fn record(kind: Kind, title: &str) -> Record {
        Record {
            id: String::new(),
            kind,
            custom_type_id: None,
            title: title.into(),
            summary: String::new(),
            aliases: Vec::new(),
            tags: Vec::new(),
            subcategory_id: None,
            properties: Default::default(),
            facts: Vec::new(),
            timing: Timing::default(),
            source_id: None,
            source_paragraph: None,
            archived: false,
            updated_at: String::new(),
        }
    }

    #[test]
    fn applies_merge_and_preserves_data_in_a_single_transaction() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let archive = Archive::new(folder.path().join("projects"))?;
        let project = archive.create("Project".into(), String::new(), false)?;
        let source =
            archive.import_source(&project.id, "Chapter".into(), "Саша и Борис вошли.".into())?;
        let mut keep = record(Kind::Character, "Александр");
        keep.aliases.push("Саша".into());
        keep.source_id = Some(source.id.clone());
        keep.source_paragraph = Some(1);
        let keep = archive.save_record(&project.id, keep)?;
        archive.append_reviewed_analysis_to_source(
            &project.id,
            &source.id,
            "Саша и Борис вошли.".into(),
            crate::analysis::ReviewedAnalysis {
                records: Vec::new(),
                relations: Vec::new(),
                references: vec![crate::analysis::ReviewedReference {
                    key: "keep".into(),
                    record_id: keep.id.clone(),
                    kind: Kind::Character,
                    title: keep.title.clone(),
                    evidence: Excerpt {
                        paragraph: 1,
                        quote: "Саша".into(),
                    },
                }],
                facts: vec![crate::analysis::ReviewedFact {
                    key: "fact".into(),
                    record_key: "keep".into(),
                    claim: Claim {
                        questions: vec![],
                        period: None,
                        field: "Роль".into(),
                        value: "Посланник".into(),
                        status: ClaimStatus::Stated,
                        attributed_to: None,
                        time: None,
                        evidence: vec![Excerpt {
                            paragraph: 1,
                            quote: "Саша".into(),
                        }],
                    },
                }],
                tags: Vec::new(),
            },
        )?;
        let mut duplicate = record(Kind::Character, "Саша");
        duplicate.tags.push("Герой".into());
        duplicate.source_id = Some(source.id.clone());
        duplicate.source_paragraph = Some(1);
        let duplicate = archive.save_record(&project.id, duplicate)?;
        let third = archive.save_record(&project.id, record(Kind::Character, "Борис"))?;
        archive.save_relation(
            &project.id,
            Relation {
                id: String::new(),
                source_id: duplicate.id.clone(),
                target_id: third.id.clone(),
                label: "Знает".into(),
                directed: true,
                start_event_id: None,
                end_event_id: None,
                end_unknown: true,
                evidence: None,
            },
        )?;
        let world = archive.world(&project.id)?;
        let report = maintenance::analyze(
            &world,
            MaintenanceOptions {
                duplicates: true,
                relations: false,
                chronology: false,
                preset: Default::default(),
            },
        );
        assert_eq!(report.actionable(), 1);
        let keys = report.items.iter().map(|item| item.key.clone()).collect();
        let applied = archive.apply_maintenance(&project.id, &report, &keys)?;
        assert_eq!(applied.merges, 1);
        let world = archive.world(&project.id)?;
        let duplicate_after = world
            .records
            .iter()
            .find(|record| record.id == duplicate.id)
            .unwrap();
        let keep_after = world
            .records
            .iter()
            .find(|record| record.id == keep.id)
            .unwrap();
        assert!(duplicate_after.archived);
        assert!(!keep_after.archived);
        assert!(keep_after.tags.contains(&"Герой".into()));
        assert_eq!(keep_after.facts.len(), 1);
        assert!(world.relations.iter().all(
            |relation| relation.source_id != duplicate.id && relation.target_id != duplicate.id
        ));
        Ok(())
    }

    #[test]
    fn applies_a_new_relation_with_checked_evidence() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let archive = Archive::new(folder.path().join("projects"))?;
        let project = archive.create("Project".into(), String::new(), false)?;
        let source =
            archive.import_source(&project.id, "Chapter".into(), "Саша и Борис вошли.".into())?;
        let first = archive.save_record(&project.id, record(Kind::Character, "Саша"))?;
        let second = archive.save_record(&project.id, record(Kind::Character, "Борис"))?;
        let report = MaintenanceReport {
            records: 2,
            relations: 0,
            items: vec![crate::analysis::maintenance::MaintenanceItem {
                key: "relation".into(),
                kind: crate::analysis::maintenance::MaintenanceKind::Relation,
                title: "Саша ↔ Борис".into(),
                detail: "Общий абзац".into(),
                action: Some(MaintenanceAction::AddRelation {
                    relation: Relation {
                        id: String::new(),
                        source_id: first.id,
                        target_id: second.id,
                        label: "Совместное упоминание".into(),
                        directed: false,
                        start_event_id: None,
                        end_event_id: None,
                        end_unknown: true,
                        evidence: Some(EvidenceLocation {
                            source_id: source.id,
                            paragraph: 1,
                        }),
                    },
                }),
            }],
        };
        let applied =
            archive.apply_maintenance(&project.id, &report, &HashSet::from(["relation".into()]))?;
        assert_eq!(applied.relations_added, 1);
        let world = archive.world(&project.id)?;
        assert_eq!(world.relations.len(), 1);
        assert_eq!(world.relations[0].evidence.as_ref().unwrap().paragraph, 1);
        Ok(())
    }

    #[test]
    fn updates_an_existing_relation_period_without_replacing_the_relation() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let archive = Archive::new(folder.path().join("projects"))?;
        let project = archive.create("Project".into(), String::new(), false)?;
        let event = |title: &str, year: i32| {
            let mut record = record(Kind::Event, title);
            record.timing.year = Some(year);
            record
        };
        let first = archive.save_record(&project.id, event("First", 1))?;
        let second = archive.save_record(&project.id, event("Second", 2))?;
        let third = archive.save_record(&project.id, event("Third", 3))?;
        let a = archive.save_record(&project.id, record(Kind::Character, "A"))?;
        let b = archive.save_record(&project.id, record(Kind::Character, "B"))?;
        let before = archive.save_relation(
            &project.id,
            Relation {
                id: String::new(),
                source_id: a.id,
                target_id: b.id,
                label: "Rules".into(),
                directed: true,
                start_event_id: Some(first.id),
                end_event_id: Some(second.id.clone()),
                end_unknown: false,
                evidence: None,
            },
        )?;
        let mut after = before.clone();
        after.start_event_id = Some(second.id.clone());
        after.end_event_id = Some(third.id.clone());
        let report = MaintenanceReport {
            records: 5,
            relations: 1,
            items: vec![crate::analysis::maintenance::MaintenanceItem {
                key: "period".into(),
                kind: crate::analysis::maintenance::MaintenanceKind::Relation,
                title: "Change period".into(),
                detail: "Later events".into(),
                action: Some(MaintenanceAction::UpdateRelation {
                    before: before.clone(),
                    after,
                }),
            }],
        };
        let applied =
            archive.apply_maintenance(&project.id, &report, &HashSet::from(["period".into()]))?;
        assert_eq!(applied.relations_updated, 1);
        let world = archive.world(&project.id)?;
        assert_eq!(world.relations.len(), 1);
        assert_eq!(world.relations[0].id, before.id);
        assert_eq!(world.relations[0].start_event_id, Some(second.id));
        assert_eq!(world.relations[0].end_event_id, Some(third.id));
        Ok(())
    }

    #[test]
    fn timing_update_is_optimistic_and_rolls_back_on_stale_data() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let archive = Archive::new(folder.path().join("projects"))?;
        let project = archive.create("Project".into(), String::new(), false)?;
        let mut event = record(Kind::Event, "Встреча");
        event.timing.label = "1243 г.".into();
        let event = archive.save_record(&project.id, event)?;
        let world = archive.world(&project.id)?;
        let report = maintenance::analyze(
            &world,
            MaintenanceOptions {
                duplicates: false,
                relations: false,
                chronology: true,
                preset: Default::default(),
            },
        );
        let keys = report.items.iter().map(|item| item.key.clone()).collect();
        let mut changed = world
            .records
            .iter()
            .find(|record| record.id == event.id)
            .unwrap()
            .clone();
        changed.summary = "Изменено после проверки".into();
        changed.timing.approximate = true;
        archive.save_record(&project.id, changed)?;
        assert!(archive
            .apply_maintenance(&project.id, &report, &keys)
            .is_err());
        let current = archive.world(&project.id)?;
        assert!(current.records[0].timing.approximate);
        assert_eq!(current.records[0].timing.year, None);
        Ok(())
    }
}

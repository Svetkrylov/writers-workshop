//! Shared, non-destructive projection of the catalog for articles and graphs.
use crate::{
    analysis::{chapters, encyclopedia::Period, ClaimStatus},
    model::{Kind, Record, Relation, World},
    storage::{catalog_key, invalid, Archive, Result},
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Text proposed by a model without independent OCR remains a review hint.
pub const UNVERIFIED_COMIC_TEXT: &str = "[Визуальная подсказка · требуется сверка]";
pub const COMIC_DRAWING: &str = "[Наблюдения по рисунку]";
pub const COMIC_DRAWING_ATTRIBUTION: &str = "рисунок кадра";
pub const COMIC_NO_DIALOGUE: &str = "[Кадр без распознанного текста]";

pub(crate) fn is_comic_frame(line: &str) -> bool {
    line.starts_with("[стр. ") && line.contains(", кадр ")
}

pub(crate) fn comic_source_text(line: &str) -> &str {
    if is_comic_frame(line) {
        return line.split(UNVERIFIED_COMIC_TEXT).next().unwrap_or(line).trim_end();
    }
    line
}

pub(crate) fn comic_quote_text(line: &str) -> &str {
    if let Some((header, content)) = line.split_once("] ") {
        if is_comic_frame(header) {
            return content;
        }
    }
    line
}

/// Keep the frame header for context while excluding text derived from drawings.
pub(crate) fn comic_dialogue(line: &str) -> &str {
    let line = comic_source_text(line);
    if is_comic_frame(line) {
        return line.split(COMIC_DRAWING).next().unwrap_or(line).trim_end();
    }
    line
}

pub(crate) fn comic_page_label(line: &str) -> Option<&str> {
    line.strip_prefix("[стр. ")?.split_once(", кадр ").map(|(page, _)| page)
}

pub(crate) fn comic_drawings(line: &str) -> Option<&str> {
    if !is_comic_frame(line) {
        return None;
    }
    let (_, drawing) = comic_source_text(line).split_once(COMIC_DRAWING)?;
    Some(drawing.trim())
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub year: Option<i32>,
    pub chapter: Option<usize>,
    pub include_unknown: bool,
}
impl Cut {
    pub fn active(self) -> bool {
        self.year.is_some() || self.chapter.is_some()
    }
}

#[derive(Default)]
pub struct Atlas {
    pub chapters: Vec<String>,
    positions: HashMap<String, Vec<(u32, usize)>>,
    pub periods: HashMap<String, Period>,
    ends: HashMap<String, crate::model::EvidenceLocation>,
    fact_ends: HashMap<(String, String, u32, i32), Period>,
    pub decisions: HashMap<(String, String), String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub text: String,
    pub rect: [u32; 4],
}
pub struct ComicPage {
    pub image: Vec<u8>,
    pub regions: Vec<Region>,
}
impl Archive {
    pub fn atlas(&self, world: &World) -> Result<Atlas> {
        self.refresh_atlas(world, &Atlas::default())
    }
    pub fn refresh_atlas(&self, world: &World, previous: &Atlas) -> Result<Atlas> {
        let db = self.connection(&world.project.id)?;
        let mut a = Atlas::default();
        for src in world.sources.iter().rev() {
            // Source bodies are immutable. Reuse offsets after a card or relation edit.
            if let Some(old) = previous.positions.get(&src.id) {
                let mut bounds = vec![];
                for &(start, idx) in old {
                    bounds.push((start, a.chapters.len()));
                    a.chapters.push(previous.chapters[idx].clone());
                }
                a.positions.insert(src.id.clone(), bounds);
                continue;
            }
            let body: String =
                db.query_row("SELECT body FROM sources WHERE id=?1", [&src.id], |r| {
                    r.get(0)
                })?;
            let headings = chapters::find(&body);
            let mut bounds = vec![];
            if headings.is_empty() {
                bounds.push((1, a.chapters.len()));
                a.chapters.push(src.title.clone());
            } else {
                for h in headings {
                    bounds.push((*h.paragraphs.start(), a.chapters.len()));
                    a.chapters.push(format!("{} · {}", src.title, h.title));
                }
            }
            a.positions.insert(src.id.clone(), bounds);
        }
        let mut query = db.prepare("SELECT relation_id,data FROM world_periods")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            a.periods.insert(
                row.get(0)?,
                serde_json::from_str(&row.get::<_, String>(1)?)?,
            );
        }
        let mut query = db.prepare("SELECT record_id,issue,decision FROM world_reviews")?;
        let mut rows = query.query([])?;
        while let Some(r) = rows.next()? {
            a.decisions.insert((r.get(0)?, r.get(1)?), r.get(2)?);
        }
        a.connect_periods(world);
        Ok(a)
    }
    pub fn explain_issue(&self, project: &str, id: &str, key: &str, text: &str) -> Result<()> {
        let db = self.connection(project)?;
        if text.trim().is_empty() {
            db.execute(
                "DELETE FROM world_reviews WHERE record_id=?1 AND issue=?2",
                params![id, key],
            )?;
        } else {
            db.execute(
                "INSERT OR REPLACE INTO world_reviews VALUES (?1,?2,?3)",
                params![id, key, text.trim()],
            )?;
        }
        Ok(())
    }
    pub fn import_comic(
        &self,
        project: &str,
        title: String,
        pages: &[ComicPage],
    ) -> Result<String> {
        let mut db = self.connection(project)?;
        let tx = db.transaction()?;
        let mut body = Vec::new();
        let mut starts = Vec::new();
        for (i, page) in pages.iter().enumerate() {
            if page.regions.is_empty()
                || page.image.len() > 24 * 1024 * 1024
                || page.image.is_empty()
            {
                return Err(invalid("Нужны изображение и разметка каждой страницы."));
            }
            body.push(format!("Глава {}", i + 1));
            starts.push(body.len() + 1);
            for (j, reg) in page.regions.iter().enumerate() {
                if reg.text.trim().is_empty() {
                    return Err(invalid("Пустое описание кадра."));
                }
                body.push(format!(
                    "[стр. {}, кадр {}] {}",
                    i + 1,
                    j + 1,
                    reg.text.split_whitespace().collect::<Vec<_>>().join(" ")
                ));
            }
        }
        let source = crate::storage::write_source(&tx, title, body.join("\n"))?;
        for (i, page) in pages.iter().enumerate() {
            let n = i as u32 + 1;
            let existing:Option<bool>=tx.query_row("SELECT picture=?3 AND regions=?4 FROM comic_pages WHERE source_id=?1 AND page=?2",params![source.id,n,page.image,serde_json::to_string(&page.regions)?],|r|r.get(0)).optional()?;
            if existing == Some(false) {
                return Err(invalid(
                    "Для другой редакции комикса выберите новое название.",
                ));
            }
            if existing.is_none() {
                tx.execute(
                    "INSERT INTO comic_pages VALUES (?1,?2,?3,?4,?5)",
                    params![
                        source.id,
                        n,
                        starts[i] as u32,
                        serde_json::to_string(&page.regions)?,
                        page.image
                    ],
                )?;
            }
        }
        tx.commit()?;
        Ok(source.id)
    }
    pub fn comic_region(
        &self,
        project: &str,
        source: &str,
        p: u32,
    ) -> Result<Option<(Vec<u8>, Region)>> {
        let db = self.connection(project)?;
        let row:Option<(u32,String,Vec<u8>)>=db.query_row("SELECT first_paragraph,regions,picture FROM comic_pages WHERE source_id=?1 AND first_paragraph<=?2 ORDER BY first_paragraph DESC LIMIT 1",params![source,p],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((first, data, bytes)) = row {
            let regions: Vec<Region> = serde_json::from_str(&data)?;
            return Ok(regions
                .into_iter()
                .nth((p - first) as usize)
                .map(|reg| (bytes, reg)));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        analysis::{
            encyclopedia,
            pipeline::{AnalysisPreset, AnalysisScope},
            AnalysisLanguage,
        },
        storage::Archive,
    };
    use serde_json::json;

    #[test]
    fn chapter_start_groups_paragraphs_by_chapter() {
        let atlas = Atlas {
            positions: [("book".to_owned(), vec![(1, 0), (5, 1)])].into(),
            ..Default::default()
        };
        assert_eq!(atlas.chapter_start("book", 0), None);
        assert_eq!(atlas.chapter_start("book", 3), Some(1));
        assert_eq!(atlas.chapter_start("book", 5), Some(5));
        assert_eq!(atlas.chapter_start("book", 9), Some(5));
        assert_eq!(atlas.chapter_start("missing", 2), None);
        let plain = Atlas {
            positions: [("comic".to_owned(), vec![(1, 0)])].into(),
            ..Default::default()
        };
        assert_eq!(plain.chapter_start("comic", 7), Some(1));
    }

    fn story() -> (String, serde_json::Value) {
        let rows = [
            (
                "В 312 году Ива поступила в Дом Прилива.",
                312,
                "start",
                "Дом Прилива",
                "состоит в",
            ),
            (
                "В 314 году Ива вышла из Дома Прилива.",
                314,
                "end",
                "Дом Прилива",
                "состоит в",
            ),
            (
                "В 316 году Ива вернулась в Дом Прилива.",
                316,
                "start",
                "Дом Прилива",
                "состоит в",
            ),
            (
                "В 314 году Ива училась у Леды.",
                314,
                "observed",
                "Леда",
                "учится у",
            ),
        ];
        let body = rows
            .iter()
            .enumerate()
            .map(|(i, r)| format!("Глава {}\n{}", i + 1, r.0))
            .collect::<Vec<_>>()
            .join("\n");
        let facts=rows.iter().enumerate().map(|(i,(quote,year,change,target,relation))|json!({
            "name":"Ива","kind":"character","section":"Обучение","value":quote,"status":"stated","change":change,"year":year,
            "target":target,"target_kind":if *target=="Леда"{"character"}else{"organization"},"relation":relation,"quote":quote,"p":2*i+2
        })).collect::<Vec<_>>();
        (body, json!({"facts":facts}))
    }
    #[test]
    fn interval_return_revelation_path_and_transfer() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Archive::new(dir.path().join("db"))?;
        let project = db.create("Ива".into(), "".into(), false)?;
        let (body, data) = story();
        let w = db.world(&project.id)?;
        let draft = encyclopedia::analyze(
            &body,
            &AnalysisScope::default(),
            &w,
            AnalysisLanguage::Russian,
            AnalysisPreset::Quick,
            8192,
            |_, input, _| {
                if let Some(links) = input["relation_candidates"].as_array() {
                    return Ok(json!({"decisions":links.iter().map(|link|
                        json!({"index":link["index"],"verdict":"yes","proof":link["quote"]})
                    ).collect::<Vec<_>>() }));
                }
                let mut rows = data["facts"].as_array().unwrap().clone();
                rows.retain(|f| {
                    input["paragraphs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|r| r["mode"] == "target" && r["paragraph"] == f["p"])
                });
                Ok(json!({"facts":rows}))
            },
        )
        .unwrap();
        assert_eq!(draft.packet.relations.len(), 3);
        db.apply_reviewed_analysis(&project.id, "Книга".into(), body, draft.packet)?;
        let package = dir.path().join("test.writerproj");
        db.export_package(&project.id, &package, serde_json::Value::Null)?;
        let copy = db.import_project(&package)?;
        for project in [&project, &copy.project] {
            let w = db.world(&project.id)?;
            let index = db.atlas(&w)?;
            let at = |year, chapter| {
                index.project(
                    &w,
                    Cut {
                        year: Some(year),
                        chapter: Some(chapter),
                        include_unknown: false,
                    },
                )
            };
            let count = |v: &World| {
                v.relations
                    .iter()
                    .filter(|e| e.label == "состоит в")
                    .count()
            };
            assert_eq!(count(&at(311, 3)), 0);
            assert_eq!(count(&at(312, 3)), 1);
            assert_eq!(count(&at(314, 3)), 0);
            assert_eq!(count(&at(316, 3)), 1);
            assert_eq!(count(&at(315, 0)), 1);
            let past = index.history(
                &w,
                &search(&w, "Ива")[0].id,
                Cut {
                    year: Some(314),
                    ..Default::default()
                },
            );
            assert!(past.iter().any(|l| l.title.starts_with("314 · Окончание")));
            assert!(past.iter().all(|l| !l.title.contains("316")));
            let short = at(314, 2);
            let full = at(314, 3);
            assert_eq!(search(&short, "Леда").len(), 0);
            assert_eq!(short.relations.len(), 0);
            assert_eq!(full.relations.len(), 1);
            let edge = &full.relations[0];
            assert_eq!(
                index
                    .path(&full, &edge.source_id, &edge.target_id, 1, true)
                    .len(),
                2
            );
            assert!(index
                .path(&full, &edge.target_id, &edge.source_id, 1, true)
                .is_empty());
            assert!(index
                .path(&full, &edge.source_id, &edge.target_id, 0, false)
                .is_empty());
            assert!(index
                .article(
                    &short,
                    search(&short, "Ива")[0],
                    Cut {
                        year: Some(314),
                        chapter: Some(2),
                        include_unknown: false
                    }
                )
                .iter()
                .all(|l| !l.text.contains("Лед")));
        }
        Ok(())
    }
    #[test]
    fn cut_joins_separately_imported_books_only_when_the_end_is_known() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Archive::new(dir.path().into())?;
        let project = db.create("Ива".into(), "".into(), false)?;
        let (_, data) = story();
        for i in 0..3 {
            let mut row = data["facts"][i].clone();
            row["p"] = json!("1");
            let body = row["quote"].as_str().unwrap().to_string();
            let w = db.world(&project.id)?;
            let draft = encyclopedia::analyze(
                &body,
                &AnalysisScope::default(),
                &w,
                AnalysisLanguage::Russian,
                AnalysisPreset::Quick,
                8192,
                |_, input, _| {
                    if let Some(link) = input["relation_candidates"]
                        .as_array()
                        .and_then(|links| links.first())
                    {
                        Ok(json!({"decisions":[{"index":0,"verdict":"yes","proof":link["quote"]}]}))
                    } else {
                        Ok(json!({"facts":[row]}))
                    }
                },
            )
            .unwrap();
            db.apply_reviewed_analysis(&project.id, format!("Том {}", i + 1), body, draft.packet)?;
        }
        let w = db.world(&project.id)?;
        let a = db.atlas(&w)?;
        let at = |year, chapter| {
            a.project(
                &w,
                Cut {
                    year: Some(year),
                    chapter: Some(chapter),
                    include_unknown: false,
                },
            )
        };
        assert_eq!(at(314, 0).relations.len(), 1);
        assert!(at(314, 1).relations.is_empty());
        assert_eq!(at(316, 2).relations.len(), 1);
        assert_eq!(a.project(&w, Cut::default()).relations.len(), 2);
        let early = at(313, 0);
        let first = search(&early, "Ива")[0];
        assert_eq!(first.facts.len(), 1);
        assert_eq!(first.facts[0].claim.period.as_ref().unwrap().end, None);
        let later = at(314, 1);
        assert_eq!(search(&later, "Ива")[0].facts.len(), 1);
        Ok(())
    }

    #[test]
    fn distant_questions_require_both_visible_facts_and_keep_the_authors_decision() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Archive::new(dir.path().into())?;
        let project = db.create("Ива".into(), "".into(), false)?;
        let w = db.world(&project.id)?;
        let body = "Глава 1\nИва не умеет петь.\nГлава 2\nИва поёт в хоре.";
        let facts = json!([
            {"p":2,"name":"Ива","kind":"character","section":"Навыки","value":"Не умеет петь.","status":"stated","quote":"Ива не умеет петь."},
            {"p":4,"name":"Ива","kind":"character","section":"Навыки","value":"Поёт в хоре.","status":"stated","quote":"Ива поёт в хоре."}
        ]);
        let draft=encyclopedia::analyze(body,&AnalysisScope::default(),&w,AnalysisLanguage::Russian,AnalysisPreset::Detailed,8192,
            |_,input,_|{
                if input.get("candidates").is_some(){return Ok(json!({"reject":[],"uncertain":[]}))}
                if input.get("check").is_some(){return Ok(json!({"issues":[{"a":0,"b":1,"question":"Когда Ива научилась петь?"},{"a":0,"b":42,"question":"Ошибка"}]}))}
                if input.get("topics").is_some(){return Ok(json!({"facts":[]}))}
                let selected=facts.as_array().unwrap().iter().filter(|f|input["paragraphs"].as_array().unwrap().iter()
                    .any(|p|p["mode"]=="target"&&p["paragraph"]==f["p"])).collect::<Vec<_>>();
                Ok(json!({"facts":selected}))
            }).unwrap();
        db.apply_reviewed_analysis(&project.id, "Книга".into(), body.into(), draft.packet)?;
        let w = db.world(&project.id)?;
        let atlas = db.atlas(&w)?;
        let early = atlas.project(
            &w,
            Cut {
                chapter: Some(0),
                ..Default::default()
            },
        );
        assert!(atlas.issues(&early, &early.records[0]).is_empty());
        let record = &w.records[0];
        let issues = atlas.issues(&w, record);
        assert_eq!(issues.len(), 2);
        assert_eq!((issues[0].p, issues[1].p), (2, 4));
        db.explain_issue(&project.id, &record.id, &issues[0].issue, "После уроков")?;
        assert!(db.atlas(&w)?.issues(&w, record)[0]
            .title
            .contains("После уроков"));
        let mut filtered = w.clone();
        restrict(&mut filtered, None, Some(ClaimStatus::Uncertain));
        assert!(filtered.records.is_empty());
        Ok(())
    }

    #[test]
    fn comic_and_multiple_regions_survive_portable_copy() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = Archive::new(dir.path().join("db"))?;
        let project = db.create("Комикс".into(), "".into(), false)?;
        let page = || ComicPage {
            image: vec![4, 5, 6],
            regions: vec![
                Region {
                    text: "Один\nкадр".into(),
                    rect: [0, 0, 500, 500],
                },
                Region {
                    text: "Край".into(),
                    rect: [501, 0, 999, 999],
                },
            ],
        };
        let src = db.import_comic(&project.id, "Страницы".into(), &[page(), page()])?;
        let package = dir.path().join("comic.writerproj");
        db.export_package(&project.id, &package, serde_json::Value::Null)?;
        let copy = db.import_project(&package)?;
        assert!(db.comic_region(&copy.project.id, &src, 4)?.is_none());
        let (img, region) = db.comic_region(&copy.project.id, &src, 6)?.unwrap();
        assert_eq!(img, vec![4, 5, 6]);
        assert_eq!(region.text, "Край");
        assert_eq!(db.source(&copy.project.id, &src)?.info.paragraph_count, 6);
        Ok(())
    }
    #[test]
    fn ungrounded_claims_and_years_do_not_pass() {
        let dir = tempfile::tempdir().unwrap();
        let db = Archive::new(dir.path().into()).unwrap();
        let w = db
            .world(&db.create("Мир".into(), "".into(), false).unwrap().id)
            .unwrap();
        let response = json!({"facts":[{"p":1,"name":"Ива","section":"Дар","value":"Владеет","year":234,"quote":"Ива видит мир","status":"uncertain"},
           {"p":1,"name":"Ива","section":"Дар","value":"Выдумка","quote":"адаптация"}]});
        let d = encyclopedia::analyze(
            "Ива видит мир.",
            &AnalysisScope::default(),
            &w,
            AnalysisLanguage::Russian,
            AnalysisPreset::Quick,
            1024,
            |_, _, _| Ok(response.clone()),
        )
        .unwrap();
        assert_eq!(d.packet.facts.len(), 1);
        assert!(d.packet.facts[0].claim.period.is_none());
        assert_eq!(d.packet.facts[0].claim.status, ClaimStatus::Uncertain);
        assert!(d.packet.relations.is_empty());
    }
}

#[derive(Default, Debug)]
pub struct Line {
    pub title: String,
    pub text: String,
    pub link: String,
    pub src: String,
    pub p: u32,
    pub issue: String,
}
impl Line {
    fn new(title: &str, text: &str) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
            ..Default::default()
        }
    }
    fn evidence(mut self, src: &str, p: u32) -> Self {
        self.src = src.into();
        self.p = p;
        self
    }
}

/// Filter both a snapshot and the comparison baseline by the same evidence.
pub fn restrict(w: &mut World, source: Option<&str>, status: Option<ClaimStatus>) {
    if source.is_none() && status.is_none() {
        return;
    }
    let mut visible = HashSet::new();
    for r in &mut w.records {
        if r.archived {
            continue;
        }
        let had_facts = !r.facts.is_empty();
        r.facts.retain(|f| {
            source.is_none_or(|id| f.source_id == id) && status.is_none_or(|s| f.claim.status == s)
        });
        if !r.facts.is_empty()
            || status.is_none() && source.is_some_and(|id| r.source_id.as_deref() == Some(id))
        {
            visible.insert(r.id.clone());
        }
        if had_facts || status.is_some() {
            r.summary = r
                .facts
                .iter()
                .filter(|f| f.claim.status == ClaimStatus::Stated)
                .take(2)
                .map(|f| f.claim.value.as_str())
                .collect::<Vec<_>>()
                .join(" ");
        }
    }
    let matched = visible.clone();
    w.relations.retain(|e| {
        if source.is_some_and(|src| e.evidence.as_ref().is_none_or(|ev| ev.source_id != src)) {
            return false;
        }
        if status.is_some() && !matched.contains(&e.source_id) && !matched.contains(&e.target_id) {
            return false;
        }
        visible.insert(e.source_id.clone());
        visible.insert(e.target_id.clone());
        true
    });
    w.records.retain(|r| !r.archived && visible.contains(&r.id));
    w.tags = w
        .records
        .iter()
        .flat_map(|r| r.tags.iter().cloned())
        .collect();
    w.tags.sort();
    w.tags.dedup();
}

pub fn search<'a>(world: &'a World, query: &str) -> Vec<&'a Record> {
    let query = catalog_key(query);
    let mut list = world
        .records
        .iter()
        .filter(|r| !r.archived)
        .filter(|r| {
            query.is_empty()
                || catalog_key(&r.title).contains(&query)
                || catalog_key(&r.summary).contains(&query)
                || r.tags
                    .iter()
                    .chain(&r.aliases)
                    .any(|s| catalog_key(s).contains(query.trim_start_matches('#')))
                || r.facts
                    .iter()
                    .any(|f| catalog_key(&f.claim.description()).contains(&query))
        })
        .collect::<Vec<_>>();
    list.sort_by_key(|r| {
        let name = catalog_key(&r.title);
        (
            name != query && !r.aliases.iter().any(|a| catalog_key(a) == query),
            !name.starts_with(&query),
            !name.contains(&query),
            name,
        )
    });
    list
}

fn links<'a>(world: &'a World, id: &'a str) -> impl Iterator<Item = (&'a Relation, &'a Record)> {
    world.relations.iter().filter_map(move |edge| {
        let key = if edge.source_id == id {
            &edge.target_id
        } else if edge.target_id == id {
            &edge.source_id
        } else {
            return None;
        };
        Some((
            edge,
            world.records.iter().find(|r| !r.archived && &r.id == key)?,
        ))
    })
}
pub fn changes(old: &World, new: &World, id: &str) -> Vec<Line> {
    let mut out = Vec::new();
    for (a, b, mark) in [(old, new, "−"), (new, old, "+")] {
        let others = b.relations.iter().map(|e| &e.id).collect::<HashSet<_>>();
        for (e, other) in links(a, id).filter(|(e, _)| !others.contains(&e.id)) {
            out.push(Line::new(&format!("{mark} {}", e.label), &other.title));
        }
        let prior = b.records.iter().find(|r| r.id == id);
        if let Some(record) = a.records.iter().find(|r| r.id == id) {
            for fact in &record.facts {
                if !prior.is_some_and(|r| r.facts.contains(fact)) {
                    out.push(Line::new(mark, &fact.claim.description()))
                }
            }
        }
    }
    out
}
impl Atlas {
    pub fn article(&self, w: &World, r: &Record, cut: Cut) -> Vec<Line> {
        let mut out = vec![];
        let generated = r
            .facts
            .iter()
            .filter(|f| f.claim.status == ClaimStatus::Stated)
            .take(2)
            .map(|f| f.claim.value.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if !r.summary.is_empty()
            && r.summary != generated
            && !r.facts.iter().any(|f| r.summary == f.claim.value)
        {
            let mut l = Line::new(r.kind.label(), &r.summary);
            if let Some((src, p)) = r.source_id.as_deref().zip(r.source_paragraph) {
                l = l.evidence(src, p)
            }
            out.push(l);
        }
        if !r.aliases.is_empty() {
            out.push(Line::new("Другие имена", &r.aliases.join(", ")))
        }
        if !r.tags.is_empty() {
            out.push(Line::new("Теги", &r.tags.join(" · ")))
        }
        for (key, value) in &r.properties {
            out.push(Line::new(key, value));
        }
        let mut sections = BTreeMap::<(bool, String), Vec<_>>::new();
        for f in &r.facts {
            let field = f.claim.field.clone();
            let intro = field == r.kind.label()
                || matches!(
                    catalog_key(&field).as_str(),
                    "описание" | "общие сведения" | "основное" | "description" | "overview"
                );
            sections.entry((!intro, field)).or_default().push(f)
        }
        for ((_, section), mut facts) in sections {
            facts.sort_by_key(|f| {
                f.claim
                    .period
                    .as_ref()
                    .and_then(|p| p.start.or(p.observed).or(p.end))
            });
            for fact in &facts {
                let c = &fact.claim;
                let drawing = c.attributed_to.as_deref() == Some(COMIC_DRAWING_ATTRIBUTION);
                let title = if c.status == ClaimStatus::Stated {
                    section.clone()
                } else if drawing {
                    format!("{section} · Наблюдение по рисунку")
                } else {
                    format!("{section} · {}", c.status.label())
                };
                let mut text = c.value.clone();
                if let Some(who) = c.attributed_to.as_ref().filter(|_| !drawing) {
                    text.push_str(&format!(" · {who}"))
                }
                if let Some(t) = &c.time {
                    text.push_str(&format!(" · {t}"))
                }
                for ev in &c.evidence {
                    let mut l = Line::new(&title, &text).evidence(&fact.source_id, ev.paragraph);
                    l.text.push_str(&format!("\n«{}»", ev.quote));
                    out.push(l);
                }
            }
        }
        let mut edges = links(w, &r.id).collect::<Vec<_>>();
        edges.sort_by_key(|(_, other)| {
            (
                other.kind != Kind::Event,
                other.timing.year,
                other.timing.chapter,
            )
        });
        for (e, other) in edges {
            let arrow = if !e.directed {
                "↔"
            } else if e.source_id == r.id {
                "→"
            } else {
                "←"
            };
            let time = self.visible_period(e, cut).unwrap_or_default();
            let mut label = format!("{arrow} {}  {}", e.label, time.label());
            for (bound, mark) in [
                (&e.start_event_id, "с"),
                (&e.end_event_id, "до"),
                (&time.observation, "при"),
            ] {
                if let Some(a) = bound
                    .as_ref()
                    .and_then(|id| w.records.iter().find(|r| r.id == *id))
                {
                    label.push_str(&format!(" · {mark} {}", a.title))
                }
            }
            if other.kind == Kind::Event {
                label = format!("История · {} · {label}", other.timing.label)
            }
            let mut l = Line::new(&label, &other.title);
            l.link = other.id.clone();
            if let Some(ev) = &e.evidence {
                l = l.evidence(&ev.source_id, ev.paragraph)
            }
            out.push(l);
            if let Some((ev, p)) = e.evidence.as_ref().zip(time.end_paragraph) {
                out.push(
                    Line::new("Завершение связи", &other.title)
                        .evidence(time.end_source.as_deref().unwrap_or(&ev.source_id), p),
                );
            }
        }
        out
    }

    /// Display past transitions too, even when the relationship is no longer active.
    /// The caller supplies the graph restricted by disclosure, before the year filter.
    pub fn history(&self, w: &World, id: &str, cut: Cut) -> Vec<Line> {
        let mut rows = Vec::new();
        let mut add = |year: Option<i32>, mut line: Line| {
            if let Some(y) = year {
                if cut.year.is_some_and(|until| y > until) {
                    return;
                }
                line.title = format!("{y} · {}", line.title);
            } else {
                if !cut.include_unknown {
                    return;
                }
                line.title = format!("Без даты · {}", line.title);
            }
            let source = w.sources.iter().rev().position(|s| s.id == line.src);
            rows.push(((year.is_none(), year, source, line.p), line));
        };
        if let Some(record) = w.records.iter().find(|r| r.id == id) {
            for f in &record.facts {
                let c = &f.claim;
                let Some(ev) = c.evidence.first() else {
                    continue;
                };
                let year = c.period.as_ref().and_then(|t| t.start.or(t.observed));
                let title = if c.status == ClaimStatus::Stated {
                    c.field.clone()
                } else {
                    format!("{} · {}", c.field, c.status.label())
                };
                add(
                    year,
                    Line::new(&title, &c.value).evidence(&f.source_id, ev.paragraph),
                );
            }
        }
        for (edge, other) in links(w, id) {
            let time = self.visible_period(edge, cut).unwrap_or_default();
            let event = |key: &String| w.records.iter().find(|n| &n.id == key);
            let mut item = Line::new(&edge.label, &other.title);
            item.link = other.id.clone();
            if let Some(ev) = &edge.evidence {
                item = item.evidence(&ev.source_id, ev.paragraph)
            }
            let begin = edge.start_event_id.as_ref().and_then(event);
            let end = edge.end_event_id.as_ref().and_then(event);
            let start_year = time.start.or_else(|| begin.and_then(|e| e.timing.year));
            let observed = time.observed.or_else(|| {
                time.observation
                    .as_ref()
                    .and_then(event)
                    .and_then(|e| e.timing.year)
            });
            if let Some(start) = begin {
                item.text.push_str(&format!(" · {}", start.title));
            }
            if start_year.is_some() || begin.is_some() {
                item.title = format!("Начало · {}", item.title);
            } else if observed.is_some() {
                item.title = format!("Наблюдение · {}", item.title);
            }
            if start_year.is_some()
                || observed.is_some()
                || other.kind == Kind::Event
                || time.end.is_none()
            {
                add(start_year.or(observed).or(other.timing.year), item);
            }
            if time.end.is_some() || end.is_some() {
                let mut last = Line::new(&format!("Окончание · {}", edge.label), &other.title);
                last.link = other.id.clone();
                if let Some(e) = end {
                    last.text.push_str(&format!(" · {}", e.title));
                    if let Some((src, p)) = e.source_id.as_deref().zip(e.source_paragraph) {
                        last = last.evidence(src, p)
                    }
                } else if let Some(ev) = &edge.evidence {
                    last = last.evidence(
                        time.end_source.as_deref().unwrap_or(&ev.source_id),
                        time.end_paragraph.unwrap_or(ev.paragraph),
                    );
                }
                add(time.end.or_else(|| end.and_then(|e| e.timing.year)), last);
            }
        }
        rows.sort_by_key(|(key, _)| *key);
        rows.into_iter().map(|(_, item)| item).collect()
    }

    pub fn issues(&self, w: &World, r: &Record) -> Vec<Line> {
        let mut out = vec![];
        let mut report =
            |title: &str, left: String, right: String, s1: &str, p1: u32, s2: &str, p2: u32| {
                let key = format!("{title}|{s1}|{p1}|{s2}|{p2}|{left}|{right}");
                let saved = self.decisions.get(&(r.id.clone(), key.clone()));
                let label = if let Some(note) = saved {
                    format!("Проверено · {note}")
                } else {
                    format!("Проверить · {title}")
                };
                let mut a = Line::new(&label, &left).evidence(s1, p1);
                a.issue = key;
                out.push(a);
                out.push(Line::new("Сопоставить с", &right).evidence(s2, p2));
            };
        for (i, f) in r.facts.iter().enumerate() {
            let a = &f.claim;
            if a.status != ClaimStatus::Stated {
                continue;
            }
            let Some(pa) = a.evidence.first() else {
                continue;
            };
            for q in &a.questions {
                if let Some(other) = r.facts.iter().find(|g| {
                    g.source_id == f.source_id
                        && g.claim.status == ClaimStatus::Stated
                        && g.claim.value == q.other_value
                        && g.claim.evidence.contains(&q.other)
                }) {
                    report(
                        &q.question,
                        a.description(),
                        other.claim.description(),
                        &f.source_id,
                        pa.paragraph,
                        &other.source_id,
                        q.other.paragraph,
                    );
                }
            }
            let field = catalog_key(&a.field);
            for g in r.facts.iter().skip(i + 1) {
                let b = &g.claim;
                let Some(pb) = b.evidence.first() else {
                    continue;
                };
                if b.status != ClaimStatus::Stated
                    || field != catalog_key(&b.field)
                    || catalog_key(&a.value) == catalog_key(&b.value)
                {
                    continue;
                }
                let permanent = matches!(
                    field.as_str(),
                    "дата рождения"
                        | "год рождения"
                        | "место рождения"
                        | "цвет глаз"
                        | "дата основания"
                        | "birthplace"
                        | "birth date"
                );
                let concurrent = a
                    .period
                    .as_ref()
                    .zip(b.period.as_ref())
                    .is_some_and(|(x, y)| {
                        let (Some(b1), Some(b2)) = (x.start.or(x.observed), y.start.or(y.observed))
                        else {
                            return false;
                        };
                        b1.max(b2)
                            < x.end
                                .unwrap_or_else(|| {
                                    x.observed.map_or(i32::MAX, |v| v.saturating_add(1))
                                })
                                .min(y.end.unwrap_or_else(|| {
                                    y.observed.map_or(i32::MAX, |v| v.saturating_add(1))
                                }))
                    });
                if permanent
                    || concurrent
                        && matches!(
                            field.as_str(),
                            "местоположение"
                                | "местонахождение"
                                | "столица"
                                | "владелец"
                                | "правитель"
                                | "location"
                                | "owner"
                                | "возраст"
                        )
                {
                    report(
                        "Расхождение сведений",
                        a.description(),
                        b.description(),
                        &f.source_id,
                        pa.paragraph,
                        &g.source_id,
                        pb.paragraph,
                    );
                }
            }
        }
        for (e, other) in links(w, &r.id) {
            let Some(proof) = &e.evidence else { continue };
            let event = |id: &String| w.records.iter().find(|r| r.id == *id);
            if let Some((x, y)) = e
                .start_event_id
                .as_ref()
                .and_then(event)
                .zip(e.end_event_id.as_ref().and_then(event))
            {
                if x.timing.year.zip(y.timing.year).is_some_and(|(s, t)| s > t) {
                    if let (Some(a), Some(b)) = (
                        x.source_id.as_ref().zip(x.source_paragraph),
                        y.source_id.as_ref().zip(y.source_paragraph),
                    ) {
                        report(
                            "Обратный порядок событий",
                            x.title.clone(),
                            y.title.clone(),
                            a.0,
                            a.1,
                            b.0,
                            b.1,
                        );
                    }
                }
            }
            let Some(t) = self.periods.get(&e.id) else {
                continue;
            };
            if let Some((end, p)) = t
                .end
                .zip(t.end_paragraph)
                .filter(|_| !e.end_unknown && t.end.is_some())
            {
                for (other_e, _) in
                    links(w, &r.id).filter(|(edge, who)| who.id == other.id && edge.id != e.id)
                {
                    if let Some((year, ev)) = self
                        .periods
                        .get(&other_e.id)
                        .and_then(|x| x.observed)
                        .zip(other_e.evidence.as_ref())
                    {
                        if year >= end
                            && ["использ", "примен", "use"]
                                .iter()
                                .any(|x| catalog_key(&other_e.label).contains(x))
                            && !links(w, &r.id).any(|(new, o)| {
                                o.id == other.id
                                    && new.label == e.label
                                    && self
                                        .periods
                                        .get(&new.id)
                                        .and_then(|x| x.start)
                                        .is_some_and(|s| s >= end && s <= year)
                            })
                        {
                            report(
                                "Действие после прекращения связи",
                                format!("{} · {} · до {end}", other.title, e.label),
                                format!("{} · {year}", other_e.label),
                                t.end_source.as_deref().unwrap_or(&proof.source_id),
                                p,
                                &ev.source_id,
                                ev.paragraph,
                            )
                        }
                    }
                }
            }
        }
        out
    }
}

impl Atlas {
    // Each run owns its evidence. Combine independently accepted transitions in the
    // view, so removing one source cannot destroy the earlier observation.
    fn connect_periods(&mut self, w: &World) {
        let mut groups = HashMap::<_, Vec<_>>::new();
        for e in &w.relations {
            let Some(t) = self.periods.get(&e.id) else {
                continue;
            };
            if e.start_event_id.is_some() || e.end_event_id.is_some() || e.evidence.is_none() {
                continue;
            }
            let key = (
                &e.source_id,
                &e.target_id,
                e.directed,
                catalog_key(&e.label),
            );
            if let Some(year) = t.start.filter(|_| t.end.is_none()) {
                groups.entry(key).or_default().push((year, true, e));
            } else if let Some(year) = t.end.filter(|_| t.start.is_none() && t.observed.is_none()) {
                groups.entry(key).or_default().push((year, false, e));
            }
        }
        for group in groups.values_mut() {
            group.sort_by_key(|(year, start, _)| (*year, *start));
            let mut active = Vec::new();
            for &(year, start, edge) in group.iter() {
                if start {
                    active.push(edge);
                    continue;
                }
                if active.len() == 1 {
                    let open = active[0];
                    let Some(end) = &edge.evidence else { continue };
                    let Some(begin) = &open.evidence else {
                        continue;
                    };
                    let t = self.periods.get_mut(&open.id).unwrap();
                    t.end = Some(year);
                    t.end_paragraph = Some(end.paragraph);
                    t.end_source = Some(end.source_id.clone());
                    self.ends.insert(edge.id.clone(), begin.clone());
                    self.fact_ends.insert(
                        (
                            open.source_id.clone(),
                            begin.source_id.clone(),
                            begin.paragraph,
                            t.start.unwrap(),
                        ),
                        t.clone(),
                    );
                }
                active.clear();
            }
        }
    }
    pub fn joined(&self) -> bool {
        !self.ends.is_empty()
    }
    fn end_known(&self, period: &Period, source: &str, cut: Cut) -> bool {
        period
            .end_paragraph
            .is_none_or(|p| self.known(period.end_source.as_deref().unwrap_or(source), p, cut))
    }
    pub fn chapter_start(&self, source_id: &str, paragraph: u32) -> Option<u32> {
        if paragraph == 0 {
            return None;
        }
        let positions = self.positions.get(source_id)?;
        let chapters_before = positions.partition_point(|(start, _)| *start <= paragraph);
        positions
            .get(chapters_before.saturating_sub(1))
            .map(|(start, _)| *start)
    }
    fn known(&self, src: &str, p: u32, cut: Cut) -> bool {
        cut.chapter.is_none_or(|end| {
            self.positions
                .get(src)
                .and_then(|v| {
                    v.get(
                        v.partition_point(|(start, _)| *start <= p)
                            .saturating_sub(1),
                    )
                })
                .is_some_and(|(_, idx)| *idx <= end)
        })
    }
    pub fn visible_period(&self, e: &Relation, cut: Cut) -> Option<Period> {
        let mut time = self.periods.get(&e.id)?.clone();
        if e.evidence
            .as_ref()
            .is_some_and(|ev| !self.end_known(&time, &ev.source_id, cut))
        {
            time.end = None;
            time.end_paragraph = None;
            time.end_source = None;
        }
        Some(time)
    }

    pub fn project(&self, world: &World, cut: Cut) -> World {
        let mut copy = world.clone();
        if !cut.active() && !self.joined() {
            return copy;
        }
        let mut visible = HashSet::new();
        let mut starts = HashMap::<_, usize>::new();
        for r in &world.records {
            for f in &r.facts {
                if let Some((year, ev)) = f
                    .claim
                    .period
                    .as_ref()
                    .and_then(|t| t.start)
                    .zip(f.claim.evidence.first())
                {
                    *starts
                        .entry((&r.id, &f.source_id, ev.paragraph, year))
                        .or_default() += 1;
                }
            }
        }
        for r in &mut copy.records {
            if r.archived {
                continue;
            }
            let revealed = r
                .source_id
                .as_ref()
                .zip(r.source_paragraph)
                .is_none_or(|(src, p)| self.known(src, p, cut));
            let had_facts = !r.facts.is_empty();
            r.facts.retain_mut(|f| {
                f.claim
                    .evidence
                    .retain(|e| self.known(&f.source_id, e.paragraph, cut));
                if let Some(period) = f.claim.period.as_mut() {
                    if let Some((start, item)) = period
                        .start
                        .zip(f.claim.evidence.first())
                        .filter(|_| period.end.is_none())
                    {
                        let key = (r.id.clone(), f.source_id.clone(), item.paragraph, start);
                        if let Some(bound) = self.fact_ends.get(&key).filter(|_| {
                            starts.get(&(&r.id, &f.source_id, item.paragraph, start)) == Some(&1)
                        }) {
                            *period = bound.clone();
                            f.claim.time = Some(period.label());
                        }
                    }
                    if !self.end_known(period, &f.source_id, cut) {
                        period.end = None;
                        period.end_paragraph = None;
                        period.end_source = None;
                        f.claim.time = Some(period.label());
                    }
                }
                if f.claim.evidence.is_empty() {
                    return false;
                }
                cut.year.is_none_or(|y| {
                    f.claim.period.as_ref().map_or(cut.include_unknown, |t| {
                        !t.hidden(y) && (cut.include_unknown || !t.uncertain(y))
                    })
                })
            });
            if !revealed
                || r.kind == Kind::Event
                    && cut.year.is_some_and(|y| {
                        r.timing
                            .year
                            .filter(|_| !r.timing.approximate)
                            .map_or(!cut.include_unknown, |a| a > y)
                    })
            {
                r.archived = true;
                continue;
            }
            if cut.chapter.is_some() && r.source_id.is_some() {
                if !r.aliases.is_empty() && r.kind == Kind::Character {
                    let witnesses = r
                        .facts
                        .iter()
                        .flat_map(|f| &f.claim.evidence)
                        .map(|e| e.quote.as_str())
                        .collect::<Vec<_>>();
                    if !witnesses.iter().any(|s| s.contains(&r.title)) {
                        if let Some(alias) = r
                            .aliases
                            .iter()
                            .find(|a| witnesses.iter().any(|s| s.contains(a.as_str())))
                        {
                            r.title = alias.clone()
                        } else if had_facts {
                            // An earlier anonymous mention can now belong to
                            // a named character. Keep the later name hidden.
                            r.title = format!(
                                "{} · ¶{}",
                                r.kind.label(),
                                r.source_paragraph.unwrap_or_default()
                            );
                        }
                    }
                }
                r.aliases.clear();
                r.properties.clear();
                r.tags.clear();
                if let Some(id) = &r.subcategory_id {
                    if let Some(category) = copy.subcategories.iter().find(|c| &c.id == id) {
                        r.tags.push(category.name.clone());
                    }
                }
            }
            if had_facts && cut.active() || cut.chapter.is_some() && r.source_id.is_some() {
                r.summary = r
                    .facts
                    .iter()
                    .filter(|f| f.claim.status == ClaimStatus::Stated)
                    .take(2)
                    .map(|f| f.claim.value.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            visible.insert(r.id.clone());
        }
        let records: HashMap<_, _> = world.records.iter().map(|r| (r.id.as_str(), r)).collect();
        for r in &mut copy.records {
            if r.timing
                .anchor_id
                .as_ref()
                .is_some_and(|a| !visible.contains(a))
            {
                r.timing.anchor_id = None;
                r.timing.order = None;
            }
        }
        copy.relations.retain_mut(|e| {
            if !visible.contains(&e.source_id) || !visible.contains(&e.target_id) {
                return false;
            }
            if self
                .ends
                .get(&e.id)
                .is_some_and(|ev| self.known(&ev.source_id, ev.paragraph, cut))
            {
                return false;
            }
            if let Some(proof) = &e.evidence {
                if !self.known(&proof.source_id, proof.paragraph, cut) {
                    return false;
                }
            }
            let mut t = self.visible_period(e, cut).unwrap_or_default();
            if t.end.is_some() {
                e.end_unknown = false;
            }
            if t.end.is_none() && self.periods.get(&e.id).is_some_and(|p| p.end.is_some()) {
                e.end_unknown = true;
            }
            let year = |key: &String| {
                records.get(key.as_str()).and_then(|r| {
                    if !r.timing.approximate {
                        r.timing.year
                    } else {
                        None
                    }
                })
            };
            if e.start_event_id
                .as_ref()
                .is_some_and(|id| !visible.contains(id))
            {
                if cut.year.is_some_and(|y| {
                    e.start_event_id
                        .as_ref()
                        .and_then(year)
                        .is_some_and(|s| s > y)
                }) {
                    return false;
                }
                e.start_event_id = None;
            }
            if e.end_event_id
                .as_ref()
                .is_some_and(|id| !visible.contains(id))
            {
                e.end_event_id = None;
                e.end_unknown = true;
            }
            t.start = t.start.or_else(|| e.start_event_id.as_ref().and_then(year));
            t.end = t.end.or_else(|| e.end_event_id.as_ref().and_then(year));
            t.observed = t.observed.or_else(|| {
                t.observation
                    .as_ref()
                    .filter(|id| visible.contains(*id))
                    .and_then(year)
            });
            if let Some(y) = cut.year {
                if t.hidden(y) {
                    return false;
                }
                if t.uncertain(y) {
                    if !cut.include_unknown {
                        return false;
                    }
                    e.end_unknown = true;
                }
            }
            true
        });
        copy.records.retain(|r| !r.archived);
        copy.tags = copy
            .records
            .iter()
            .flat_map(|r| r.tags.iter().cloned())
            .collect();
        copy.tags.sort();
        copy.tags.dedup();
        copy
    }

    pub fn path(
        &self,
        w: &World,
        from: &str,
        to: &str,
        depth: usize,
        directed: bool,
    ) -> Vec<(String, Option<String>)> {
        // Search over intervals as well as vertices. Disjoint paths to the same vertex must survive.
        let dates: HashMap<_, _> = w
            .records
            .iter()
            .filter(|r| !r.timing.approximate)
            .filter_map(|r| Some((&r.id, r.timing.year?)))
            .collect();
        let mut adj: HashMap<&str, Vec<(&str, &str, i32, i32)>> = HashMap::new();
        for e in &w.relations {
            let period = self.periods.get(&e.id);
            let observation = period.and_then(|t| {
                t.observed
                    .or_else(|| t.observation.as_ref().and_then(|k| dates.get(k).copied()))
            });
            let a = period
                .and_then(|t| t.start)
                .or_else(|| {
                    e.start_event_id
                        .as_ref()
                        .and_then(|k| dates.get(k).copied())
                })
                .or(observation)
                .unwrap_or(i32::MIN);
            let b = period
                .filter(|_| !e.end_unknown)
                .and_then(|t| t.end)
                .or_else(|| e.end_event_id.as_ref().and_then(|k| dates.get(k).copied()))
                .or_else(|| observation.map(|y| y.saturating_add(1)))
                .unwrap_or(i32::MAX);
            adj.entry(&e.source_id)
                .or_default()
                .push((&e.target_id, &e.id, a, b));
            if !directed || !e.directed {
                adj.entry(&e.target_id)
                    .or_default()
                    .push((&e.source_id, &e.id, a, b));
            }
        }
        let mut queue =
            VecDeque::from([(from, i32::MIN, i32::MAX, vec![(from.to_string(), None)])]);
        let mut seen: HashMap<&str, Vec<(i32, i32)>> = HashMap::new();
        while let Some((at, start, end, path)) = queue.pop_front() {
            if at == to {
                return path;
            }
            if path.len() > depth {
                continue;
            }
            for &(next, edge, a, b) in adj.get(at).into_iter().flatten() {
                let span = (a.max(start), b.min(end));
                let times = seen.entry(next).or_default();
                if span.0 >= span.1 || times.iter().any(|&(s, t)| s <= span.0 && t >= span.1) {
                    continue;
                }
                times.push(span);
                let mut next_path = path.clone();
                next_path.push((next.to_string(), Some(edge.to_string())));
                queue.push_back((next, span.0, span.1, next_path));
            }
        }
        vec![]
    }
}

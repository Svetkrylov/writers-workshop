use crate::{
    settings::{AnalysisPreferences, Result},
    view, AnalysisConfig, AnalysisFragments, AnalysisItem, AnalysisParallel, App, ArchiveWindow,
    MaintenanceConfig,
};
use slint::Model;
use std::collections::HashSet;
use writer_archive_core::analysis::maintenance::{self, MaintenanceOptions};

impl App {
    pub fn show_analysis_pipeline_settings(&self, window: &ArchiveWindow) {
        let fields = |sizes: [Option<u16>; 3]| {
            let [quick, balanced, detailed] =
                sizes.map(|size| size.map(|kib| kib.to_string()).unwrap_or_default().into());
            AnalysisFragments {
                quick,
                balanced,
                detailed,
            }
        };
        let analysis = &self.preferences.analysis;
        window.set_analysis_pipeline_config(AnalysisConfig {
            via_api: analysis.via_api,
            language: analysis.language,
            preset: AnalysisPreferences::preset_index(analysis.preset) as i32,
            parallel: AnalysisParallel {
                quick: analysis.parallel_at(0) as i32,
                balanced: analysis.parallel_at(1) as i32,
                detailed: analysis.parallel_at(2) as i32,
            },
            local: fields(analysis.local_fragments),
            remote: fields(analysis.api_fragments),
        });
        window.set_maintenance_config(MaintenanceConfig {
            duplicates: analysis.maintenance.duplicates,
            relations: analysis.maintenance.relations,
            chronology: analysis.maintenance.chronology,
            preset: AnalysisPreferences::preset_index(analysis.maintenance.preset) as i32,
        });
    }

    pub fn save_analysis_pipelines(
        &mut self,
        window: &ArchiveWindow,
        text: AnalysisConfig,
        maintenance: MaintenanceConfig,
    ) -> Result<()> {
        self.save_analysis_settings(window, text)?;
        self.save_maintenance_options(maintenance)?;
        self.show_analysis_pipeline_settings(window);
        window.set_status("Настройки конвейеров сохранены.".into());
        Ok(())
    }

    fn save_maintenance_options(
        &mut self,
        config: MaintenanceConfig,
    ) -> Result<MaintenanceOptions> {
        let options = MaintenanceOptions {
            duplicates: config.duplicates,
            relations: config.relations,
            chronology: config.chronology,
            preset: AnalysisPreferences::preset_at(config.preset),
        };
        if self.preferences.analysis.maintenance != options {
            let mut next = self.preferences.clone();
            next.analysis.maintenance = options;
            self.persist(next)?;
        }
        Ok(options)
    }

    pub fn run_maintenance(&mut self, window: &ArchiveWindow) -> Result<()> {
        let options = self.save_maintenance_options(window.get_maintenance_config())?;
        if !options.enabled() {
            return Err("Включите хотя бы один вид проверки картотеки.".into());
        }
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let project = world.project.id.clone();
        let report = maintenance::analyze(world, options);
        let actionable = report.actionable();
        self.maintenance_excluded.clear();
        self.maintenance = Some((project, report));
        self.show_maintenance(window);
        window.set_status(if actionable == 0 {
            "Проверка завершена. Изменений не предлагается.".into()
        } else {
            format!("Проверка завершена. Доступных предложений: {actionable}.").into()
        });
        Ok(())
    }

    pub fn clear_maintenance(&mut self, window: &ArchiveWindow) {
        self.maintenance = None;
        self.maintenance_excluded.clear();
        self.show_maintenance(window);
        window.set_status("".into());
    }

    pub fn show_maintenance(&self, window: &ArchiveWindow) {
        let report = self.world.as_ref().and_then(|world| {
            self.maintenance
                .as_ref()
                .and_then(|(project, report)| (&world.project.id == project).then_some(report))
        });
        let rows: Vec<_> = report.map_or_else(Vec::new, |report| {
            report
                .items
                .iter()
                .map(|item| {
                    let selectable = item.action.is_some();
                    AnalysisItem {
                        key: item.key.as_str().into(),
                        title: item.title.as_str().into(),
                        category: crate::i18n::text(item.kind.label()).into(),
                        detail: item.detail.as_str().into(),
                        checked: selectable && !self.maintenance_excluded.contains(&item.key),
                        selectable,
                    }
                })
                .collect()
        });
        window.set_maintenance_detail(
            rows.first()
                .map_or_else(Default::default, |item| item.detail.clone()),
        );
        window.set_maintenance_marked(rows.iter().filter(|item| item.checked).count() as i32);
        window.set_maintenance_row_index(0);
        window.set_maintenance_items(view::rows(rows));
        window.set_maintenance_notes(report.map_or_else(String::new, |report| {
            if report.items.is_empty() {
                format!(
                    "Проверено карточек: {} · связей: {}. Противоречий и предложений нет.",
                    report.records, report.relations
                )
            } else {
                format!(
                    "Проверено карточек: {} · связей: {}. Предложений: {} · замечаний для ручной проверки: {}.",
                    report.records,
                    report.relations,
                    report.actionable(),
                    report.items.len() - report.actionable()
                )
            }
        }).into());
    }

    pub fn toggle_maintenance_item(
        &mut self,
        window: &ArchiveWindow,
        index: i32,
        checked: bool,
        mode: i32,
    ) {
        let rows = window.get_maintenance_items();
        let index = index.max(0) as usize;
        for (row_index, row) in rows.iter().enumerate() {
            if !row.selectable || (mode != 2 && row_index != index) {
                continue;
            }
            let key = row.key.to_string();
            if checked {
                self.maintenance_excluded.remove(&key);
            } else {
                self.maintenance_excluded.insert(key);
            }
        }
        let mut marked = 0;
        for (row_index, mut row) in rows.iter().enumerate() {
            let checked = row.selectable && !self.maintenance_excluded.contains(row.key.as_str());
            marked += i32::from(checked);
            if row.checked != checked {
                row.checked = checked;
                rows.set_row_data(row_index, row);
            }
        }
        window.set_maintenance_marked(marked);
    }

    pub fn apply_maintenance(&mut self, window: &ArchiveWindow) -> Result<()> {
        let world = self.world.as_ref().ok_or("Откройте проект.")?;
        let (project, report) = self
            .maintenance
            .as_ref()
            .filter(|(project, _)| project == &world.project.id)
            .map(|(project, report)| (project.clone(), report.clone()))
            .ok_or("Сначала запустите проверку картотеки.")?;
        let keys: HashSet<_> = window
            .get_maintenance_items()
            .iter()
            .filter(|item| item.checked && item.selectable)
            .map(|item| item.key.to_string())
            .collect();
        let applied = self.archive.apply_maintenance(&project, &report, &keys)?;
        self.maintenance = None;
        self.maintenance_excluded.clear();
        self.reload(window)?;
        self.show_maintenance(window);
        window.set_status(format!(
            "Применено: объединений {} · новых связей {} · изменённых связей {} · удалённых повторов {} · уточнённых дат {}.",
            applied.merges, applied.relations_added, applied.relations_updated, applied.relations_removed, applied.timings
        ).into());
        Ok(())
    }
}

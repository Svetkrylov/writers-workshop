use crate::{
    diagnostics::{Diagnostics, Operation, Outcome},
    settings::Result,
    App, ArchiveWindow,
};

pub const GUIDE_TAB: i32 = 13;

pub fn show_diagnostics(window: &ArchiveWindow, diagnostics: &Diagnostics) {
    match diagnostics.status() {
        Ok(status) => {
            window.set_diagnostics_accepted(status.accepted);
            window.set_diagnostics_enabled(status.enabled);
            window.set_diagnostics_events(status.events as i32);
        }
        Err(_) => {
            window.set_diagnostics_accepted(false);
            window.set_diagnostics_enabled(false);
            window.set_diagnostics_events(0);
            window.set_diagnostics_status("Журнал диагностики недоступен.".into());
        }
    }
}

impl App {
    pub fn finish_onboarding(
        &mut self,
        window: &ArchiveWindow,
        destination: i32,
        completed: bool,
    ) -> Result<()> {
        let action = if completed {
            Operation::OnboardingCompleted
        } else {
            Operation::OnboardingSkipped
        };
        let measure = self.diagnostics.begin(action);
        let result = (|| {
            if !self.preferences.onboarding_seen {
                let mut next = self.preferences.clone();
                next.onboarding_seen = true;
                self.persist(next)?;
            }
            window.set_onboarding_open(false);
            match destination {
                1 => self.begin(window, 1),
                2 => self.create_sample(window),
                3 => {
                    window.set_page(4);
                    window.set_settings_tab(GUIDE_TAB);
                    Ok(())
                }
                _ => Ok(()),
            }
        })();
        self.diagnostics.complete(
            measure,
            if result.is_ok() {
                Outcome::Ok
            } else {
                Outcome::Error
            },
        );
        result
    }

    pub fn update_diagnostics(&self, window: &ArchiveWindow, consent: bool, value: bool) {
        let result = if consent {
            self.diagnostics.set_consent(value)
        } else {
            self.diagnostics.set_enabled(value)
        };
        let message = match result {
            Err(error) => error.to_string(),
            Ok(()) if consent && !value => "Согласие отозвано. Новые записи не собираются.".into(),
            Ok(()) if !consent && value => "Локальный журнал включён.".into(),
            Ok(()) if !consent => "Сбор новых записей остановлен.".into(),
            Ok(()) => "Согласие сохранено.".into(),
        };
        window.set_diagnostics_status(message.into());
        show_diagnostics(window, &self.diagnostics);
    }

    pub fn preview_diagnostics(&self, window: &ArchiveWindow) -> Result<()> {
        let preview = self.diagnostics.preview()?;
        window.set_diagnostics_preview(preview.into());
        show_diagnostics(window, &self.diagnostics);
        Ok(())
    }

    pub fn export_diagnostics(&self, window: &ArchiveWindow) -> Result<()> {
        if !self.diagnostics.status()?.accepted {
            return Err("Для экспорта отчёта необходимо согласие.".into());
        }
        let file = rfd::FileDialog::new()
            .set_title(crate::i18n::text("Сохранить отчёт диагностики"))
            .add_filter("JSON", &["json"])
            .set_file_name(crate::i18n::text("Диагностика Архива писателя.json"))
            .save_file();
        if let Some(path) = file {
            self.diagnostics.export(&path)?;
            window.set_diagnostics_status("Отчёт сохранён. Его можно передать вручную.".into());
        }
        Ok(())
    }

    pub fn clear_diagnostics(&self, window: &ArchiveWindow) -> Result<()> {
        self.diagnostics.clear()?;
        window.set_diagnostics_preview("".into());
        window.set_diagnostics_status("Локальные записи удалены.".into());
        show_diagnostics(window, &self.diagnostics);
        Ok(())
    }
}

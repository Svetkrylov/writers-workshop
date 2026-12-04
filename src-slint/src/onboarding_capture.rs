use super::*;
use crate::desktop_test::snapshot;
use std::time::Duration;

#[test]
#[ignore = "captures tutorial illustrations on an interactive Windows desktop"]
fn capture_onboarding_examples() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1300.0, 800.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(capture(&window, &app, &root)));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the capture")
}

fn capture(window: &ArchiveWindow, app: &RefCell<App>, root: &Path) -> Result<()> {
    for (index, language) in ["ru", "en"].into_iter().enumerate() {
        window.invoke_select_interface_language(index as i32);
        window.invoke_create_sample();
        let name = i18n::text("Эйра Вальд");
        let card = app
            .borrow()
            .world
            .as_ref()
            .and_then(|world| world.records.iter().find(|record| record.title == name))
            .ok_or("Example character missing")?
            .clone();
        let shot = |name| snapshot(window, &format!("{language}-{name}.png"));
        let localized = |russian, english| if index == 0 { russian } else { english };

        window.invoke_select_record(card.id.as_str().into());
        shot("catalog-before")?;
        window.invoke_begin_edit(2);
        let mut draft = window.get_draft();
        draft.title = localized("Лина Снег", "Lina Snow").into();
        draft.description = localized(
            "Дозорная северного тракта. Ищет безопасный путь через Белый хребет.",
            "A scout on the northern road. She is looking for a safe route across the White Ridge.",
        )
        .into();
        window.set_draft(draft);
        shot("catalog-after")?;
        window.set_form(0);

        window.set_page(1);
        window.set_timeline_horizontal(true);
        window.set_timeline_list(false);
        let moment = window
            .get_timeline_moments()
            .row_data(0)
            .ok_or("Example event missing")?;
        window.invoke_select_timeline_moment(moment.key);
        shot("links-before")?;
        window.set_page(2);
        window.invoke_focus_graph_node(card.id.as_str().into());
        let mut graph = window.get_graph_display();
        graph.cards = true;
        graph.depth = 1;
        graph.zoom = 80;
        window.set_graph_display(graph);
        window.invoke_save_graph_display();
        shot("links-after")?;

        window.invoke_open_writing();
        window.invoke_new_writing(false);
        let mut writing = window.get_writing_draft();
        writing.title = localized("Глава 1. Дозор", "Chapter 1. The Watch").into();
        let passage = localized(
            "У северных ворот Эйра нашла медный ключ с гербом Ордена.",
            "At the north gate, Eira found a copper key bearing the Order’s crest.",
        );
        writing.body = format!(
            "{}\n\n{passage}\n\n{}",
            localized("Пошёл мелкий снег.", "Light snow began to fall."),
            localized(
                "Она спрятала ключ и вернулась к дозору.",
                "She pocketed the key and returned to the watch."
            ),
        )
        .into();
        window.set_writing_draft(writing);
        window.invoke_change_writing(true);
        window.invoke_save_writing();
        crate::desktop_test::drag(window, &[(507.0, 391.0), (790.0, 391.0), (1060.0, 391.0)]);
        shot("writing-before")?;
        let body = window.get_writing_draft().body;
        let start = body.find(passage).ok_or("Example passage missing")?;
        window.invoke_command_writing("card".into(), start as i32, (start + passage.len()) as i32);
        shot("writing-after")?;
        window.set_form(0);

        window.invoke_open_analysis("".into());
        window.set_analysis_source_index(0);
        window.set_analysis_title(localized("На северных воротах", "At the North Gate").into());
        window.set_analysis_text(passage.into());
        window.set_local_model_name("Gemma 4 · GGUF".into());
        shot("analysis-before")?;
        let finding = localized(
            "Медный ключ с гербом Ордена",
            "Copper key bearing the Order’s crest",
        );
        let detail = localized(
            "Предложение для каталога. Эйра нашла ключ у северных ворот.\n\nСверьте описание и цитату с исходным текстом.",
            "Catalog suggestion. Eira found the key at the north gate.\n\nCheck the description and quotation against the source.",
        );
        window.set_analysis_items(view::rows(vec![AnalysisItem {
            key: "key".into(),
            title: finding.into(),
            category: i18n::text("Запись").into(),
            detail: detail.into(),
            checked: true,
            selectable: true,
        }]));
        window.set_analysis_detail(detail.into());
        window.set_analysis_row_index(0);
        window.set_analysis_marked(1);
        window.set_analysis_has_draft(true);
        shot("analysis-after")?;
        window.set_analysis_has_draft(false);

        window.invoke_open_maps();
        let map_name = localized("Белый хребет.png", "White Ridge.png");
        let path = root.join(map_name);
        image::RgbImage::from_fn(1000, 450, |x, y| {
            let bend = (x as f32 / 134.0).sin();
            let river = (y as f32 - 222.0 - 57.0 * bend).abs();
            let ridge = (y as f32 - 315.0 + 29.0 * (x as f32 / 51.0).cos()).abs();
            let contour = (ridge as u32 + (x / 8) % 12) % 21;
            image::Rgb(if river < 8.0 {
                [105, 154, 171]
            } else if ridge < 76.0 && contour < 2 {
                [174, 143, 100]
            } else if ridge < 84.0 {
                [206, 184, 145]
            } else if river < 100.0 {
                [193, 205, 166]
            } else {
                [232, 223, 195]
            })
        })
        .save(&path)?;
        app.borrow_mut().import_map_file(window, &path)?;
        shot("maps-before")?;
        window.set_map_search(i18n::text("Вельмар").into());
        window.invoke_list_map_cards();
        window.invoke_place_map_pin(1, 0.39, 0.51);
        shot("maps-after")?;

        window.set_page(4);
        window.set_settings_tab(1);
        shot("settings-before")?;
        window.set_palette_popup_index(5);
        shot("settings-after")?;
        window.set_palette_popup_index(-1);
    }
    Ok(())
}

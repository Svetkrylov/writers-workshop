use super::*;
use std::time::Duration;

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn maps_roundtrip_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка карт".into(), String::new(), true)?;
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(verify(&root, &window, &app, &project.id)));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result
        .take()
        .expect("desktop event loop ran the verification")
}

fn verify(root: &Path, window: &ArchiveWindow, app: &RefCell<App>, project: &str) -> Result<()> {
    let path = root.join("Белый хребет.png");
    let pixels = image::RgbaImage::from_fn(960, 550, |x, y| {
        let ridge = 278.0 - 57.0 * (x as f32 / 190.0).sin();
        let distance = (y as f32 - ridge).abs();
        let contour = (x + y * 2) % 39 < 2;
        image::Rgba(if distance < 8.0 {
            [116, 144, 151, 255]
        } else if distance < 92.0 && contour {
            [186, 168, 130, 255]
        } else if distance < 92.0 {
            [209, 195, 159, 255]
        } else {
            [232, 220, 187, 255]
        })
    });
    pixels.save(&path)?;
    window.invoke_open_maps();
    assert_eq!(window.get_page(), 7);
    assert!(window.get_map_picture().key.is_empty());
    let empty = window.window().take_snapshot()?;
    let paper = window.global::<Style>().get_paper();
    let width = empty.width() as usize;
    let pixel = empty.as_slice()[empty.height() as usize / 2 * width + width - 65];
    desktop_test::snapshot(window, "maps-empty.png")?;
    assert_eq!(
        (pixel.r, pixel.g, pixel.b),
        (paper.red(), paper.green(), paper.blue())
    );
    app.borrow_mut().import_map_file(window, &path)?;
    let picture = window.get_map_picture();
    assert_eq!((picture.width, picture.height), (960, 550));
    assert_eq!(picture.title, "Белый хребет");
    window.set_map_title_edit("Карта Северного королевства".into());
    window.invoke_rename_map();
    assert_eq!(
        window.get_map_picture().title,
        "Карта Северного королевства"
    );

    window.set_map_search("вЕЛЬМАР".into());
    window.invoke_list_map_cards();
    assert!(window
        .get_map_records()
        .row_data(0)
        .unwrap()
        .starts_with("Вельмар ·"));
    window.invoke_place_map_pin(1, 0.26, 0.56);
    let first = window.get_map_pin_edit();
    assert_eq!(first.record_title, "Вельмар");
    let mut edit = first.clone();
    edit.label = "Столица · capital".into();
    edit.note = "Проверить северные ворота".into();
    window.set_map_pin_edit(edit);
    window.invoke_place_map_pin(2, 0.28, 0.57);
    window.set_map_search("Серые ворота".into());
    window.invoke_list_map_cards();
    window.invoke_place_map_pin(1, 0.73, 0.44);
    assert_eq!(window.get_map_pin_edit().record_title, "Серые ворота");
    assert_eq!(window.get_map_pins().row_count(), 2);
    let filled = window.window().take_snapshot()?;
    let filled_width = filled.width() as usize;
    let margin = filled
        .as_slice()
        .chunks_exact(filled_width)
        .map(|row| {
            row.iter()
                .rposition(|p| (p.r, p.g, p.b) == (232, 220, 187))
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(0);
    assert!(
        margin > filled_width - 65,
        "map ends at {margin} of {filled_width} pixels"
    );
    desktop_test::snapshot(window, "maps.png")?;
    window.set_map_zoom_min(2);
    window.set_map_zoom_max(12_000);
    window.invoke_save_map_zoom();
    window.window().dispatch_event(slint::platform::WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(495.0, 326.0),
        delta_x: 0.0,
        delta_y: 120.0,
    });
    assert!(window.get_map_zoom() > 100);
    window.set_map_zoom(300);
    let before_pan = window.window().take_snapshot()?;
    desktop_test::drag(window, &[(495.0, 326.0), (411.0, 286.0)]);
    let after_pan = window.window().take_snapshot()?;
    assert_ne!(before_pan.as_bytes(), after_pan.as_bytes());
    window.set_map_zoom(100);

    window.set_map_mode(1);
    window.set_map_brief("Карта перевала. Покажи Вельмар к западу от ворот.".into());
    window.invoke_use_map_pin_cards();
    window.invoke_preview_map_context();
    assert_eq!(window.get_map_context_cards().row_count(), 2);
    let data: serde_json::Value = serde_json::from_str(window.get_map_payload().as_str())?;
    let cards = data["cards"].as_array().unwrap();
    assert_eq!(cards.len(), 2);
    assert!(cards.iter().all(|card| ["Вельмар", "Серые ворота"]
        .iter()
        .any(|title| card["title"] == *title)));
    assert!(data["pins"]
        .as_array()
        .unwrap()
        .iter()
        .any(|pin| pin["x"] == 0.28 && pin["y"] == 0.57));
    desktop_test::snapshot(window, "maps-prompt.png")?;

    window.set_map_mode(0);
    window.invoke_open_map_card(first.record.clone());
    assert_eq!(window.get_page(), 0);
    assert_eq!(app.borrow().selection, first.record.as_str());
    window.invoke_open_maps();
    window.invoke_archive_map();
    assert_eq!(window.get_map_names().row_count(), 0);
    window.set_map_include_archive(true);
    window.invoke_list_maps();
    assert!(window.get_map_picture().archived);
    assert_eq!(window.get_map_pins().row_count(), 2);
    window.invoke_archive_map();
    assert!(!window.get_map_picture().archived);

    let archive = Archive::new(root.join("appdata/projects"))?;
    let saved = archive.map(project, picture.key.as_str())?;
    assert_eq!(saved.image, fs::read(&path)?);
    let saved_pins = archive.map_markers(project, picture.key.as_str())?;
    let saved_pin = saved_pins
        .iter()
        .find(|pin| pin.id == first.key.as_str())
        .unwrap();
    assert_eq!(saved_pin.note, "Проверить северные ворота");
    assert_eq!(saved_pin.record_id, first.record.as_str());
    assert!((saved_pin.x - 0.28).abs() < 0.0001 && (saved_pin.y - 0.57).abs() < 0.0001);
    window.invoke_select_map_pin(first.key);
    window.invoke_delete_map_pin();
    assert_eq!(archive.map_markers(project, picture.key.as_str())?.len(), 1);
    for extension in ["jpg", "webp"] {
        let path = root.join(format!("Дополнительная карта.{extension}"));
        image::DynamicImage::ImageRgba8(pixels.clone())
            .into_rgb8()
            .save(&path)?;
        app.borrow_mut().import_map_file(window, &path)?;
        let active = window.get_map_picture();
        assert_ne!(active.key, picture.key);
        assert_eq!((active.width, active.height), (960, 550));
        assert_eq!(window.get_map_pins().row_count(), 0);
    }
    assert_eq!(window.get_map_names().row_count(), 3);
    let generated = map_renderer::Rendered {
        folder: tempfile::tempdir()?,
    };
    pixels.save(generated.path())?;
    app.borrow_mut()
        .show_generated_map(window, project, generated)?;
    assert_eq!(window.get_map_generated().width, 960);
    assert_eq!(window.get_map_names().row_count(), 3);
    window.invoke_save_generated_map();
    assert_eq!(window.get_map_names().row_count(), 4);
    assert_eq!(window.get_map_picture().title, "Сгенерированная карта");
    assert!(window.get_map_generated().key.is_empty());
    let index = window.get_map_names().iter().position(|name| name == "Карта Северного королевства").unwrap() as i32;
    window.invoke_select_map(index);
    window.invoke_delete_map(picture.key.clone());
    assert_eq!(window.get_map_names().row_count(), 3);
    assert!(archive.map(project, picture.key.as_str()).is_err());
    assert!(archive.map_markers(project, picture.key.as_str())?.is_empty());
    Ok(())
}

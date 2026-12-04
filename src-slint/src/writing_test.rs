use super::*;
use std::{io::Read, time::Duration};
use writer_archive_core::{ebooks, writing::DocumentContent};

const SAMPLE: &str = "# Летопись города\n\nЛира открыла ворота. **Страж** ответил: *Welcome home*. <u>Остров</u>.\n\n> Море помнит имена.\n\n- Первая лодка\n- Вторая лодка\n\n1. Войти в порт\n2. Найти маяк\n\n| Имя | Роль |\n| --- | --- |\n| Лира | Капитан |\n\n[Карта](https://example.org/map?a=1&b=2)\n\n## В пути\n\nСеверный ветер.";

fn set_text(window: &ArchiveWindow, text: &str) {
    let mut draft = window.get_writing_draft();
    draft.body = text.into();
    window.set_writing_draft(draft);
    window.invoke_change_writing(true);
}

fn test_window(root: &Path) -> Result<(ArchiveWindow, Rc<RefCell<App>>, String)> {
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка рукописи".into(), String::new(), false)?;
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    Ok((window, app, project.id))
}

fn verify(
    root: &Path,
    window: &ArchiveWindow,
    app: &Rc<RefCell<App>>,
    project: &str,
) -> Result<()> {
    window.invoke_open_writing();
    assert_eq!(window.get_page(), 6);
    window.invoke_new_writing(false);
    let mut document = window.get_writing_draft();
    let document_id = document.key.to_string();
    document.title = "Летопись города".into();
    document.folder = "Том 1".into();
    document.author = "Тестовый автор".into();
    window.set_writing_draft(document);
    set_text(window, SAMPLE);
    window.invoke_save_writing();
    let previous = app
        .borrow()
        .archive
        .writing_document(project, &document_id)?;
    assert_eq!(previous.info.folder, "Том 1");
    assert_eq!(previous.body, SAMPLE);

    let end = SAMPLE.find(" открыла").unwrap() as i32;
    window.invoke_command_writing("italic".into(), end - "Лира".len() as i32, end);
    assert!(window.get_writing_draft().body.contains("*Лира* открыла"));
    window.invoke_command_writing("undo".into(), 0, 0);
    assert_eq!(window.get_writing_draft().body, SAMPLE);
    window.invoke_command_writing("redo".into(), 0, 0);
    assert!(window.get_writing_draft().body.contains("*Лира* открыла"));
    window.invoke_command_writing("undo".into(), 0, 0);
    window.invoke_search_writing(0, "СТРАЖ".into(), "".into(), false, 0, 0);
    let selection = window.get_writing_selection();
    assert_eq!(
        &SAMPLE[selection.start as usize..selection.end as usize],
        "Страж"
    );
    window.invoke_command_writing("card".into(), selection.start, selection.end);
    assert_eq!(window.get_form(), 2);
    assert_eq!(window.get_draft().title, "Страж");
    window.invoke_save_draft();
    {
        let state = app.borrow();
        let world = state.world.as_ref().unwrap();
        let card = world
            .records
            .iter()
            .find(|card| card.title == "Страж")
            .unwrap();
        let source = state
            .archive
            .source(project, card.source_id.as_deref().unwrap())?;
        assert_eq!(source.body, "Страж");
        assert_eq!(card.source_paragraph, Some(1));
    }

    window.invoke_new_writing(true);
    let note = window.get_writing_draft().key.to_string();
    set_text(window, "Обсудить расписание маяка.");
    app.borrow_mut().poll_writing(window);
    window.invoke_archive_writing();
    assert!(window.get_writing_draft().archived);
    window.invoke_archive_writing();
    assert!(!window.get_writing_draft().archived);
    window.invoke_open_writing_document(document_id.as_str().into());
    window.set_writing_query("расписАНИЕ".into());
    window.set_writing_filter(2);
    window.invoke_list_writing();
    assert_eq!(
        window.get_writing_documents().row_data(0).unwrap().key,
        note
    );
    window.set_writing_query("".into());
    window.set_writing_filter(0);
    window.invoke_list_writing();
    assert_eq!(window.get_writing_draft().body, SAMPLE);

    let mut options = window.get_writing_options();
    options.allow_revise = true;
    options.allow_analyze = true;
    options.paper = "#F8F3E9".into();
    window.set_writing_options(options);
    window.invoke_save_writing_options();
    window.invoke_new_writing_prompt();
    window.set_writing_prompt(WritingPrompt {
        name: "Ясный диалог".into(),
        system: "Уточни реплику без новых подробностей.".into(),
    });
    window.invoke_save_writing_prompt();
    assert!(window
        .get_writing_prompts()
        .iter()
        .any(|prompt| prompt == "Ясный диалог"));

    let start = SAMPLE.find("Северный ветер").unwrap();
    let replacement = writing_workflow::WritingRevision {
        visual: false,
        project: project.into(),
        document: document_id.clone(),
        expected_body: SAMPLE.into(),
        range: start..SAMPLE.len(),
        selected: SAMPLE[start..].into(),
        replacement: "Ветер с севера.".into(),
    };
    app.borrow_mut()
        .finish_writing_revision(window, replacement);
    assert!(window.get_writing_has_proposal());
    window.invoke_accept_writing_revision();
    assert!(window.get_writing_draft().body.ends_with("Ветер с севера."));
    window.invoke_command_writing("undo".into(), 0, 0);
    assert_eq!(window.get_writing_draft().body, SAMPLE);
    window.invoke_search_writing(2, "маяк".into(), "створ".into(), false, 0, 0);
    assert!(window.get_writing_draft().body.contains("Найти створ"));
    window.invoke_command_writing("undo".into(), 0, 0);
    let word = SAMPLE.find("Лира открыла").unwrap() as i32;
    window.invoke_apply_writing_colour(view::color("#A23558"), word, word + "Лира".len() as i32);
    for action in ["size:18", "align:center"] {
        let selection = window.get_writing_selection();
        window.invoke_command_writing(action.into(), selection.start, selection.end);
    }
    let selection = window.get_writing_selection();
    window.invoke_writing_font(2, selection.start, selection.end);
    let formatted = window.get_writing_draft().body;
    assert_ne!(formatted, SAMPLE);
    assert_eq!(
        manuscript_format::plain(&formatted),
        manuscript_format::plain(SAMPLE)
    );
    window.invoke_save_writing();
    crate::desktop_test::snapshot(window, "writing-editor.png")?;
    let paper = || -> Result<(usize, usize, usize, usize)> {
        let frame = window.window().take_snapshot()?;
        let width = frame.width() as usize;
        let mut rect = (width, frame.height() as usize, 0, 0);
        for (index, pixel) in frame.as_slice().iter().enumerate() {
            if (pixel.r, pixel.g, pixel.b) == (248, 243, 233) {
                let (x, y) = (index % width, index / width);
                rect = (rect.0.min(x), rect.1.min(y), rect.2.max(x), rect.3.max(y));
            }
        }
        assert!(rect.2 > rect.0 && rect.3 > rect.1);
        Ok(rect)
    };
    let initial_paper = paper()?;
    assert!(
        initial_paper.2 < window.window().size().width as usize - 30,
        "{initial_paper:?}"
    );
    let frame = window.window().take_snapshot()?;
    let scale = window.window().scale_factor();
    let x = initial_paper.0 - (8.0 * scale) as usize;
    let y = (495.0 * scale) as usize;
    let pixel = frame.as_slice()[y * frame.width() as usize + x];
    let desktop_fill = window.global::<Style>().get_background();
    assert_eq!(
        (pixel.r, pixel.g, pixel.b),
        (
            desktop_fill.red(),
            desktop_fill.green(),
            desktop_fill.blue()
        )
    );
    use slint::platform::{Key, WindowEvent};
    crate::desktop_test::drag(window, &[(1160.0, 199.0)]);
    let dropdown = window.window().take_snapshot()?;
    let dropdown_highlight = window.global::<Style>().get_dropdown_selected();
    let width = dropdown.width() as usize;
    let y = (240.0 * scale) as usize;
    let option_width = dropdown.as_slice()[y * width..(y + 1) * width]
        .iter()
        .filter(|pixel| {
            (pixel.r, pixel.g, pixel.b)
                == (
                    dropdown_highlight.red(),
                    dropdown_highlight.green(),
                    dropdown_highlight.blue(),
                )
        })
        .count();
    assert!(
        option_width as f32 / scale > 145.0,
        "style menu option spans {option_width} pixels"
    );
    crate::desktop_test::snapshot(window, "writing-style-dropdown.png")?;
    window.window().dispatch_event(WindowEvent::KeyPressed {
        text: Key::Escape.into(),
    });
    for (x, expected_preview) in [
        (580.0, false),
        (647.0, false),
        (710.0, false),
        (775.0, true),
    ] {
        crate::desktop_test::drag(window, &[(x, 161.0)]);
        assert_eq!(window.get_writing_show_preview(), expected_preview);
        let current_paper = paper()?;
        // The scroll thumb can cover a few pixels of the paper's right edge.
        assert_eq!(
            (current_paper.0, current_paper.1, current_paper.3),
            (initial_paper.0, initial_paper.1, initial_paper.3),
        );
        assert!(current_paper.2.abs_diff(initial_paper.2) <= (15.0 * scale) as usize);
        if x == 710.0 {
            crate::desktop_test::snapshot(window, "writing-compact-search.png")?;
            crate::desktop_test::drag(window, &[(540.0, 199.0)]);
            for text in ["Северный ветер".into(), Key::Return.into()] {
                window
                    .window()
                    .dispatch_event(WindowEvent::KeyPressed { text });
            }
            let found = window.get_writing_selection();
            assert_eq!(
                &formatted[found.start as usize..found.end as usize],
                "Северный ветер"
            );
        }
    }
    assert!(window
        .get_writing_preview()
        .iter()
        .any(|row| row.raw == "Летопись города" && row.kind == 1));
    assert!(window.get_writing_preview().iter().any(|row| {
        row.raw.starts_with("Лира открыла")
            && row.size == 18
            && row.alignment == 1
            && row.font == "Golos Text"
    }));
    crate::desktop_test::snapshot(window, "writing-preview.png")?;
    crate::desktop_test::drag(window, &[(480.0, 525.0), (600.0, 525.0), (820.0, 525.0)]);
    assert_eq!(window.get_writing_list_preferred(), 420);
    let expanded = paper()?;
    assert!(expanded.0 > initial_paper.0 + 100);
    crate::desktop_test::drag(window, &[(680.0, 75.0)]);
    assert!(window.get_writing_list_collapsed());
    assert!(paper()?.0 < initial_paper.0 - 100);
    crate::desktop_test::snapshot(window, "writing-list-collapsed.png")?;

    let saved = app
        .borrow()
        .archive
        .writing_document(project, &document_id)?;
    assert!(app
        .borrow()
        .archive
        .update_writing_document(
            project,
            &document_id,
            saved.info.revision - 1,
            DocumentContent::default()
        )
        .is_err());
    let output = std::env::var_os("WRITER_ARCHIVE_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.to_path_buf());
    for extension in manuscript_export::FORMATS {
        manuscript_export::save(
            &output.join(format!("writing-example.{extension}")),
            extension,
            &saved,
        )?;
    }
    for extension in ["fb2", "epub"] {
        let parsed = ebooks::parse(
            extension,
            &fs::read(output.join(format!("writing-example.{extension}")))?,
        )?;
        assert!(parsed.body.contains("Welcome home") && parsed.body.contains("Северный ветер"));
    }
    let mut docx = zip::ZipArchive::new(fs::File::open(output.join("writing-example.docx"))?)?;
    let mut body = String::new();
    docx.by_name("word/document.xml")?
        .read_to_string(&mut body)?;
    assert!(
        body.contains("<w:pStyle w:val=\"Heading1\"/>")
            && body.contains("<w:tbl>")
            && body.contains("<w:hyperlink")
            && body.contains("<w:jc w:val=\"center\"/>")
            && body.contains("<w:sz w:val=\"36\"/>")
            && body.contains("<w:color w:val=\"A23558\"/>")
            && body.contains("w:ascii=\"Golos Text\"")
    );
    let fb2 = fs::read_to_string(output.join("writing-example.fb2"))?;
    assert!(fb2.contains("text-align:center;") && fb2.contains("color:#A23558;"));
    let mut epub = zip::ZipArchive::new(fs::File::open(output.join("writing-example.epub"))?)?;
    let mut html = String::new();
    epub.by_name("EPUB/text.xhtml")?.read_to_string(&mut html)?;
    assert!(
        html.contains("text-align:center;")
            && html.contains("font-size:18pt;")
            && html.contains("color:#A23558;")
    );
    let (fresh, fresh_app) = open_window(root.join("appdata"), &root.join("config"))?;
    assert_eq!(fresh.get_writing_list_preferred(), 420);
    assert!(fresh.get_writing_list_collapsed());
    fresh_app
        .borrow_mut()
        .select_writing(&fresh, &document_id)?;
    assert_eq!(fresh.get_writing_draft().body, formatted);
    assert!(fresh.get_writing_options().allow_revise);
    assert!(fresh
        .get_writing_prompts()
        .iter()
        .any(|prompt| prompt == "Ясный диалог"));
    fresh.invoke_delete_writing(document_id.as_str().into());
    assert!(fresh.get_writing_draft().key.is_empty());
    assert!(fresh_app
        .borrow()
        .archive
        .writing_document(project, &document_id)
        .is_err());
    fresh.invoke_new_writing(true);
    let note = fresh.get_writing_draft();
    assert!(note.note);
    fresh.invoke_delete_writing(note.key.clone());
    assert!(fresh_app
        .borrow()
        .archive
        .writing_document(project, &note.key)
        .is_err());
    Ok(())
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn writing_editor_roundtrip_and_exports() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let (window, app, project) = test_window(&root)?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1490.0, 920.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(verify(&root, &window, &app, &project)));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn writing_page_and_caret_follow_view_options() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, app, _) = test_window(temp.path())?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1580.0, 900.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(verify_page_options(&window, &app)));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn visually_formats_a_mouse_selection_and_continues_editing() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, _, _) = test_window(temp.path())?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1490.0, 900.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(verify_visual_formatting(&window)));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn keeps_typing_through_formatting_buttons_and_ribbon_tabs() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, _, _) = test_window(temp.path())?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1490.0, 900.0));
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        let window = weak.upgrade().expect("editor is open");
        verify_ribbon_typing(&window);
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    Ok(())
}

fn verify_ribbon_typing(window: &ArchiveWindow) {
    use crate::{desktop_test::drag, manuscript_projection::Projection};
    use slint::platform::{Key, WindowEvent};

    window.invoke_open_writing();
    window.invoke_new_writing(false);
    window.set_writing_list_collapsed(true);
    let press = |text: slint::SharedString| {
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    };
    let type_text = |text: &str| {
        for ch in text.chars() {
            press(ch.to_string().into());
        }
    };
    let click = |x, y| drag(window, &[(x, y)]);

    click(330., 363.);
    type_text("Начало ");
    for x in [494., 529., 563.] {
        click(x, 232.);
    }
    assert_eq!(window.get_writing_draft().body, "Начало ");
    type_text("Слово");

    click(664., 199.);
    for key in std::iter::repeat_n(Key::DownArrow, 12).chain([Key::Return]) {
        press(key.into());
    }
    type_text("!");
    for (x, letter) in [(335., "A"), (398., "Б"), (465., "C"), (586., "Г")] {
        click(x, 160.);
        type_text(letter);
    }
    click(529., 160.);
    assert!(window.get_writing_show_preview());
    type_text("D");
    assert!(!window.get_writing_show_preview());
    click(494., 232.);
    type_text(" конец");

    let projection = Projection::new(&window.get_writing_draft().body);
    assert_eq!(projection.text, "Начало Слово!AБCГD конец");
    let marks_at = |fragment: &str| {
        let start = projection.text.find(fragment).expect("fragment was typed");
        projection.style_at(start + fragment.chars().next().unwrap().len_utf8())
    };
    let original = marks_at("Начало");
    assert!(!original.bold && !original.italic && !original.underline);
    let combined = marks_at("Слово");
    assert!(combined.bold && combined.italic && combined.underline);
    assert_eq!(combined.size, None);
    let sized = marks_at("!AБCГD");
    assert!(sized.bold && sized.italic && sized.underline);
    assert_eq!(sized.size, Some(48));
    let last = marks_at("конец");
    assert!(!last.bold && last.italic && last.underline);
    assert_eq!(last.size, Some(48));

    press(Key::Return.into());
    press(Key::Return.into());
    type_text("Абзац");
    let paragraphs = Projection::new(&window.get_writing_draft().body);
    assert_eq!(paragraphs.text, format!("{}\n\nАбзац", projection.text));
    let continued = paragraphs.style_at(paragraphs.text.len());
    assert!(!continued.bold && continued.italic && continued.underline);
    assert_eq!(continued.size, Some(48));

    let previous = window.get_writing_draft().key;
    window.invoke_new_writing(false);
    assert_ne!(
        window.get_writing_draft().key,
        previous,
        "{}",
        window.get_status()
    );
    assert!(window.get_writing_draft().body.is_empty());
    click(494., 232.);
    click(563., 232.);
    type_text("Текст");
    let fresh = Projection::new(&window.get_writing_draft().body);
    assert_eq!(fresh.text, "Текст");
    let style = fresh.style_at(fresh.text.len());
    assert!(style.bold && !style.italic && style.underline);
    assert_eq!(style.size, None);
}

fn verify_visual_formatting(window: &ArchiveWindow) -> Result<()> {
    use crate::{
        desktop_test::{drag, snapshot},
        manuscript_projection::Projection,
    };
    use slint::platform::{Key, WindowEvent};

    window.invoke_open_writing();
    window.invoke_new_writing(false);
    window.set_writing_list_collapsed(true);
    window.invoke_apply_writing_view_colour(false, view::color("#F8F3E9"));
    let plain = "Альфа и beta.";
    set_text(window, plain);
    let image = window.window().take_snapshot()?;
    let scale = window.window().scale_factor();
    let width = image.width() as usize;
    let paper = |pixel: &slint::Rgba8Pixel| (pixel.r, pixel.g, pixel.b) == (248, 243, 233);
    let y = (500.0 * scale) as usize;
    let left = image.as_slice()[y * width..(y + 1) * width]
        .iter()
        .position(paper)
        .unwrap();
    let top = image
        .as_slice()
        .chunks_exact(width)
        .position(|row| paper(&row[left + (40.0 * scale) as usize]))
        .unwrap();
    let appearance = window.get_writing_appearance();
    let measure = |caret| {
        window.invoke_measure_writing_canvas(WritingCanvasRequest {
            source: window.get_writing_draft().body,
            font: appearance.font.clone(),
            ink: appearance.ink,
            size: appearance.size,
            spacing: appearance.spacing,
            width: (appearance.width - 2 * appearance.margin) as f32,
            wrap: true,
            scale,
            caret,
            ..Default::default()
        })
    };
    let first = "Альфа".len() as i32;
    let x = left as f32 / scale + appearance.margin as f32;
    let y = top as f32 / scale + appearance.margin as f32 + 10.0;
    drag(window, &[(x + 1.0, y), (x + measure(first).caret_x, y)]);
    drag(window, &[(494.0, 232.0)]);
    let bold = Projection::new(&window.get_writing_draft().body);
    assert_eq!(bold.text, plain);
    assert!(bold
        .spans
        .iter()
        .any(|span| span.style.bold && &bold.text[span.visible.clone()] == "Альфа"));

    drag(window, &[(664.0, 199.0)]);
    for key in std::iter::repeat_n(Key::DownArrow, 12).chain([Key::Return]) {
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    }
    window.invoke_command_visual_writing("italic".into(), 0, first);
    window.invoke_command_visual_writing("underline".into(), 0, first);
    window.invoke_apply_writing_visual_colour(view::color("#1C7FBE"), 0, first);
    window.invoke_command_visual_writing("align:center".into(), 0, first);
    let formatted = window.get_writing_draft().body;
    let display = Projection::new(&formatted);
    assert_eq!(display.text, plain);
    let word = display
        .spans
        .iter()
        .find(|span| &display.text[span.visible.clone()] == "Альфа")
        .unwrap();
    assert_eq!(word.style.size, Some(48));
    assert_eq!(word.style.paragraph.align, "center");
    assert_eq!(word.style.colour(), Some("#1C7FBE"));
    assert!(word.style.italic && word.style.underline && word.style.bold);
    assert!(display.spans.iter().any(
        |span| display.text[span.visible.clone()].contains("beta") && span.style.size.is_none()
    ));
    assert!(window
        .window()
        .take_snapshot()?
        .as_slice()
        .iter()
        .any(|pixel| (pixel.r, pixel.g, pixel.b) == (28, 127, 190)));
    snapshot(window, "writing-visual-formatting.png")?;

    let end = display.raw_range(plain.len()..plain.len()).start as i32;
    window.set_writing_selection(WritingSelection {
        start: end,
        end,
        serial: 100,
    });
    window
        .window()
        .dispatch_event(WindowEvent::KeyPressed { text: " Ё".into() });
    assert_eq!(
        Projection::new(&window.get_writing_draft().body).text,
        "Альфа и beta. Ё"
    );

    let mut options = window.get_writing_options();
    assert!(!options.show_markup);
    options.show_markup = true;
    window.set_writing_options(options);
    window.invoke_save_writing_options();
    snapshot(window, "writing-source-markup.png")?;
    assert!(window.get_writing_draft().body.contains("data-wa-style"));
    Ok(())
}

fn verify_page_options(window: &ArchiveWindow, app: &RefCell<App>) -> Result<()> {
    use crate::desktop_test::{drag, snapshot};

    window.invoke_open_writing();
    window.invoke_new_writing(false);
    window.set_writing_list_collapsed(true);
    window.invoke_change_scheme(true);
    window.invoke_apply_writing_view_colour(false, view::color("#352F49"));
    window.invoke_apply_writing_view_colour(true, view::color("#EA55B8"));
    let scale = window.window().scale_factor();

    let measure = |width, size, fit| -> Result<(f32, usize)> {
        let mut options = window.get_writing_options();
        options.width = width;
        options.size = size;
        options.margin = 38;
        options.fit_width = fit;
        window.set_writing_options(options);
        window.invoke_save_writing_options();
        let frame = window.window().take_snapshot()?;
        let width = frame.width() as usize;
        let y = (500.0 * scale) as usize;
        let row = &frame.as_slice()[y * width..(y + 1) * width];
        let is_paper = |pixel: &slint::Rgba8Pixel| (pixel.r, pixel.g, pixel.b) == (53, 47, 73);
        let left = row.iter().position(is_paper).expect("page fill is visible");
        let right = row.iter().rposition(is_paper).unwrap();
        let x = left + (54.0 * scale) as usize;
        let top = frame
            .as_slice()
            .chunks_exact(width)
            .position(|row| is_paper(&row[x]))
            .unwrap();
        drag(window, &[(x as f32 / scale, top as f32 / scale + 46.0)]);
        let caret_frame = window.window().take_snapshot()?;
        let caret_height = caret_frame
            .as_slice()
            .chunks_exact(width)
            .filter(|row| {
                row[left..=right]
                    .iter()
                    .any(|pixel| (pixel.r, pixel.g, pixel.b) == (234, 85, 184))
            })
            .count();
        Ok(((right - left + 1) as f32 / scale, caret_height))
    };

    let (narrow, small) = measure(720, 16, false)?;
    assert!((narrow - 720.0).abs() <= 4.0, "page width {narrow}");
    assert!(small > 0, "the native caret must be visible");
    snapshot(window, "writing-caret-small.png")?;
    let (wide, large) = measure(1100, 42, false)?;
    assert!((wide - 1100.0).abs() <= 4.0, "page width {wide}");
    assert!(large > 2 * small, "caret heights {small}, {large}");
    snapshot(window, "writing-caret-large.png")?;
    let (fitted, _) = measure(720, 42, true)?;
    assert!(fitted > wide, "fitted {fitted}, fixed {wide}");

    drag(window, &[(529.0, 161.0)]);
    assert!(window.get_writing_show_preview());
    drag(window, &[(588.0, 161.0)]);
    assert!(!window.get_writing_show_preview());
    set_text(
        window,
        "Летопись города\n\nЛира открыла ворота.\n\nНа юге показались огни гавани.",
    );
    snapshot(window, "writing-view.png")?;
    let state = app.borrow();
    let saved = state.store.load()?.writing;
    assert_eq!(
        (saved.page_width, saved.page_margin, saved.size),
        (720, 38, 42)
    );
    assert!(saved.fit_page);
    assert_eq!(saved.paper, "#352F49");
    assert_eq!(saved.ink, "#EA55B8");
    Ok(())
}

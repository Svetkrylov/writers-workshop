use super::*;
use slint::{
    platform::{Key, PointerEventButton, WindowEvent},
    LogicalPosition,
};
use std::{io::BufWriter, time::Duration};

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn opens_and_scrolls_a_large_catalog_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, _) = open_window(temp.path().join("appdata"), &temp.path().join("config"))?;
    window.set_onboarding_open(false);
    window.set_has_project(true);
    let total = 2_048;
    window.set_records(view::rows(
        (0..total).map(|id| Item {
            key: id.to_string().into(),
            title: format!("Карточка {id}").into(),
            category: "Персонаж".into(),
            ..Default::default()
        }).collect(),
    ));
    let selected = Rc::new(RefCell::new(None));
    let latest = selected.clone();
    window.on_select_record(move |key| {
        *latest.borrow_mut() = key.parse::<usize>().ok();
    });
    window.show()?;
    window.window().set_size(slint::LogicalSize::new(960.0, 680.0));

    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some((|| -> Result<()> {
                window.window().take_snapshot()?;
                let position = (270.0, 320.0);
                drag(&window, &[position]);
                assert!(selected.borrow().is_some_and(|id| id < 20));
                window.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(position.0, position.1),
                    delta_x: 0.0,
                    delta_y: -150_000.0,
                });
                window.window().take_snapshot()?;
                drag(&window, &[position]);
                assert!(selected.borrow().is_some_and(|id| id >= total - 20));
                for index in 1..=3 {
                    window.invoke_select_interface_design(index);
                    window.window().take_snapshot()?;
                }
                Ok(())
            })()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn switches_interface_designs_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("appdata");
    let config = temp.path().join("config");
    let store = SettingsStore::open(&config)?;
    let mut prefs = store.load()?;
    prefs.demo_language = Some("ru".into());
    store.save(&prefs)?;
    let (window, _) = open_window(data.clone(), &config)?;
    window.set_onboarding_open(false);
    window.show()?;
    window.window().set_size(slint::LogicalSize::new(960.0, 680.0));

    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some((|| -> Result<()> {
                let style = window.global::<Style>();
                assert_eq!(style.get_interface_design(), 0);
                assert!(window.get_has_project());
                for (index, label) in [(0, "classic"), (1, "cabinet"), (2, "editorial"), (3, "atlas")] {
                    window.set_page(4);
                    window.set_settings_tab(0);
                    window.invoke_select_interface_design(index);
                    assert_eq!(style.get_interface_design(), index);
                    assert_eq!(window.get_settings_tab(), 0);
                    snapshot(&window, &format!("{label}-appearance.png"))?;
                    window.invoke_open_writing();
                    let doc = window.get_writing_documents().row_data(0).expect("demo manuscript");
                    window.invoke_open_writing_document(doc.key);
                    assert_eq!(window.get_page(), 6);
                    snapshot(&window, &format!("{label}-writing.png"))?;
                    if label != "classic" {
                        let focus_y = match label {
                            "cabinet" => 44.0,
                            "editorial" => 121.0,
                            "atlas" => 79.0,
                            other => panic!("unexpected non-classic design: {other}"),
                        };
                        drag(&window, &[(900.0, focus_y)]);
                        snapshot(&window, &format!("{label}-focus.png"))?;
                        window.window().dispatch_event(WindowEvent::KeyPressed {
                            text: Key::Escape.into(),
                        });
                        window.window().dispatch_event(WindowEvent::KeyReleased {
                            text: Key::Escape.into(),
                        });
                        snapshot(&window, &format!("{label}-focus-escaped.png"))?;
                    }
                    window.set_page(0);
                    snapshot(&window, &format!("{label}-catalog.png"))?;
                    open_wiki_world(&window, label)?;
                }
                window.invoke_open_maps();
                snapshot(&window, "atlas-maps.png")?;
                window.window().take_snapshot()?;
                drag(&window, &[(795.0, 168.0)]);
                snapshot(&window, "atlas-markers.png")?;
                window.set_page(2);
                snapshot(&window, "atlas-graph.png")?;
                window.window().take_snapshot()?;
                drag(&window, &[(927.0, 197.0)]);
                snapshot(&window, "atlas-graph-expanded.png")?;
                window.window().dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Escape.into(),
                });
                window.window().dispatch_event(WindowEvent::KeyReleased {
                    text: Key::Escape.into(),
                });
                window.invoke_select_interface_color_mode(1);
                assert!(!window.get_dark());
                let (reopened, _) = open_window(data, &config)?;
                assert_eq!(reopened.global::<Style>().get_interface_design(), 3);
                assert!(!reopened.get_dark());
                reopened.invoke_select_interface_design(0);
                assert_eq!(store.load()?.appearance.design, InterfaceDesign::Classic);
                Ok(())
            })()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn reviews_drafts_and_uses_configurable_shortcuts_in_native_window() -> Result<()> {
    use writer_archive_core::{
        analysis::{pipeline::analyze, PromptOverrides, PromptStage},
        analysis_history::SavedDraft,
    };
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("appdata");
    let config = temp.path().join("config");
    let archive = Archive::new(data.join("projects"))?;
    let project = archive.create("Проверка".into(), "".into(), false)?;
    let body = "Mira is a cartographer.";
    let mut draft = analyze(body, &PromptOverrides::default(), 8192, None, |stage, _, _, _, _, _| {
        Ok(match stage {
            PromptStage::Catalog => serde_json::json!({"cards":[{"kind":"character","title":"Mira",
                "aliases":[],"facts":[{"field":"Role","value":"cartographer","status":"stated","evidence":[
                    {"source_id":"source","paragraph":1,"quote":body}]}]}],"review_notes":[]}),
            PromptStage::Chronology => serde_json::json!({"events":[],"relations":[],"review_notes":[]}),
            PromptStage::Review => serde_json::json!({"decisions":[],"unresolved":[]}),
        })
    })?;
    draft.notes.push("Проверенные заметки".into());
    archive.create_analysis_draft(&project.id, &SavedDraft {
        id: "draft".into(), title: "Глава".into(), body: body.into(), source_id: None, draft,
        excluded: Default::default(), saved: Default::default(), resolved: Default::default(),
    })?;
    let (window, _) = open_window(data.clone(), &config)?;
    window.set_onboarding_open(false);
    window.invoke_open_analysis("".into());
    window.set_analysis_history(true);
    window.show()?;
    window.window().set_size(slint::LogicalSize::new(1200.0, 800.0));

    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some((|| -> Result<()> {
                assert!(window.get_analysis_marked() >= 2);
                snapshot(&window, "analysis-history.png")?;
                let old = window.get_analysis_left();
                drag(&window, &[(550.0, 325.0), (600.0, 325.0)]);
                assert!(window.get_analysis_left() > old);
                let old_right = window.get_analysis_right();
                drag(&window, &[(906.0, 325.0), (861.0, 325.0)]);
                assert!(window.get_analysis_right() > old_right);
                window.invoke_mark_analysis_item(0, false, 2);
                assert_eq!(window.get_analysis_marked(), 0);
                window.invoke_undo_analysis_marks(false);
                assert!(window.get_analysis_marked() >= 2);
                window.invoke_edit_shortcut(0, "Ctrl+L".into());
                window.invoke_save_shortcuts(false);
                drag(&window, &[(345.0, 168.0)]);
                let press = |key| {
                    for text in [Key::Control.into(), slint::SharedString::from(key)] {
                        window.window().dispatch_event(WindowEvent::KeyPressed { text });
                    }
                    for text in [slint::SharedString::from(key), Key::Control.into()] {
                        window.window().dispatch_event(WindowEvent::KeyReleased { text });
                    }
                };
                press("s");
                assert!(archive.world(&project.id)?.records.is_empty());
                press("l");
                assert_eq!(archive.world(&project.id)?.records.len(), 1);
                assert!(window.get_analysis_has_draft());
                assert!(window.get_analysis_notes().contains("Проверенные заметки"));
                window.set_analysis_has_draft(false);
                snapshot(&window, "analysis-history-empty.png")?;
                drag(&window, &[(290.0, 205.0)]);
                assert!(window.get_analysis_history(), "empty space is outside the tab");
                drag(&window, &[(290.0, 78.0)]);
                assert!(!window.get_analysis_history(), "the compact tab is still clickable");
                drag(&window, &[(195.0, 21.0)]);
                assert!(window.get_sidebar_collapsed());
                let (reopened, _) = open_window(data, &config)?;
                reopened.invoke_open_analysis("".into());
                assert!(reopened.get_sidebar_collapsed());
                assert_eq!(reopened.get_analysis_history_titles().row_count(), 1);
                assert_eq!(reopened.get_analysis_marked(), 0);
                Ok(())
            })()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn project_management_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("appdata");
    let archive = Archive::new(data.join("projects"))?;
    let removed = archive.create("Удаляемый том".into(), String::new(), false)?;
    let retained = archive.create("Другой том".into(), String::new(), false)?;
    let (window, app) = open_window(data, &temp.path().join("config"))?;
    window.set_onboarding_open(false);
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                let index = app.borrow().projects.iter().position(|project| project.id == removed.id).unwrap() as i32;
                window.invoke_open_project(index);
                window.invoke_begin_edit(1);
                assert_eq!(window.get_form(), 1);
                snapshot(&window, "new-project.png")?;
                window.set_form(0);
                window.set_page(4);
                window.set_settings_tab(3);
                snapshot(&window, "project-storage.png")?;
                window.invoke_remove_project(index);
                assert_eq!(app.borrow().world.as_ref().unwrap().project.id, retained.id);
                assert_eq!(window.get_projects().row_count(), 1);
                assert_eq!(archive.projects()?[0].id, retained.id);
                window.set_settings_tab(16);
                window.set_map_zoom_min(1);
                window.set_map_zoom_max(20_000);
                window.invoke_save_map_zoom();
                let saved = app.borrow().store.load()?;
                assert_eq!((saved.map_zoom.minimum, saved.map_zoom.maximum), (1, 20_000));
                snapshot(&window, "map-view-settings.png")?;
                Ok(())
            };
            output.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn opens_about_and_reads_notices_from_main_sidebar() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, _) = open_window(temp.path().join("appdata"), &temp.path().join("config"))?;
    window.set_onboarding_open(false);
    window.show()?;
    window.window().set_size(slint::LogicalSize::new(880.0, 640.0));

    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                let about_button = (105.0, 563.0);
                let notices_button = (300.0, 523.0);
                let close_button = (580.0, 523.0);
                let page = window.get_page();
                assert_eq!(window.get_app_version(), env!("CARGO_PKG_VERSION"));
                assert_eq!(window.get_app_author(), env!("CARGO_PKG_AUTHORS"));
                let notices = window.get_about_notices();
                assert_eq!(notices.row_count(), 5);
                assert!(notices.row_data(0).unwrap().body.contains("Key_of_Stars"));
                assert!(notices.row_data(1).unwrap().body.contains("Slint Royalty-free"));
                assert!(notices
                    .iter()
                    .skip(2)
                    .all(|notice| notice.body.contains("SIL OPEN FONT LICENSE")));
                assert!(!window.get_about_open());
                drag(&window, &[about_button]);
                assert!(window.get_about_open());
                snapshot(&window, "about-ru-light.png")?;
                drag(&window, &[notices_button]);
                snapshot(&window, "notices-ru-light.png")?;
                window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Escape.into() });
                window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Escape.into() });
                assert!(!window.get_about_open());
                assert_eq!(window.get_page(), page);

                window.invoke_select_interface_language(1);
                window.invoke_change_scheme(true);
                drag(&window, &[about_button]);
                assert!(window.get_about_open());
                snapshot(&window, "about-en-dark.png")?;
                drag(&window, &[notices_button]);
                drag(&window, &[(231.0, 182.0)]);
                snapshot(&window, "notices-en-dark.png")?;
                drag(&window, &[notices_button]);
                assert!(window.get_about_open());
                drag(&window, &[close_button]);
                assert!(!window.get_about_open());
                Ok(())
            };
            output.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop and queries GitHub"]
fn searches_long_lists_and_checks_updates_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, _) = open_window(temp.path().join("appdata"), &temp.path().join("config"))?;
    window.set_onboarding_open(false);
    window.show()?;
    window.window().set_size(slint::LogicalSize::new(1200.0, 800.0));
    let titles = view::strings((0..25).map(|index| format!("Запись {index}")));
    window.set_analysis_item_texts(titles.clone());
    window.set_analysis_item_query("зАпИсь 24".into());
    assert_eq!(window.get_analysis_visible_items().iter().collect::<Vec<_>>(), vec![24]);
    window.set_source_titles(titles.clone());
    window.set_source_query("запись 24".into());
    assert_eq!(window.get_source_visible().iter().collect::<Vec<_>>(), vec![24]);
    window.set_has_project(true);
    window.set_analysis_history(true);
    window.set_analysis_has_draft(true);
    window.set_analysis_history_titles(titles);
    window.set_analysis_history_index(0);
    window.set_analysis_items(view::rows((0..25).map(|index| AnalysisItem {
        title: format!("Запись {index}").into(),
        category: "Тест".into(),
        detail: format!("Описание {index}").into(),
        checked: true,
        selectable: true,
        ..Default::default()
    }).collect()));
    window.set_analysis_item_query("".into());
    window.set_page(5);
    snapshot(&window, "analysis-long-list.png")?;
    drag(&window, &[(400.0, 145.0)]);
    snapshot(&window, "analysis-combobox-search.png")?;
    window.window().dispatch_event(WindowEvent::KeyPressed { text: "Запись 24".into() });
    window.window().dispatch_event(WindowEvent::KeyReleased { text: "Запись 24".into() });
    snapshot(&window, "analysis-combobox-filtered.png")?;
    window.window().dispatch_event(WindowEvent::KeyPressed { text: Key::Return.into() });
    window.window().dispatch_event(WindowEvent::KeyReleased { text: Key::Return.into() });
    assert_eq!(window.get_analysis_history_index(), 24);
    window.set_page(4);
    window.set_settings_tab(19);
    snapshot(&window, "updates-before-check.png")?;
    window.invoke_check_update();
    assert!(window.get_update_busy());
    snapshot(&window, "updates-checking.png")?;

    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    let timer = Rc::new(slint::Timer::default());
    let timer_handle = timer.clone();
    let attempts = Rc::new(std::cell::Cell::new(0));
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
        attempts.set(attempts.get() + 1);
        let Some(window) = weak.upgrade() else { return };
        if window.get_update_busy() && attempts.get() < 350 {
            return;
        }
        output.replace(Some((|| -> Result<()> {
            assert!(!window.get_update_busy(), "GitHub update check timed out");
            assert!(!window.get_update_status().is_empty());
            if window.get_update_available() {
                assert_ne!(window.get_update_version(), env!("CARGO_PKG_VERSION"));
                assert!(!window.get_update_notes().is_empty());
                snapshot(&window, "updates-available.png")?;
            } else {
                snapshot(&window, "updates-none.png")?;
            }
            Ok(())
        })()));
        timer_handle.stop();
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the update verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn centers_the_directional_graph_and_pans_when_it_fits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Направление связей".into(), String::new(), true)?;
    let template = archive
        .world(&project.id)?
        .records
        .into_iter()
        .find(|record| record.kind == Kind::Place)
        .unwrap();
    let card = |title: &str, kind| {
        archive.save_record(
            &project.id,
            Record {
                id: String::new(),
                title: title.into(),
                kind,
                tags: Vec::new(),
                ..template.clone()
            },
        )
    };
    let center = card("Фокус", Kind::Character)?;
    let incoming = card("Входящая", Kind::Organization)?;
    let outgoing = card("Исходящая", Kind::Lore)?;
    let reciprocal = card("Взаимная", Kind::Place)?;
    let link = |source: &Record, target: &Record| {
        archive.save_relation(
            &project.id,
            Relation {
                id: String::new(),
                source_id: source.id.clone(),
                target_id: target.id.clone(),
                label: "связь".into(),
                directed: true,
                start_event_id: None,
                end_event_id: None,
                end_unknown: false,
                evidence: None,
            },
        )
    };
    link(&incoming, &center)?;
    link(&center, &outgoing)?;
    link(&center, &reciprocal)?;
    link(&reciprocal, &center)?;
    let (window, _) = open_window(root.join("appdata"), &root.join("config"))?;
    window.set_page(2);
    window.invoke_focus_graph_node(center.id.as_str().into());
    let mut display = window.get_graph_display();
    assert!(display.directional);
    assert!(!display.incoming_on_right);
    display.cards = true;
    window.set_graph_display(display);
    window.invoke_save_graph_display();
    window.invoke_set_graph_card_colour("#811759".into());
    window.invoke_set_graph_colour(0, "#0B5D77".into());
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1450.0, 900.0));

    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                let graph = window.get_graph_board();
                let node = |id: &str| graph.nodes.iter().find(|node| node.key == id).unwrap();
                assert!(node(&incoming.id).x + node(&incoming.id).width <= node(&center.id).x);
                assert!(node(&outgoing.id).x >= node(&center.id).x + node(&center.id).width);
                assert!(node(&reciprocal.id).x + node(&reciprocal.id).width <= node(&center.id).x);
                assert_eq!(graph.edges.row_count(), 4);
                assert_eq!(graph.focused_edge, view::color("#A32800"));
                assert_ne!(graph.focused_edge, graph.edge);

                let scale = window.window().scale_factor();
                let bounds = |frame: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
                              colour: (u8, u8, u8)| {
                    let mut bounds = (f32::MAX, f32::MAX, 0.0_f32, 0.0_f32);
                    for (i, pixel) in frame.as_slice().iter().enumerate() {
                        if (pixel.r, pixel.g, pixel.b) == colour {
                            let x = (i % frame.width() as usize) as f32 / scale;
                            let y = (i / frame.width() as usize) as f32 / scale;
                            bounds = (
                                bounds.0.min(x),
                                bounds.1.min(y),
                                bounds.2.max(x),
                                bounds.3.max(y),
                            );
                        }
                    }
                    bounds
                };
                let before = window.window().take_snapshot()?;
                let canvas = bounds(&before, (11, 93, 119));
                let header = bounds(&before, (129, 23, 89));
                assert!(graph.width < canvas.2 - canvas.0 && graph.height < canvas.3 - canvas.1);
                assert!(((header.0 + header.2) / 2.0 - (canvas.0 + canvas.2) / 2.0).abs() <= 3.0);
                assert!(
                    (header.1 - 2.0 + node(&center.id).height / 2.0 - (canvas.1 + canvas.3) / 2.0)
                        .abs()
                        <= 3.0
                );
                snapshot(&window, "graph-directional-centered.png")?;
                assert!(
                    bounds(&before, (163, 40, 0)).0.is_finite()
                        && bounds(&before, (163, 40, 0)).0 < f32::MAX
                );

                let x = (canvas.0 + canvas.2) / 2.0;
                let y = canvas.1 + 35.0;
                drag(
                    &window,
                    &[(x, y), (x + 25.0, y + 20.0), (x + 60.0, y + 45.0)],
                );
                let after = window.window().take_snapshot()?;
                let shifted = bounds(&after, (129, 23, 89));
                assert!((shifted.0 - header.0 - 60.0).abs() <= 2.0);
                assert!((shifted.1 - header.1 - 45.0).abs() <= 2.0);
                snapshot(&window, "graph-directional-panned.png")?;

                let left_tint = node(&incoming.id).tint;
                let left = bounds(
                    &after,
                    (left_tint.red(), left_tint.green(), left_tint.blue()),
                );
                drag(&window, &[((left.0 + left.2) / 2.0, left.1 + 8.0)]);
                assert_eq!(window.get_graph_board().root, incoming.id);

                window.invoke_focus_graph_node(center.id.as_str().into());
                let initial = node(&incoming.id);
                let (x, y) = (initial.x - 25.0, initial.y + 15.0);
                for commit in [false, true] {
                    window.invoke_move_graph_card(incoming.id.as_str().into(), x, y, commit);
                    let moved = window
                        .get_graph_board()
                        .nodes
                        .iter()
                        .find(|node| node.key == incoming.id)
                        .unwrap();
                    assert_eq!((moved.x, moved.y), (x, y));
                }

                window.set_graph_options_open(true);
                let next_layout = || {
                    drag(&window, &[(520.0, 299.0)]);
                    for key in [Key::DownArrow, Key::Return] {
                        window
                            .window()
                            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
                        window
                            .window()
                            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
                    }
                };
                next_layout();
                let flipped = window.get_graph_board();
                let right = flipped
                    .nodes
                    .iter()
                    .find(|node| node.key == incoming.id)
                    .unwrap();
                let left = flipped
                    .nodes
                    .iter()
                    .find(|node| node.key == outgoing.id)
                    .unwrap();
                assert_eq!((right.x, right.y), (-x - initial.width, y));
                assert!(right.x > flipped.focus_x && left.x < flipped.focus_x);
                let (reopened, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert!(reopened.get_graph_display().incoming_on_right);
                snapshot(&window, "graph-directional-reversed.png")?;

                next_layout();
                let classic = window.get_graph_board();
                assert!(classic
                    .nodes
                    .iter()
                    .filter(|node| !node.focused)
                    .all(|node| node.x > classic.focus_x));
                let (reopened, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert!(!reopened.get_graph_display().directional);

                let mut display = window.get_graph_display();
                display.zoom = 20;
                window.set_graph_display(display);
                window.invoke_save_graph_display();
                drag(&window, &[(710.0, 220.0)]);
                assert_eq!(window.get_graph_display().zoom, 10);
                let (reopened, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert_eq!(reopened.get_graph_display().zoom, 10);
                window.invoke_set_graph_colour(5, "#8D176A".into());
                assert_eq!(
                    window.get_graph_board().focused_edge,
                    view::color("#8D176A")
                );

                let mut display = window.get_graph_display();
                display.zoom = 100;
                window.set_graph_display(display);
                window.invoke_save_graph_display();
                let mut wide = window.get_graph_board();
                wide.width = 14_000.0;
                wide.height = 5_000.0;
                let mut centre = wide.nodes.iter().find(|node| node.focused).unwrap();
                centre.x = (wide.width - centre.width) / 2.0;
                centre.y = (wide.height - centre.height) / 2.0;
                let expected_width = centre.width / 10.0;
                wide.nodes = view::rows(vec![centre]);
                wide.edges = Default::default();
                wide.bands = Default::default();
                window.set_graph_board(wide);
                drag(&window, &[(798.0, 220.0)]);
                let fitted = window.window().take_snapshot()?;
                let header = bounds(&fitted, (129, 23, 89));
                snapshot(&window, "graph-fit-at-10-percent.png")?;
                assert!(
                    (header.2 - header.0 - expected_width).abs() <= 4.0,
                    "fitted card bounds {header:?}, expected width {expected_width}"
                );
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn groups_timeline_events_and_edits_pictured_graph_cards() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка ленты и графа".into(), String::new(), true)?;
    let sample = archive
        .world(&project.id)?
        .records
        .into_iter()
        .find(|record| record.kind == Kind::Event)
        .unwrap();
    let event = |title: &str| {
        archive.save_record(
            &project.id,
            Record {
                id: String::new(),
                title: title.into(),
                timing: Timing {
                    year: Some(5),
                    label: "Утро пятого года".into(),
                    ..Default::default()
                },
                ..sample.clone()
            },
        )
    };
    let first = event("Общий час: ворота")?;
    let second = event("Общий час: маяк")?;
    let image_path = root.join("карточка.png");
    image::RgbaImage::from_pixel(120, 80, image::Rgba([91, 158, 195, 255])).save(&image_path)?;
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1100.0, 760.0));
    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                window.invoke_select_record(first.id.as_str().into());
                window.invoke_begin_edit(3);
                app.borrow_mut()
                    .add_card_images(&window, std::slice::from_ref(&image_path))?;
                assert_eq!(window.get_draft_pictures().row_count(), 1);
                window.invoke_save_draft();
                let asset = &archive.record_thumbnails(&project.id, Some(&first.id))?[0];
                assert_eq!(
                    archive.record_image(&project.id, &first.id, asset.image_id)?,
                    Some(fs::read(&image_path)?)
                );
                assert_eq!(
                    window
                        .get_selected_pictures()
                        .row_data(0)
                        .unwrap()
                        .size()
                        .width,
                    120
                );
                assert_eq!(window.get_selected().picture.size().width, 96);
                snapshot(&window, "catalog-picture-right.png")?;
                window.global::<Style>().set_card_picture_position(1);
                window.invoke_save_appearance();
                snapshot(&window, "catalog-picture-left.png")?;

                window.set_page(1);
                window.set_status("".into());
                window.set_timeline_horizontal(true);
                window.invoke_save_timeline_view();
                let group = window
                    .get_timeline_moments()
                    .row_data(0)
                    .expect("grouped timeline markers");
                assert_eq!(group.label, "Утро пятого года");
                assert_eq!(group.events.row_count(), 2);
                snapshot(&window, "horizontal-timeline-closed.png")?;
                drag(&window, &[(340.0, 660.0)]);
                assert_eq!(window.get_timeline_moment(), group.key);
                assert_eq!(window.get_timeline_moment_events().row_count(), 2);
                snapshot(&window, "horizontal-timeline-open.png")?;

                window.set_page(2);
                window.set_graph_editing(true);
                let mut display = window.get_graph_display();
                display.cards = true;
                display.directional = false;
                display.card_width = 250;
                display.card_height = 124;
                display.horizontal_gap = 160;
                display.vertical_gap = 42;
                window.set_graph_display(display);
                window.invoke_save_graph_display();
                drag(&window, &[(316.0, 207.0)]);
                assert_eq!(window.get_form(), 2);
                let mut draft = window.get_draft();
                draft.title = "Новая вершина".into();
                draft.description = "Подробное описание карточки с длинными предложениями. Этот текст занимает несколько строк и должен оставаться внутри карточки при любом масштабе.".into();
                window.set_draft(draft);
                window.invoke_save_draft();
                let created = window.get_graph_board().root;
                assert_eq!(window.get_graph_board().title, "Новая вершина");
                let pin = window
                    .get_graph_roots()
                    .iter()
                    .position(|label| label.starts_with(&second.title))
                    .unwrap();
                window.invoke_pin_graph_card(pin as i32);
                let header_position = |colour: (u8, u8, u8)| -> Result<(f32, f32)> {
                    let frame = window.window().take_snapshot()?;
                    let scale = window.window().scale_factor();
                    let width = frame.width() as usize;
                    let index = frame
                        .as_slice()
                        .iter()
                        .enumerate()
                        .find(|(index, pixel)| {
                            (index % width) as f32 / scale > 244.0
                                && (index / width) as f32 / scale > 278.0
                                && (pixel.r, pixel.g, pixel.b) == colour
                        })
                        .map(|(index, _)| index)
                        .ok_or("Graph header is outside the viewport")?;
                    Ok((
                        (index % width + 8) as f32 / scale,
                        (index / width + 10) as f32 / scale,
                    ))
                };
                window.invoke_set_graph_card_colour("#A5523E".into());
                drag(&window, &[(616.0, 207.0)]);
                snapshot(&window, "graph-before-link.png")?;
                assert_eq!(
                    window.get_form(),
                    0,
                    "Select the link tool in the graph toolbar"
                );
                drag(&window, &[header_position((165, 82, 62))?]);
                drag(&window, &[header_position((156, 100, 31))?]);
                assert_eq!(window.get_form(), 4);
                let mut link = window.get_draft();
                link.title = "Зажигает маяк вместе со смотрителем долгой зимней ночью".into();
                window.set_draft(link);
                window.invoke_save_draft();
                let original = window.get_graph_board();
                let from = original
                    .nodes
                    .iter()
                    .find(|node| node.key == created)
                    .unwrap();
                assert_eq!(from.width, 250.0);
                assert_eq!(from.height, 124.0);
                let wire = original.edges.row_data(0).expect("saved relation");
                assert!(wire.label.starts_with("Зажигает маяк"));
                assert!(wire.label_width > 160.0);
                let target = original
                    .nodes
                    .iter()
                    .find(|node| node.key == second.id)
                    .unwrap();
                assert!(target.x - (from.x + from.width) >= wire.label_width);

                let (x, y) = header_position((165, 82, 62))?;
                drag(
                    &window,
                    &[(x, y), (x + 38.0, y + 32.0), (x + 82.0, y + 76.0)],
                );
                let current = window.get_graph_board();
                let moved = current
                    .nodes
                    .iter()
                    .find(|node| node.key == created)
                    .unwrap();
                assert!(
                    (moved.x - from.x - 82.0).abs() <= 2.0,
                    "{} -> {}",
                    from.x,
                    moved.x
                );
                assert!((moved.y - from.y - 76.0).abs() <= 2.0);
                assert_ne!(current.edges.row_data(0).unwrap().command, wire.command);
                snapshot(&window, "graph-edited.png")?;
                let (x, y) = header_position((165, 82, 62))?;
                assert!(window.get_graph_display().wheel_zoom);
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(x, y),
                        delta_x: 0.0,
                        delta_y: 120.0,
                    });
                assert_eq!(window.get_graph_display().zoom, 110);
                let (new_x, new_y) = header_position((165, 82, 62))?;
                assert!((new_x - x).abs() <= 4.0 && (new_y - y).abs() <= 24.0);
                let mut display = window.get_graph_display();
                display.card_height = 90;
                display.zoom = 80;
                display.wheel_zoom = false;
                window.set_graph_display(display);
                window.invoke_save_graph_display();
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(510.0, 400.0),
                        delta_x: 0.0,
                        delta_y: 120.0,
                    });
                assert_eq!(window.get_graph_display().zoom, 80);
                snapshot(&window, "graph-clipped-description.png")?;

                let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert!(fresh.get_timeline_horizontal());
                assert_eq!(fresh.global::<Style>().get_card_picture_position(), 1);
                fresh.set_page(2);
                fresh.invoke_focus_graph_node(created.clone());
                assert!(fresh
                    .get_graph_board()
                    .nodes
                    .iter()
                    .any(|node| node.key == created && node.x == moved.x));
                fresh.set_page(0);
                fresh.invoke_select_record(first.id.as_str().into());
                assert_eq!(
                    fresh
                        .get_selected_pictures()
                        .row_data(0)
                        .unwrap()
                        .size()
                        .width,
                    120
                );
                fresh.invoke_begin_edit(3);
                fresh.invoke_remove_card_picture(0);
                fresh.invoke_save_draft();
                assert!(archive
                    .record_image(&project.id, &first.id, asset.image_id)?
                    .is_none());
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn opens_card_gallery_and_closes_viewer_three_ways() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка галереи".into(), String::new(), true)?;
    let card = archive
        .world(&project.id)?
        .records
        .into_iter()
        .find(|record| record.kind == Kind::Character)
        .unwrap();
    let mut image_paths = Vec::new();
    let colours = [
        [74, 160, 192, 255],
        [192, 92, 83, 255],
        [102, 151, 96, 255],
        [147, 97, 158, 255],
        [203, 140, 66, 255],
    ];
    for (index, colour) in colours.into_iter().enumerate() {
        let file = root.join(format!("иллюстрация-{index}.png"));
        image::RgbaImage::from_pixel(320, 180, image::Rgba(colour)).save(&file)?;
        image_paths.push(file);
    }

    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1800.0, 900.0));
    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                window.invoke_select_record(card.id.as_str().into());
                window.invoke_begin_edit(3);
                app.borrow_mut()
                    .add_card_images(&window, &image_paths[..1])?;
                window.invoke_change_scheme(true);
                let remove_control = LogicalPosition::new(312.0, 185.0);
                let pixel_scale = window.window().scale_factor();
                let fill = |frame: &slint::SharedPixelBuffer<slint::Rgba8Pixel>| {
                    let x = (304.0 * pixel_scale) as usize;
                    let y = (185.0 * pixel_scale) as usize;
                    frame.as_slice()[y * frame.width() as usize + x]
                };
                let plain = window.window().take_snapshot()?;
                snapshot(&window, "gallery-remove-control.png")?;
                window.window().dispatch_event(WindowEvent::PointerMoved {
                    position: remove_control,
                });
                let hovered = window.window().take_snapshot()?;
                assert_ne!(fill(&plain), fill(&hovered));
                snapshot(&window, "gallery-remove-hover.png")?;
                drag(&window, &[(remove_control.x, remove_control.y)]);
                assert_eq!(window.get_draft_pictures().row_count(), 0);
                assert_eq!(window.get_viewer_picture().size().width, 0);
                window.invoke_change_scheme(false);
                app.borrow_mut()
                    .add_card_images(&window, &image_paths[..1])?;
                window.invoke_save_draft();
                let single = window.window().take_snapshot()?;
                let scale = window.window().scale_factor();
                let width = single.width() as usize;
                let detail_start = (500.0 * scale) as usize;
                let picture_rows = single
                    .as_slice()
                    .chunks_exact(width)
                    .filter(|row| {
                        row[detail_start..]
                            .iter()
                            .any(|pixel| (pixel.r, pixel.g, pixel.b) == (74, 160, 192))
                    })
                    .count();
                snapshot(&window, "wide-single-card-image.png")?;
                assert!(
                    (357.0..=362.0).contains(&(picture_rows as f32 / scale)),
                    "painted height {}",
                    picture_rows as f32 / scale
                );

                let open = || {
                    drag(&window, &[(520.0, 350.0)]);
                    assert_eq!(window.get_viewer_picture().size().width, 320);
                };
                open();
                snapshot(&window, "card-image-modal.png")?;
                window.window().dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Escape.into(),
                });
                assert_eq!(window.get_viewer_picture().size().width, 0);
                open();
                drag(&window, &[(12.0, 12.0)]);
                assert_eq!(window.get_viewer_picture().size().width, 0);
                open();
                drag(&window, &[(900.0, 56.0)]);
                assert_eq!(window.get_viewer_picture().size().width, 320);
                drag(&window, &[(1724.0, 55.0)]);
                assert_eq!(window.get_viewer_picture().size().width, 0);

                window.invoke_begin_edit(3);
                app.borrow_mut()
                    .add_card_images(&window, &image_paths[1..])?;
                assert_eq!(window.get_draft_pictures().row_count(), 5);
                window.invoke_save_draft();
                assert_eq!(window.get_selected_pictures().row_count(), 5);
                let before = window.window().take_snapshot()?;
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(560.0, 360.0),
                        delta_x: 0.0,
                        delta_y: -450.0,
                    });
                let after = window.window().take_snapshot()?;
                let width = before.width() as usize;
                assert!((300..465).any(|line| {
                    let row = line * width;
                    before.as_slice()[row + 480..row + 880]
                        != after.as_slice()[row + 480..row + 880]
                }));
                snapshot(&window, "scrolled-card-gallery.png")?;
                let assets = archive.record_thumbnails(&project.id, Some(&card.id))?;
                let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
                fresh.invoke_select_record(card.id.as_str().into());
                assert_eq!(fresh.get_selected_pictures().row_count(), 5);
                fresh.invoke_begin_edit(3);
                fresh.invoke_remove_card_picture(1);
                assert_eq!(fresh.get_draft_pictures().row_count(), 4);
                fresh.invoke_save_draft();
                assert_eq!(fresh.get_selected_pictures().row_count(), 4);
                assert!(archive
                    .record_image(&project.id, &card.id, assets[1].image_id)?
                    .is_none());
                assert_eq!(
                    archive.record_image(&project.id, &card.id, assets[0].image_id)?,
                    Some(fs::read(&image_paths[0])?)
                );
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn focuses_themed_controls_and_scrolls_in_the_right_gutter() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка элементов".into(), String::new(), true)?;
    seed_pan_test_graph(&archive, &project.id)?;
    let (window, _) = open_window(root.join("appdata"), &root.join("config"))?;
    window.set_page(4);
    window.set_settings_tab(5);
    window.invoke_change_scheme(true);
    window.invoke_change_colour(20, "#58C9A6".into());
    window.invoke_change_colour(23, "#864ABC".into());
    window.invoke_change_colour(25, "#392A49".into());
    window.invoke_change_colour(26, "#8E709F".into());
    window.invoke_change_colour(27, "#E19F58".into());
    window.global::<Style>().set_scroll_opacity(100);
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));

    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                let focus = (88, 201, 166);
                let active = (225, 159, 88);
                let colour_in = |snapshot: &slint::SharedPixelBuffer<slint::Rgba8Pixel>,
                                 rgb,
                                 x: std::ops::Range<usize>,
                                 y: std::ops::Range<usize>| {
                    let width = snapshot.width() as usize;
                    y.into_iter().any(|row| {
                        x.clone().any(|col| {
                            let pixel = snapshot.as_slice()[row * width + col];
                            (pixel.r, pixel.g, pixel.b) == rgb
                        })
                    })
                };
                drag(&window, &[(550.0, 268.0)]);
                window.window().dispatch_event(WindowEvent::KeyPressed {
                    text: "model-check".into(),
                });
                assert_eq!(window.get_api_model(), "model-check");
                assert!(colour_in(
                    &window.window().take_snapshot()?,
                    focus,
                    470..825,
                    252..259
                ));
                snapshot(&window, "focused-input-dark.png")?;

                window.set_settings_tab(10);
                drag(&window, &[(467.0, 222.0)]);
                assert!(window.get_export_archived());
                assert!(colour_in(
                    &window.window().take_snapshot()?,
                    (134, 74, 188),
                    456..478,
                    213..231
                ));
                snapshot(&window, "focused-checkbox-dark.png")?;
                window.window().dispatch_event(WindowEvent::KeyPressed {
                    text: Key::Space.into(),
                });
                assert!(!window.get_export_archived());
                window.window().dispatch_event(WindowEvent::KeyReleased {
                    text: Key::Space.into(),
                });

                window.set_page(0);
                window.invoke_refresh_view();
                let selected = window.get_selected().key;
                let before = window.window().take_snapshot()?;
                assert!(colour_in(&before, (142, 112, 159), 443..453, 202..400));
                drag(&window, &[(448.0, 240.0), (448.0, 395.0)]);
                let after = window.window().take_snapshot()?;
                let width = before.width() as usize;
                assert!((210..540).any(|line| {
                    let row = line * width;
                    before.as_slice()[row + 244..row + 439]
                        != after.as_slice()[row + 244..row + 439]
                }));
                assert_eq!(window.get_selected().key, selected);
                assert!(colour_in(&after, active, 443..453, 202..600));
                assert!(!colour_in(&after, active, 244..439, 202..600));
                window.global::<Style>().set_scroll_opacity(55);
                assert!(!colour_in(
                    &window.window().take_snapshot()?,
                    active,
                    443..453,
                    202..600
                ));
                snapshot(&window, "catalog-right-scrollbar-dark.png")?;

                window.invoke_save_appearance();
                let (reopened, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert_eq!(reopened.global::<Style>().get_scroll_opacity(), 55);
                assert_eq!(
                    reopened.global::<Style>().get_field_focus(),
                    view::color("#58C9A6")
                );
                assert_eq!(
                    reopened.global::<Style>().get_scroll_active(),
                    view::color("#E19F58")
                );
                reopened.invoke_change_scheme(false);
                assert_eq!(
                    reopened.global::<Style>().get_field_focus(),
                    view::color("#6645CA")
                );
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn picks_palette_colours_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let (window, _) = open_window(root.join("appdata"), &root.join("config"))?;
    window.set_page(4);
    window.set_settings_tab(1);
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));
    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                let hex = |index| window.get_colours().row_data(index).unwrap().hex;
                let accent = || window.global::<Style>().get_accent();
                snapshot(&window, "palette-light.png")?;
                drag(&window, &[(816.0, 420.0)]);
                assert_eq!(window.get_palette_popup_index(), 5);
                snapshot(&window, "palette-dialog.png")?;

                // Select green on the hue strip, then vary saturation and brightness.
                drag(&window, &[(368.0, 410.0)]);
                drag(&window, &[(480.0, 270.0), (575.0, 247.0)]);
                let green = accent();
                assert!(green.green() > green.red().saturating_add(40));
                assert!(green.green() > green.blue().saturating_add(40));
                assert_eq!(view::color(&hex(5)), green);
                drag(&window, &[(575.0, 247.0), (575.0, 295.0)]);
                assert!(accent().green() < green.green());
                drag(&window, &[(575.0, 295.0), (307.0, 295.0)]);
                assert!(accent().green().saturating_sub(accent().red()) < 45);
                snapshot(&window, "palette-preview.png")?;
                let custom = hex(5);

                drag(&window, &[(623.0, 450.0)]);
                assert_eq!(window.get_palette_popup_index(), -1);

                window.invoke_change_scheme(true);
                assert_eq!(hex(5), "#A68AF0");
                window.invoke_change_colour(5, "#277D6B".into());
                window.invoke_change_colour(13, "#40334B".into());
                window.invoke_change_colour(16, "#FFAC4B".into());
                assert_eq!(accent(), view::color("#277D6B"));
                assert_eq!(
                    window.global::<Style>().get_dropdown_background(),
                    view::color("#40334B")
                );
                window.invoke_select_interface_language(1);
                assert_eq!(window.get_colours().row_data(5).unwrap().title, "Accent");
                snapshot(&window, "palette-dark-english.png")?;
                window.invoke_change_scheme(false);
                assert_eq!(hex(5), custom);
                window.set_settings_tab(0);
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(650.0, 390.0),
                        delta_x: 0.0,
                        delta_y: -900.0,
                    });
                window.window().take_snapshot()?;
                snapshot(&window, "dropdown-scrolled.png")?;
                drag(&window, &[(742.0, 464.0)]);
                snapshot(&window, "dropdown-open.png")?;
                for key in [Key::DownArrow, Key::Return] {
                    window
                        .window()
                        .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
                    window
                        .window()
                        .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
                }
                assert_eq!(window.global::<Style>().get_text_alignment(), 1);
                window.global::<Style>().set_dropdown_radius(18);
                window.invoke_save_appearance();

                let (reopened, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert_eq!(reopened.get_colours().row_data(5).unwrap().hex, custom);
                assert_eq!(reopened.global::<Style>().get_text_alignment(), 1);
                assert_eq!(reopened.global::<Style>().get_dropdown_radius(), 18);
                reopened.invoke_change_scheme(true);
                assert_eq!(reopened.get_colours().row_data(5).unwrap().hex, "#277D6B");
                assert_eq!(
                    reopened.global::<Style>().get_tag_ink(),
                    view::color("#FFAC4B")
                );
                reopened.invoke_reset_palette();
                assert_eq!(reopened.get_colours().row_data(5).unwrap().hex, "#A68AF0");
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn timeline_cutoff_and_source_scrolling() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка хронологии".into(), String::new(), true)?;
    let body = (1..=240)
        .map(|index| format!("Абзац {index}. Текст для прокрутки источника."))
        .collect::<Vec<_>>()
        .join("\n");
    let source = archive.import_source(&project.id, "Длинный источник".into(), body)?;
    let (window, _) = open_window(root.join("appdata"), &root.join("config"))?;
    window.set_page(1);
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));
    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                assert!(window.get_timeline().row_count() > 1);
                let first = window.get_timeline().row_data(0).unwrap();
                snapshot(&window, "timeline-cards.png")?;
                window.invoke_select_timeline_boundary(true, 1);
                assert_eq!(window.get_timeline().row_count(), 1);
                assert_eq!(window.get_timeline().row_data(0).unwrap().key, first.key);
                window.set_timeline_list(true);
                window.invoke_save_timeline_view();
                snapshot(&window, "timeline-list-cutoff.png")?;
                let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert_eq!(fresh.get_timeline_end(), 1);
                assert!(fresh.get_timeline_list());

                window.set_page(3);
                window.invoke_open_source(source.id.as_str().into());
                let before = window.window().take_snapshot()?;
                window
                    .window()
                    .dispatch_event(WindowEvent::PointerScrolled {
                        position: LogicalPosition::new(610.0, 360.0),
                        delta_x: 0.0,
                        delta_y: -420.0,
                    });
                let after = window.window().take_snapshot()?;
                assert_ne!(before.as_bytes(), after.as_bytes());
                snapshot(&window, "source-scrolled.png")?;
                window.invoke_open_source_fragment(source.id.as_str().into(), 240);
                assert_eq!(
                    window.get_reader_body(),
                    "Абзац 240. Текст для прокрутки источника."
                );
                assert!(window.get_reader_fragment());
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn switches_and_imports_interface_languages() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let original = archive.create(String::new(), String::new(), true)?;
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));
    let output = Rc::new(RefCell::new(None));
    let result = output.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                let locale = window.global::<I18n>();
                assert_eq!(locale.invoke_lookup("Настройки".into(), 0), "Настройки");
                window.invoke_select_interface_language(1);
                assert_eq!(locale.invoke_lookup("Настройки".into(), 0), "Settings");
                assert_eq!(window.get_catalog_kinds().row_data(0).unwrap(), "All types");
                assert!(window
                    .get_prompt_text()
                    .starts_with("Draft a fictional-world catalog"));
                assert!(archive
                    .world(&original.id)?
                    .records
                    .iter()
                    .any(|record| record.title == "Эйра Вальд"));
                snapshot(&window, "english-catalog.png")?;
                window.set_page(4);
                window.set_settings_tab(15);
                snapshot(&window, "english-language-settings.png")?;
                window.set_settings_tab(13);
                snapshot(&window, "english-guide.png")?;
                window.set_settings_tab(14);
                snapshot(&window, "english-diagnostics.png")?;
                window.set_onboarding_open(true);
                snapshot(&window, "english-welcome.png")?;
                window.invoke_finish_onboarding(2, true);
                assert_eq!(window.get_project_name(), "The Northern Crown");
                assert!(window
                    .get_records()
                    .iter()
                    .any(|record| record.title == "Eira Wald"));

                let translation = root.join("fr-test.json");
                fs::write(
                    &translation,
                    r#"{"code":"fr","name":"Français","messages":{"Настройки":"Paramètres"}}"#,
                )?;
                {
                    let mut state = app.borrow_mut();
                    let code = state.languages.import(&translation)?;
                    state.select_language(&window, code)?;
                }
                assert_eq!(locale.invoke_lookup("Настройки".into(), 0), "Paramètres");
                assert_eq!(locale.invoke_lookup("Каталог".into(), 0), "Catalog");
                let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert_eq!(fresh.get_interface_language_index(), 2);
                assert_eq!(
                    fresh.global::<I18n>().invoke_lookup("Настройки".into(), 0),
                    "Paramètres"
                );
                window.invoke_select_interface_language(0);
                assert_eq!(locale.invoke_lookup("Настройки".into(), 0), "Настройки");
                Ok(())
            };
            result.replace(Some(verify()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    output
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn onboarding_animates_and_opens_examples_from_the_guide() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let (window, _) = open_window(temp.path().join("appdata"), &temp.path().join("config"))?;
    window.set_onboarding_open(true);
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(120), move || {
        let Some(window) = weak.upgrade() else { return };
        let before = window.window().take_snapshot();
        let weak = window.as_weak();
        slint::Timer::single_shot(Duration::from_millis(4840), move || {
            if let Some(window) = weak.upgrade() {
                let verify = || -> Result<()> {
                    let before = before?;
                    let after = window.window().take_snapshot()?;
                    let width = before.width() as usize;
                    let changed = before
                        .as_slice()
                        .chunks_exact(width)
                        .zip(after.as_slice().chunks_exact(width))
                        .skip(160)
                        .take(300)
                        .map(|(a, b)| {
                            a[130..750]
                                .iter()
                                .zip(&b[130..750])
                                .filter(|(p, q)| p != q)
                                .count()
                        })
                        .sum::<usize>();
                    assert!(
                        changed > 10_000,
                        "only {changed} pixels changed during autoplay"
                    );
                    snapshot(&window, "onboarding-animated-result.png")?;

                    drag(&window, &[(271.0, 561.0)]);
                    snapshot(&window, "onboarding-enlarged.png")?;
                    window.window().dispatch_event(WindowEvent::KeyPressed {
                        text: Key::Escape.into(),
                    });

                    window.invoke_finish_onboarding(3, true);
                    window.set_guide_topic(4);
                    drag(&window, &[(500.0, 184.0)]);
                    assert!(window.get_onboarding_open());
                    snapshot(&window, "onboarding-from-writing-guide.png")?;
                    drag(&window, &[(657.0, 42.0)]);
                    for key in [Key::DownArrow, Key::Return] {
                        window
                            .window()
                            .dispatch_event(WindowEvent::KeyPressed { text: key.into() });
                        window
                            .window()
                            .dispatch_event(WindowEvent::KeyReleased { text: key.into() });
                    }
                    assert_eq!(window.get_interface_language_index(), 1);
                    snapshot(&window, "onboarding-writing-english.png")?;
                    Ok(())
                };
                output.replace(Some(verify()));
            }
            let _ = slint::quit_event_loop();
        });
    });
    window.run()?;
    result
        .take()
        .expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn onboarding_guide_and_diagnostics_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    assert!(!app.borrow().preferences.onboarding_seen);
    window.set_onboarding_open(true);
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                snapshot(&window, "onboarding-start.png")?;
                assert!(window.get_onboarding_open());
                window.invoke_finish_onboarding(3, true);
                assert!(!window.get_onboarding_open());
                assert_eq!(window.get_page(), 4);
                assert_eq!(window.get_settings_tab(), help_workflow::GUIDE_TAB);
                assert!(app.borrow().store.load()?.onboarding_seen);
                window.set_guide_topic(2);
                snapshot(&window, "guide-graph.png")?;
                window.set_settings_tab(14);
                snapshot(&window, "diagnostics-off.png")?;
                assert!(!window.get_diagnostics_enabled());
                let db = root.join("appdata/diagnostics.sqlite3");
                assert!(!db.exists());
                window.invoke_set_diagnostics_enabled(true);
                assert!(!db.exists());
                window.invoke_set_diagnostics_consent(true);
                assert_eq!(window.get_diagnostics_events(), 0);
                window.invoke_set_diagnostics_enabled(true);
                assert!(window.get_diagnostics_enabled());
                window.invoke_create_sample();
                window.invoke_begin_edit(2);
                let private_title = "Личная заметка X919XYZ";
                let mut draft = window.get_draft();
                draft.title = private_title.into();
                draft.description = "Закрытое содержание X812XYZ".into();
                window.set_draft(draft);
                window.invoke_save_draft();
                window.set_page(4);
                window.set_settings_tab(14);
                window.invoke_preview_diagnostics();
                let preview = window.get_diagnostics_preview();
                assert!(preview.contains("save_card"));
                assert!(!preview.contains(private_title));
                assert!(!preview.contains("X812XYZ"));
                snapshot(&window, "diagnostics-on.png")?;
                let destination = root.join("diagnostics-export.json");
                app.borrow().diagnostics.export(&destination)?;
                let report = fs::read_to_string(destination)?;
                assert!(report.contains("sample_project"));
                assert!(!report.contains(private_title));
                assert!(!report.contains("X812XYZ"));
                window.invoke_set_diagnostics_consent(false);
                assert!(!window.get_diagnostics_enabled());
                let events = window.get_diagnostics_events();
                window.invoke_open_project(0);
                assert_eq!(app.borrow().diagnostics.status()?.events, events as usize);
                window.invoke_clear_diagnostics();
                assert_eq!(window.get_diagnostics_events(), 0);
                Ok(())
            };
            output.replace(Some(verify()));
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
fn resizes_panels_and_drags_graph_with_mouse() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let archive = Archive::new(root.join("appdata/projects"))?;
    let project = archive.create("Проверка панелей".into(), String::new(), true)?;
    let (graph_root, graph_target) = seed_pan_test_graph(&archive, &project.id)?;
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1550.0, 900.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(verify_panel_and_graph_drag(
                &window,
                &app,
                &root,
                &graph_root,
                &graph_target,
            )));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result
        .take()
        .expect("desktop event loop ran the verification")
}

pub(crate) fn drag(window: &ArchiveWindow, points: &[(f32, f32)]) {
    let position = |(x, y)| LogicalPosition::new(x, y);
    let start = position(points[0]);
    window
        .window()
        .dispatch_event(WindowEvent::PointerMoved { position: start });
    window.window().dispatch_event(WindowEvent::PointerPressed {
        position: start,
        button: PointerEventButton::Left,
    });
    for &point in &points[1..] {
        window.window().dispatch_event(WindowEvent::PointerMoved {
            position: position(point),
        });
    }
    window
        .window()
        .dispatch_event(WindowEvent::PointerReleased {
            position: position(*points.last().unwrap()),
            button: PointerEventButton::Left,
        });
}

fn seed_pan_test_graph(archive: &Archive, project: &str) -> Result<(String, String)> {
    let template = archive
        .world(project)?
        .records
        .into_iter()
        .find(|entry| entry.kind == Kind::Place)
        .ok_or("Missing a place in the sample project")?;
    let record = |title: String| {
        archive.save_record(
            project,
            Record {
                id: String::new(),
                title,
                ..template.clone()
            },
        )
    };
    let link = |from: &str, to: &str| {
        archive.save_relation(
            project,
            Relation {
                id: String::new(),
                source_id: from.into(),
                target_id: to.into(),
                label: "путь".into(),
                directed: true,
                start_event_id: None,
                end_event_id: None,
                end_unknown: false,
                evidence: None,
            },
        )
    };
    let root = record("Начало пути".into())?.id;
    let mut previous = root.clone();
    let mut target = String::new();
    for depth in 1..=7 {
        let next = record(format!("Участок пути {depth}"))?.id;
        link(&previous, &next)?;
        if depth == 2 {
            target = next.clone();
        }
        previous = next;
    }
    for branch in 1..=10 {
        let next = record(format!("Ответвление {branch}"))?.id;
        link(&root, &next)?;
    }
    Ok((root, target))
}

fn verify_panel_and_graph_drag(
    window: &ArchiveWindow,
    app: &RefCell<App>,
    root: &Path,
    graph_root: &str,
    graph_target: &str,
) -> Result<()> {
    assert_eq!(window.get_sidebar_preferred(), 220);
    assert_eq!(window.get_catalog_preferred(), 210);
    snapshot(window, "panels-original.png")?;

    drag(window, &[(220.0, 410.0), (255.0, 410.0), (300.0, 410.0)]);
    assert_eq!(window.get_sidebar_preferred(), 300);
    drag(window, &[(540.0, 420.0), (620.0, 420.0), (1380.0, 420.0)]);
    assert_eq!(window.get_catalog_preferred(), 840);
    snapshot(window, "panels-expanded.png")?;

    drag(window, &[(300.0, 410.0), (600.0, 410.0)]);
    assert_eq!(window.get_sidebar_preferred(), 440);
    drag(window, &[(440.0, 410.0), (100.0, 410.0)]);
    assert_eq!(window.get_sidebar_preferred(), 220);
    assert_eq!(window.get_catalog_preferred(), 840);
    drag(window, &[(1090.0, 420.0), (330.0, 420.0)]);
    assert_eq!(window.get_catalog_preferred(), 210);

    drag(window, &[(460.0, 420.0), (660.0, 420.0)]);
    assert_eq!(window.get_catalog_preferred(), 410);
    let preferences = app.borrow().store.load()?;
    assert_eq!(preferences.panel_widths.catalog, 410);
    let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
    assert_eq!(fresh.get_sidebar_preferred(), 220);
    assert_eq!(fresh.get_catalog_preferred(), 410);

    window.set_page(2);
    window.set_graph_display(GraphDisplay {
        directional: false,
        zoom: 100,
        grid: true,
        cards: true,
        depth: 7,
        ..window.get_graph_display()
    });
    window.invoke_save_graph_display();
    {
        let mut state = app.borrow_mut();
        state.focus_graph_node(window, graph_target)?;
        state.set_graph_card_colour(window, "#BD2075")?;
        state.focus_graph_node(window, graph_root)?;
    }
    let board = window.get_graph_board();
    assert!(board.width > 1600.0 && board.height > 900.0);
    let before = window.window().take_snapshot()?;
    snapshot(window, "graph-before-drag.png")?;

    drag(window, &[(1215.0, 485.0), (1173.0, 455.0), (1071.0, 389.0)]);
    let after = window.window().take_snapshot()?;
    snapshot(window, "graph-dragged.png")?;
    let scale = window.window().scale_factor();
    let node_position =
        |buffer: &slint::SharedPixelBuffer<slint::Rgba8Pixel>| -> Result<(f32, f32)> {
            let tint = buffer
                .as_slice()
                .iter()
                .position(|pixel| (pixel.r, pixel.g, pixel.b) == (189, 32, 117))
                .ok_or("The graph node is not visible")?;
            let x = (tint % buffer.width() as usize + 8) as f32 / scale;
            let y = (tint / buffer.width() as usize + 10) as f32 / scale;
            Ok((x, y))
        };
    let (before_x, before_y) = node_position(&before)?;
    let (x, y) = node_position(&after)?;
    let (dx, dy) = (before_x - x, before_y - y);
    assert!(
        (120.0..=155.0).contains(&dx) && (75.0..=110.0).contains(&dy),
        "graph movement: ({dx}, {dy})"
    );
    drag(window, &[(x, y)]);
    assert_eq!(window.get_graph_board().root, graph_target);
    window.set_graph_options_open(true);
    snapshot(window, "graph-appearance.png")?;
    Ok(())
}

#[test]
fn graph_year_cut_and_existing_event_snapshot_agree() -> Result<()> {
    use crate::{graph_filters::Filters, graph_index::GraphIndex};
    use writer_archive_core::{library::Cut, model::Relation};
    let temp = tempfile::tempdir()?;
    let archive = Archive::new(temp.path().join("projects"))?;
    let project = archive.create("Мир".into(), "".into(), true)?;
    let world = archive.world(&project.id)?;
    let people = world
        .records
        .iter()
        .filter(|r| r.kind != Kind::Event)
        .take(2)
        .collect::<Vec<_>>();
    let sample = world
        .records
        .iter()
        .find(|r| r.kind == Kind::Event)
        .unwrap();
    let event = |year| {
        archive.save_record(
            &project.id,
            Record {
                id: String::new(),
                title: format!("Событие {year}"),
                timing: Timing {
                    year: Some(year),
                    ..Default::default()
                },
                ..sample.clone()
            },
        )
    };
    let start = event(312)?;
    let end = event(314)?;
    let edge = archive.save_relation(
        &project.id,
        Relation {
            id: String::new(),
            label: "учится у".into(),
            source_id: people[0].id.clone(),
            target_id: people[1].id.clone(),
            directed: true,
            end_unknown: false,
            evidence: None,
            start_event_id: Some(start.id.clone()),
            end_event_id: Some(end.id.clone()),
        },
    )?;
    let world = archive.world(&project.id)?;
    let index = GraphIndex::new(&world);
    let atlas = archive.atlas(&world)?;
    let filters = Filters::default();
    let events = index.events(&world);
    let scope = filters.scope(&events);
    for (event, expected) in [(start, true), (end, false)] {
        let visible = atlas.project(
            &world,
            Cut {
                year: event.timing.year,
                ..Default::default()
            },
        );
        assert_eq!(visible.relations.iter().any(|e| e.id == edge.id), expected);
        let root = index.record(&world, &edge.source_id).unwrap();
        let graph = index.neighbourhood(&world, root, &scope, Some(&event.id), 1, false, None);
        assert_eq!(graph.edges.iter().any(|(e, _)| e.id == edge.id), expected);
    }
    Ok(())
}

#[test]
#[ignore = "uses native Slint window"]
fn encyclopedia_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("appdata");
    let archive = Archive::new(data.join("projects"))?;
    if let Some(path) = std::env::var_os("WORLD_SAMPLE") {
        archive.import_project(&PathBuf::from(path))?;
    } else {
        archive.create("Мир".into(), "".into(), true)?;
    }
    let (window, app) = open_window(data, &temp.path().join("config"))?;
    window.set_onboarding_open(false);
    window.invoke_open_analysis("".into());
    window.set_world_mode(true);
    window.set_world_engine(1);
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(1170.0, 815.0));
    let state = Rc::new(RefCell::new(None));
    let result = state.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(120), move || {
        if let Some(w) = weak.upgrade() {
            result.replace(Some((|| -> Result<()> {
                snapshot(&w, "world-analysis.png")?;
                w.invoke_world_open("".into());
                assert_eq!(w.get_page(), 8);
                assert!(w.get_wiki_directory());
                assert_eq!(w.get_wiki_categories().row_count(), 9);
                assert!(w.get_wiki_items().row_count() > 0);
                snapshot(&w, "wiki-directory.png")?;

                let query = std::env::var("WORLD_SAMPLE_QUERY").unwrap_or_else(|_| {
                    if std::env::var_os("WORLD_SAMPLE").is_some() {
                        "Стивенс".into()
                    } else {
                        w.get_wiki_items().row_data(0).unwrap().title.to_string()
                    }
                });
                w.set_world_query(query.as_str().into());
                w.invoke_world_refresh();
                let article = w.get_wiki_items().row_data(0).expect("search returns an article");
                assert!(article.title.contains(query.as_str()));
                w.invoke_world_open(article.id.clone());
                assert!(!w.get_wiki_directory());
                assert_eq!(w.get_world_title(), article.title);
                assert!(w.get_wiki_meta().row_count() > 0);
                assert!(w.get_world_lines().row_count() > 0);
                snapshot(&w, "wiki-article.png")?;
                if std::env::var_os("VLASTELIN_READING_UI").is_some() {
                    assert!(w.get_wiki_reading());
                    let sections = w.get_wiki_sections();
                    let names = w.get_wiki_section_names();
                    assert!(sections.row_count() > 0);
                    assert_eq!(names.row_count(), sections.row_count());
                    let mut first_proof: Option<(slint::SharedString, i32)> = None;
                    let mut non_empty_text = 0usize;
                    for i in 0..sections.row_count() {
                        let group = sections.row_data(i).unwrap();
                        if !group.heading.trim().is_empty() {
                            non_empty_text += 1;
                        }
                        for entry in group.entries.iter() {
                            if !entry.text.trim().is_empty() {
                                assert!(entry.proofs.row_count() > 0);
                                non_empty_text += 1;
                                if first_proof.is_none() {
                                    let proof = entry.proofs.row_data(0).expect("first proof row");
                                    first_proof = Some((proof.id, proof.paragraph));
                                }
                            }
                        }
                    }
                    assert!(non_empty_text > 0);
                    let proof = first_proof.expect("at least one non-empty section row with proof");
                    w.invoke_world_proof(proof.0, proof.1);
                    assert!(!w.get_world_excerpt().is_empty());
                    snapshot(&w, "wiki-reading-evidence.png")?;
                    w.set_world_excerpt("".into());
                    w.set_world_tab(9);
                    w.invoke_world_refresh();
                    assert!(w.get_wiki_sections().row_count() > 0);
                    snapshot(&w, "wiki-abilities.png")?;
                    w.set_world_tab(8);
                    w.invoke_world_refresh();
                    assert!(w.get_wiki_sections().row_count() > 0);
                    assert!(w.get_wiki_section_names().row_count() > 0);
                    snapshot(&w, "wiki-raw.png")?;
                    w.set_world_tab(0);
                    w.set_world_chapter(1);
                    w.invoke_world_time();
                    assert!(!w.get_wiki_reading());
                    w.set_world_chapter(0);
                    w.invoke_world_time();
                    w.invoke_world_open(article.id.clone());
                    assert!(w.get_wiki_reading());
                }
                if std::env::var_os("WORLD_SAMPLE").is_some() && query == "Тереза" {
                    use writer_archive_core::analysis::article_synthesis::{ArticleProposal, ArticleSection, ArticleStatement, StatementKind};
                    let seed = app.borrow().wiki_draft_seed(&w)?;
                    let first = &seed.evidence[0];
                    let proposal = ArticleProposal {
                        record_id: seed.record_id.clone(),
                        title: seed.title.clone(),
                        sections: vec![ArticleSection {
                            heading: "Проверка черновика".into(),
                            statements: vec![ArticleStatement {
                                kind: StatementKind::Direct,
                                text: first.value.clone(),
                                cited_fact_ids: vec![first.id.clone()],
                            }],
                        }],
                    };
                    app.borrow_mut().world_accept_draft(&w, &seed, proposal, Vec::new())?;
                    assert_eq!(w.get_world_tab(), 8);
                    assert!(w.get_wiki_sections().iter().any(|group| {
                        group.heading == "Проверка черновика"
                    }));
                    assert!(w.get_wiki_sections().iter().any(|group| {
                        group.entries.iter().any(|section| section.paragraph > 0)
                    }));
                    snapshot(&w, "wiki-draft.png")?;
                    w.set_world_year("-1000000".into());
                    w.set_world_unknown(false);
                    w.invoke_world_time();
                    assert!(!w.get_wiki_sections().iter().any(|group| {
                        group.heading == "Проверка черновика"
                    }));
                    w.set_world_year("".into());
                    w.set_world_unknown(true);
                    w.invoke_world_time();
                    w.invoke_world_open(article.id.clone());
                }
                w.set_world_tab(7);
                w.invoke_world_refresh();
                if let Some(proof) = w.get_wiki_sections().iter().flat_map(|group| {
                    group.entries.iter().collect::<Vec<_>>()
                }).find(|row| row.paragraph > 0) {
                    w.invoke_world_proof(proof.id, proof.paragraph);
                    assert!(!w.get_world_excerpt().is_empty());
                    snapshot(&w, "wiki-evidence.png")?;
                }
                w.invoke_wiki_catalog();
                assert_eq!(w.get_page(), 0);
                assert_eq!(w.get_selected().key, article.id);
                w.invoke_world_open(article.id);
                w.set_world_tab(4);
                w.invoke_world_refresh();
                if query == "Стивенс" {
                    assert!(w.get_world_lines().row_count() > 0);
                }
                w.set_world_tab(0);
                w.invoke_world_graph();
                assert_eq!(w.get_page(), 2);
                assert!(!w.get_graph_board().root.is_empty());
                w.set_graph_filters_open(true);
                w.set_world_chapter(1);
                w.invoke_world_time();
                if std::env::var_os("WORLD_SAMPLE_QUERY").is_none() {
                    assert!(!w.get_graph_board().root.is_empty());
                }
                w.set_world_chapter(0);
                w.invoke_world_time();
                assert!(!w.get_graph_board().root.is_empty());
                snapshot(&w, "wiki-graph.png")?;
                w.set_world_year("312".into());
                w.invoke_world_time();
                w.invoke_reset_graph_filters();
                assert!(w.get_world_year().is_empty());
                Ok(())
            })()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    state.take().ok_or("Проверка окна не запустилась.")?
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn world_analysis_form_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let data = temp.path().join("appdata");
    let archive = Archive::new(data.join("projects"))?;
    archive.create("Архив".into(), String::new(), true)?;
    let (window, _app) = open_window(data, &temp.path().join("config"))?;
    window.set_onboarding_open(false);
    window.invoke_open_analysis("".into());
    window.set_world_mode(true);
    window.set_world_engine(2);
    let compact = std::env::var_os("WRITER_COMPACT_TEST").is_some();
    if compact {
        window.global::<Style>().set_mobile_build(true);
        window.global::<Style>().set_layout_mode(1);
        window.invoke_update_layout();
    }
    window.show()?;
    if compact {
        window
            .window()
            .set_size(slint::LogicalSize::new(410.0, 715.0));
    } else {
        window
            .window()
            .set_size(slint::LogicalSize::new(1170.0, 815.0));
    }
    let state = Rc::new(RefCell::new(None));
    let result = state.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(120), move || {
        if let Some(w) = weak.upgrade() {
            result.replace(Some((|| -> Result<()> {
                if compact {
                    assert!(w.global::<Style>().get_phone_layout());
                }
                assert!(w.get_world_mode());
                assert_eq!(w.get_world_engine(), 2);
                assert!(!w.get_world_comic_input());
                assert!(!w.get_world_advanced());
                snapshot(&w, "input.png")?;
                w.set_analysis_text("Пробный короткий текст".into());
                w.set_analysis_title("Пробное название".into());
                if compact {
                    w.set_world_comic_input(true);
                } else {
                    snapshot(&w, "pasted.png")?;
                    drag(&w, &[(1050.0, 142.0)]);
                    assert!(w.get_world_comic_input());
                    assert!(!w.get_world_advanced());
                }
                snapshot(&w, "comic.png")?;
                if compact {
                    w.set_world_advanced(true);
                } else {
                    drag(&w, &[(1062.0, 301.0)]);
                    assert!(w.get_world_advanced());
                }
                w.set_world_engine(0);
                w.set_world_manga(true);
                w.set_world_limit("250".into());
                snapshot(&w, "ocr.png")?;
                w.set_world_manual(true);
                snapshot(&w, "manual.png")?;
                if compact {
                    w.set_world_comic_input(false);
                    w.set_world_advanced(false);
                } else {
                    drag(&w, &[(1050.0, 142.0)]);
                    assert!(!w.get_world_comic_input());
                    assert!(!w.get_world_advanced());
                }
                w.set_world_engine(2);
                assert_eq!(w.get_analysis_text(), "Пробный короткий текст");
                assert_eq!(w.get_analysis_title(), "Пробное название");
                assert_eq!(w.get_world_limit(), "250");
                w.set_world_limit("".into());
                w.set_analysis_sources(view::strings(["Вставленный текст".to_string(),"Моя рукопись".to_string()]));
                w.set_analysis_source_index(1);
                w.set_analysis_chapter_starts(view::strings(["Все главы".to_string(),"По списку".to_string(),"Глава 1".to_string()]));
                w.set_analysis_chapter_ends(view::strings(["До конца".to_string(),"Глава 1".to_string()]));
                w.set_analysis_chapter_from(1);
                w.set_analysis_chapter_list("1, 3–5".into());
                snapshot(&w, "book.png")?;
                w.set_local_busy(true);
                w.set_analysis_running(true);
                w.set_local_status("Извлечение сведений · 32 из 85 фрагментов".into());
                snapshot(&w, "running.png")?;
                w.set_analysis_paused(true);
                w.set_local_status("Пауза после завершения отправленных запросов.".into());
                snapshot(&w, "paused.png")?;
                if !compact {
                    drag(&w, &[(506.0, 90.0)]);
                    assert!(w.get_analysis_history());
                    snapshot(&w, "paused-history.png")?;
                    drag(&w, &[(300.0, 90.0)]);
                    assert!(w.get_world_mode() && w.get_analysis_history());
                    drag(&w, &[(411.0, 90.0)]);
                    assert!(!w.get_analysis_history() && w.get_analysis_paused());
                }
                assert_eq!(w.get_analysis_chapter_list(), "1, 3–5");
                Ok(())
            })()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    state.take().ok_or("Проверка окна не запустилась.")?
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn settings_navigation_and_button_layout() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let archive = Archive::new(temp.path().join("appdata/projects"))?;
    archive.create("Проверка интерфейса".into(), String::new(), true)?;
    let (window, app) = open_window(temp.path().join("appdata"), &temp.path().join("config"))?;
    window.show()?;
    window
        .window()
        .set_size(slint::LogicalSize::new(880.0, 640.0));
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    let root = temp.path().to_owned();
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        if let Some(window) = weak.upgrade() {
            let verify = || -> Result<()> {
                assert!(window.get_has_project());
                let viewport = window
                    .window()
                    .size()
                    .to_logical(window.window().scale_factor());
                assert!(viewport.width <= 882.0, "window width {}", viewport.width);
                window.invoke_open_writing();
                window.invoke_new_writing(false);
                window.invoke_open_maps();
                let fixture = root.join("Карта мира.png");
                image::RgbImage::from_pixel(800, 480, image::Rgb([182, 199, 183]))
                    .save(&fixture)?;
                app.borrow_mut().import_map_file(&window, &fixture)?;
                for page in [0, 1, 2, 3, 5, 6, 7] {
                    window.set_page(page);
                    snapshot(&window, &format!("audit-page-{page}.png"))?;
                }
                window.set_page(5);
                let analysis = window.window().take_snapshot()?;
                let fill = window.global::<Style>().get_field_background();
                let width = analysis.width() as usize;
                let row = analysis.height() as usize * 2 / 3;
                let pixel = analysis.as_slice()[row * width + width * 19 / 20];
                assert_eq!(
                    (pixel.r, pixel.g, pixel.b),
                    (fill.red(), fill.green(), fill.blue()),
                    "the pasted-text field reaches the right side of the analysis workspace"
                );
                window.set_page(0);
                for form in 1..=5 {
                    window.invoke_begin_edit(form);
                    snapshot(&window, &format!("audit-form-{form}.png"))?;
                    window.set_form(0);
                }
                window.set_page(4);
                for tab in (0..=12).chain([21]) {
                    window.set_settings_tab(tab);
                    snapshot(&window, &format!("audit-settings-{tab}.png"))?;
                }

                assert!(!window.get_map_render_config().enabled);
                assert_eq!(window.get_map_generator_options().row_count(), 4);
                window.invoke_select_map_generator(2);
                assert!(window.get_map_render_config().sketch);
                assert!(!window.get_map_render_config().ready);
                window.invoke_enable_map_render(true);
                assert!(window.get_map_render_config().enabled);
                assert!(!window.get_map_render_config().ready);
                assert_eq!(app.borrow().store.load()?.map_renderer.model, 2);
                assert!(app.borrow().store.load()?.map_renderer.enabled);
                window.invoke_enable_map_render(false);
                assert!(!app.borrow().store.load()?.map_renderer.enabled);

                let style = window.global::<Style>();
                style.set_text_size(20);
                style.set_button_size(30);
                style.set_spacing(24);
                window.invoke_change_scheme(true);
                window.set_settings_tab(5);
                snapshot(&window, "audit-settings-large-text.png")?;
                window.set_page(6);
                snapshot(&window, "audit-writing-large-text.png")?;
                window.set_page(2);
                snapshot(&window, "audit-graph-large-text.png")?;
                window.set_page(7);
                snapshot(&window, "audit-map-large-text.png")?;
                Ok(())
            };
            output.replace(Some(verify()));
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
fn maintenance_pipelines_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.set_onboarding_open(false);
    window.invoke_begin_edit(1);
    window.set_draft(Draft { title: "Проверка конвейеров".into(), ..Default::default() });
    window.invoke_save_draft();
    let (archive, project) = {
        let state = app.borrow();
        (state.archive.clone(), state.world.as_ref().unwrap().project.clone())
    };
    let record = |title: &str| Record {
        id: String::new(), kind: Kind::Character, custom_type_id: None, title: title.into(),
        summary: String::new(), aliases: Vec::new(), tags: Vec::new(), subcategory_id: None,
        properties: Default::default(), facts: Vec::new(), timing: Timing::default(),
        source_id: None, source_paragraph: None, archived: false, updated_at: String::new(),
    };
    archive.save_record(&project.id, record("Саша"))?;
    let mut full = record("Александр");
    full.aliases.push("Саша".into());
    archive.save_record(&project.id, full)?;
    let source = archive.import_source(
        &project.id,
        "Evidence".into(),
        "Sugar and herbs.".into(),
    )?;
    let fact = |title: &str, value: &str| {
        let mut entry = record(title);
        entry.kind = Kind::Lore;
        entry.facts.push(writer_archive_core::analysis::RecordFact {
            source_id: source.id.clone(),
            claim: writer_archive_core::analysis::Claim {
                questions: vec![],
                period: None,
                field: "composition".into(),
                value: value.into(),
                status: writer_archive_core::analysis::ClaimStatus::Stated,
                attributed_to: None,
                time: None,
                evidence: vec![writer_archive_core::analysis::Excerpt {
                    paragraph: 1,
                    quote: "Sugar and herbs.".into(),
                }],
            },
        });
        entry
    };
    let mut sugar = fact("Sugar drink", "sugar");
    sugar.aliases.push("Herbal drink".into());
    let herbal = fact("Herbal drink", "herbs");
    let sugar_claim = sugar.facts[0].claim.clone();
    let herbal_claim = herbal.facts[0].claim.clone();
    let sugar = archive.save_record(&project.id, sugar)?;
    let herbal = archive.save_record(&project.id, herbal)?;
    let reference = |key: &str, record: &Record| writer_archive_core::analysis::ReviewedReference {
        key: key.into(),
        record_id: record.id.clone(),
        kind: record.kind,
        title: record.title.clone(),
        evidence: writer_archive_core::analysis::Excerpt {
            paragraph: 1,
            quote: "Sugar and herbs.".into(),
        },
    };
    archive.append_reviewed_analysis_to_source(
        &project.id,
        &source.id,
        "Sugar and herbs.".into(),
        writer_archive_core::analysis::ReviewedAnalysis {
            records: Vec::new(),
            relations: Vec::new(),
            references: vec![reference("sugar", &sugar), reference("herbal", &herbal)],
            facts: vec![
                writer_archive_core::analysis::ReviewedFact {
                    key: "sugar-fact".into(),
                    record_key: "sugar".into(),
                    claim: sugar_claim,
                },
                writer_archive_core::analysis::ReviewedFact {
                    key: "herbal-fact".into(),
                    record_key: "herbal".into(),
                    claim: herbal_claim,
                },
            ],
            tags: Vec::new(),
        },
    )?;
    app.borrow_mut().reload(&window)?;
    window.set_page(4);
    window.set_settings_tab(18);
    let mut text = window.get_analysis_pipeline_config();
    text.via_api = true;
    text.preset = 0;
    text.remote.quick = "24".into();
    window.set_analysis_pipeline_config(text);
    window.set_maintenance_config(MaintenanceConfig {
        duplicates: true, relations: false, chronology: true, preset: 1,
    });
    window.invoke_save_analysis_pipelines();
    let saved = app.borrow().store.load()?;
    assert!(saved.analysis.via_api);
    assert!(!saved.analysis.maintenance.relations);
    assert_eq!(saved.analysis.api_fragments[0], Some(24));
    window.invoke_run_maintenance();
    assert_eq!(window.get_maintenance_items().row_count(), 2);
    assert_eq!(
        window.get_maintenance_marked(),
        1,
        "{:?}",
        window
            .get_maintenance_items()
            .iter()
            .map(|row| format!("{}: checked={}, selectable={}, {}", row.title, row.checked, row.selectable, row.detail))
            .collect::<Vec<_>>()
    );
    assert!(window.get_maintenance_items().iter().any(|row| {
        !row.selectable && !row.checked && row.detail.contains("ручн")
    }));
    window.show()?;
    window.window().set_size(slint::LogicalSize::new(1200.0, 800.0));
    window.invoke_open_analysis_settings();
    assert!(window.get_analysis_settings_open());
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(50), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some((|| -> Result<()> {
                snapshot(&window, "analysis-settings-modal.png")?;
                window.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(600.0, 450.0),
                    delta_x: 0.0,
                    delta_y: -600.0,
                });
                snapshot(&window, "analysis-settings-modal-maintenance.png")?;
                assert!(window.invoke_save_analysis_settings(
                    window.get_analysis_pipeline_config(),
                    window.get_maintenance_config(),
                ).is_empty());
                snapshot(&window, "analysis-pipelines.png")?;
                window.window().dispatch_event(WindowEvent::PointerScrolled {
                    position: LogicalPosition::new(900.0, 700.0),
                    delta_x: 0.0,
                    delta_y: -700.0,
                });
                snapshot(&window, "analysis-maintenance-results.png")?;
                window.invoke_apply_maintenance();
                let world = archive.world(&project.id)?;
                assert_eq!(world.records.iter().filter(|record| !record.archived).count(), 3);
                assert_eq!(world.records.iter().filter(|record| record.archived).count(), 1);
                assert_eq!(window.get_maintenance_items().row_count(), 0);
                window.invoke_run_maintenance();
                assert_eq!(window.get_maintenance_items().row_count(), 1);
                assert_eq!(window.get_maintenance_marked(), 0);
                let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
                assert!(fresh.get_analysis_pipeline_config().via_api);
                assert!(!fresh.get_maintenance_config().relations);
                assert_eq!(fresh.get_analysis_pipeline_config().remote.quick, "24");
                Ok(())
            })()));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result.take().expect("desktop event loop ran the verification")
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn settings_round_trip_in_native_window() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().to_owned();
    let (window, app) = open_window(root.join("appdata"), &root.join("config"))?;
    window.set_page(4);
    window.set_settings_tab(2);
    let result = Rc::new(RefCell::new(None));
    let output = result.clone();
    let weak = window.as_weak();
    slint::Timer::single_shot(Duration::from_millis(25), move || {
        if let Some(window) = weak.upgrade() {
            output.replace(Some(verify(&root, &window, &app)));
        }
        let _ = slint::quit_event_loop();
    });
    window.run()?;
    result
        .take()
        .expect("the desktop event loop ran the verification")
}

fn verify(root: &Path, window: &ArchiveWindow, app: &RefCell<App>) -> Result<()> {
    let before = window.window().take_snapshot()?;
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    for filename in ["GolosText.ttf", "SourceSerif4-Regular.otf"] {
        let path = assets.join(filename);
        let bytes = fs::read(&path)?;
        let face = ttf_parser::Face::parse(&bytes, 0)?;
        let glyphs =
            "Съешь ещё этих мягких французских булок. The quick brown fox jumps over the lazy dog.";
        assert!(glyphs
            .chars()
            .filter(|character| character.is_alphabetic())
            .all(|character| face.glyph_index(character).is_some()));
        let mut state = app.borrow_mut();
        let imported = state.fonts.import(&path)?;
        state.font_options = state.fonts.options()?;
        let index = state
            .font_options
            .iter()
            .position(|option| option.0 == imported)
            .unwrap() as i32;
        state.font_list(window);
        drop(state);
        window.invoke_set_font(filename.ends_with(".otf"), index);
    }
    assert_eq!(window.global::<Style>().get_ui_font(), "Golos Text");
    assert_eq!(
        window.global::<Style>().get_reading_font(),
        "Source Serif 4"
    );
    let after = window.window().take_snapshot()?;
    assert_ne!(before.as_bytes(), after.as_bytes());
    snapshot(window, "fonts.png")?;

    window.invoke_change_scheme(true);
    window.invoke_change_colour(5, "#8ED8BF".into());
    let style = window.global::<Style>();
    style.set_button_size(50);
    style.set_icon_size(23);
    style.set_rounding(15);
    style.set_spacing(14);
    style.set_text_size(16);
    window.invoke_save_appearance();
    window.set_settings_tab(0);
    snapshot(window, "settings.png")?;
    verify_prompts(window)?;

    let database = root.join("Миры и проекты");
    window.set_database_folder(database.to_str().unwrap().into());
    window.set_export_folder(root.to_str().unwrap().into());
    window.set_markdown(true);
    window.set_export_archived(true);
    window.invoke_save_files();
    window.invoke_begin_edit(1);
    window.set_draft(Draft {
        title: "Новый мир / New World".into(),
        ..Default::default()
    });
    window.invoke_save_draft();
    window.invoke_begin_edit(2);
    window.set_draft(Draft {
        title: "Лира / Lyra".into(),
        aliases: "Северная, North".into(),
        ..Default::default()
    });
    window.invoke_save_draft();
    assert_eq!(window.get_records().row_count(), 1);
    window.set_query("северная".into());
    window.invoke_refresh_view();
    assert_eq!(window.get_records().row_count(), 1);
    verify_catalog(window)?;

    let manuscript = root.join("Рукопись.txt");
    fs::write(&manuscript, "Рукопись / Manuscript")?;
    app.borrow_mut().import_document(&manuscript, window)?;
    let source = window.get_sources().row_data(0).unwrap();
    window.invoke_open_source_fragment(source.key, 1);
    assert_eq!(window.get_page(), 3);
    assert!(window.get_reader_title().ends_with("абзац 1"));
    assert_eq!(window.get_reader_body(), "Рукопись / Manuscript");
    let state = app.borrow();
    let world = state.world.as_ref().unwrap();
    let output = root.join("export.md");
    export::save(&output, &state.preferences.export, world, &state.archive)?;
    let text = fs::read_to_string(output)?;
    assert!(text.contains("Лира / Lyra"));
    assert!(text.contains("Подкатегория — Главные герои"));
    assert!(text.contains("Теги — Поворот, Сюжет"));
    assert!(!text.contains("Рукопись / Manuscript"));
    let with_source = settings::ExportOptions {
        markdown: false,
        source_text: true,
        ..state.preferences.export.clone()
    };
    export::save(
        &root.join("export.json"),
        &with_source,
        world,
        &state.archive,
    )?;
    let payload: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(root.join("export.json"))?)?;
    assert_eq!(payload["sources"][0]["body"], "Рукопись / Manuscript");
    assert_eq!(
        payload["subcategories"][0]["id"],
        payload["records"][0]["subcategoryId"]
    );
    assert_eq!(
        payload["tags"],
        serde_json::json!(["Отдельный тег", "Поворот", "Сюжет"])
    );
    drop(state);

    window.set_webdav_url("https://example.org/dav/".into());
    window.set_webdav_user("writer".into());
    window.invoke_save_connection(false);
    window.set_api_url("https://example.org/v1".into());
    window.set_api_model("example-model".into());
    window.set_api_max_tokens("12288".into());
    window.invoke_save_connection(true);
    window.set_api_max_tokens("0".into());
    window.invoke_save_connection(true);
    let (fresh, reopened) = open_window(root.join("appdata"), &root.join("config"))?;
    assert_eq!(fresh.get_project_name(), "Новый мир / New World");
    assert_eq!(fresh.get_selected().title, "Лира / Lyra");
    assert_eq!(fresh.get_selected().category, "Персонаж / Главные герои");
    assert_eq!(fresh.get_selected().tags, "#Поворот · #Сюжет");
    assert_eq!(reopened.borrow().data_folder(), database);
    assert_eq!(fresh.get_export_folder(), root.to_str().unwrap());
    assert!(fresh.get_markdown() && fresh.get_export_archived() && !fresh.get_export_sources());
    assert!(fresh.get_dark());
    assert_eq!(fresh.get_colours().row_data(5).unwrap().hex, "#8ED8BF");
    assert_eq!(fresh.global::<Style>().get_button_size(), 50);
    assert_eq!(fresh.global::<Style>().get_icon_size(), 23);
    assert_eq!(fresh.global::<Style>().get_rounding(), 15);
    assert_eq!(fresh.global::<Style>().get_spacing(), 14);
    assert_eq!(fresh.global::<Style>().get_text_size(), 16);
    assert_eq!(fresh.global::<Style>().get_ui_font(), "Golos Text");
    assert_eq!(fresh.global::<Style>().get_reading_font(), "Source Serif 4");
    assert_eq!(fresh.get_webdav_url(), "https://example.org/dav/");
    assert_eq!(fresh.get_webdav_user(), "writer");
    assert_eq!(fresh.get_api_url(), "https://example.org/v1");
    assert_eq!(fresh.get_api_model(), "example-model");
    assert_eq!(fresh.get_api_max_tokens(), "12288");
    assert_eq!(
        fresh.get_prompt_text(),
        "Проверка пользовательского промпта."
    );
    fresh.invoke_switch_prompt(1);
    assert_eq!(
        fresh.get_prompt_text(),
        PromptStage::Chronology.default_prompt()
    );
    verify_custom_types(root, window, app)?;
    window.set_page(4);
    window.set_settings_tab(7);
    let variants: Vec<_> = window.get_local_variants().iter().collect();
    for quant in ["Q4_K_M", "Q6_K", "Q8_0"] {
        assert!(variants
            .iter()
            .any(|label| label.starts_with("Gemma 4 E2B") && label.contains(quant)));
    }
    assert!(variants[0].starts_with("Gemma 4 12B · culturerevolt · Q4_K_M"));
    assert_eq!(window.get_local_config().variant, 0);
    let manual = window.get_local_manual_downloads();
    for (index, label) in variants.iter().enumerate() {
        assert!(!label.starts_with("Qwen"));
        assert_eq!(
            manual.row_data(index),
            Some(label.starts_with("Gemma 4 E2B"))
        );
    }
    assert!(window.get_local_model_name().is_empty());
    let mut profile = window.get_local_config();
    profile.context_tokens = 262_144;
    profile.flags = "--threads 6\n--batch-size 512\n--ubatch-size 128".into();
    window.set_local_config(profile);
    window.invoke_save_local_profile();
    let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
    assert_eq!(fresh.get_local_config().context_tokens, 262_144);
    assert_eq!(
        fresh.get_local_config().flags,
        "--threads 6\n--batch-size 512\n--ubatch-size 128"
    );
    snapshot(window, "local-model-settings.png")?;
    window.set_local_flags_open(true);
    window.set_local_advice(LocalAdvice {
        summary: "Логических потоков CPU — 24 · RAM 22,3 ГиБ из 31,5 ГиБ свободно\nРекомендация · GPU · 32768 токенов · Q8_0 · RAM ≈ 0,9 ГиБ · VRAM ≈ 9,6 ГиБ".into(),
        flags: "--threads 12\n--batch-size 1024\n--ubatch-size 256".into(),
        gpu: true,
        context_tokens: 32_768,
        cache_index: 1,
        reserve_index: 2,
    });
    snapshot(window, "local-flags.png")?;
    window.set_local_flags_open(false);
    window.invoke_open_analysis("".into());
    assert_eq!(window.get_page(), 5);
    assert_eq!(
        window.get_analysis_sources().row_data(0).unwrap(),
        "Вставленный текст"
    );
    window.set_analysis_title("Проверка анализа".into());
    window.set_analysis_text("Мира Вейл живёт в Лирене.".into());
    assert_eq!(window.get_analysis_preset(), 1);
    assert!(window.get_analysis_fragment().is_empty());
    window.set_analysis_preset(2);
    let accepted = window.invoke_save_analysis_settings(
        AnalysisConfig {
            preset: 2,
            local: AnalysisFragments { detailed: "13".into(), ..Default::default() },
            ..Default::default()
        },
        window.get_maintenance_config(),
    );
    assert!(accepted.is_empty(), "13 KiB should be accepted: {accepted}");
    assert_eq!(window.get_analysis_fragment(), "13");

    let rejected = window.invoke_save_analysis_settings(
        AnalysisConfig {
            preset: 2,
            local: AnalysisFragments { detailed: "17".into(), ..Default::default() },
            ..Default::default()
        },
        window.get_maintenance_config(),
    );
    assert!(!rejected.is_empty(), "17 KiB exceeds the 16 KiB limit");
    assert!(!window.get_local_busy());
    assert_eq!(window.get_analysis_fragment(), "13");
    let local = AnalysisFragments { detailed: "2".into(), ..Default::default() };
    assert!(window.invoke_save_analysis_settings(AnalysisConfig {
        preset: 2,
        local: local.clone(),
        remote: AnalysisFragments { quick: "24".into(), ..Default::default() },
        ..Default::default()
    }, window.get_maintenance_config()).is_empty());
    snapshot(window, "local-analysis.png")?;
    assert_eq!(window.get_analysis_pipeline_config().parallel.quick, 2);
    assert_eq!(window.get_analysis_pipeline_config().parallel.detailed, 4);
    window.invoke_open_analysis_settings();
    snapshot(window, "local-analysis-settings.png")?;
    window.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(560.0, 500.0),
        delta_x: 0.0,
        delta_y: -420.0,
    });
    snapshot(window, "local-analysis-settings-slots.png")?;
    drag(window, &[(60.0, 50.0)]);
    assert!(!window.get_analysis_settings_open());
    window.set_analysis_via_api(true);
    window.set_analysis_preset(0);
    assert_eq!(window.get_analysis_fragment(), "24");
    window.window().set_size(slint::LogicalSize::new(880.0, 640.0));
    window.invoke_open_analysis_settings();
    assert!(window.get_analysis_settings_open());
    snapshot(window, "analysis-settings.png")?;
    window.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(560.0, 500.0),
        delta_x: 0.0,
        delta_y: -520.0,
    });
    snapshot(window, "analysis-settings-maintenance.png")?;
    drag(window, &[(60.0, 50.0)]);
    assert!(!window.get_analysis_settings_open());
    window.invoke_open_analysis_help();
    assert!(window.get_analysis_help_open());
    snapshot(window, "analysis-help.png")?;
    drag(window, &[(60.0, 50.0)]);
    assert!(!window.get_analysis_help_open());
    snapshot(window, "api-analysis.png")?;
    window.set_analysis_via_api(false);
    window.set_analysis_preset(2);
    assert_eq!(window.get_analysis_fragment(), "2");
    let novel = root.join("Тестовый том.txt");
    fs::write(&novel, "Глава первая. Дом\nМира ждала.\n\nГлава вторая. Сад\nМира вышла в сад.")?;
    app.borrow_mut().import_document(&novel, window)?;
    let source_id = app.borrow().world.as_ref().unwrap().sources.iter()
        .find(|source| source.title == "Тестовый том.txt").unwrap().id.clone();
    window.invoke_open_analysis(source_id.into());
    assert_eq!(window.get_analysis_chapter_starts().row_count(), 4);
    assert_eq!(window.get_analysis_chapter_starts().row_data(3).unwrap(), "Глава вторая. Сад");
    window.set_analysis_chapter_from(1);
    window.set_analysis_chapter_list("9".into());
    assert!(app.borrow_mut().start_analysis(window).is_err());
    window.set_analysis_chapter_from(3);
    window.set_analysis_chapter_to(1);
    assert!(app.borrow_mut().start_analysis(window).is_err());
    window.set_analysis_chapter_to(2);
    window.set_analysis_repeat(true);
    snapshot(window, "repeat-analysis.png")?;
    app.borrow_mut().start_analysis(window)?;
    let (fresh, _) = open_window(root.join("appdata"), &root.join("config"))?;
    assert_eq!(fresh.get_analysis_preset(), 2);
    assert_eq!(fresh.get_analysis_fragment(), "2");
    fresh.set_analysis_via_api(true);
    fresh.set_analysis_preset(0);
    assert_eq!(fresh.get_analysis_fragment(), "24");
    Ok(())
}

fn verify_custom_types(root: &Path, window: &ArchiveWindow, app: &RefCell<App>) -> Result<()> {
    window.set_page(0);
    window.set_query("".into());
    window.invoke_select_filter(0, 0);
    window.invoke_select_filter(2, 0);
    window.invoke_begin_edit(5);
    window.set_type_base_index(view::kind_index(Kind::Character) as i32);
    window.set_record_type_name("Хранитель".into());
    window.invoke_create_record_type();
    assert_eq!(
        window
            .get_manager_kinds()
            .row_data(window.get_manager_kind_index() as usize)
            .unwrap(),
        "Хранитель"
    );
    window.set_subcategory_name("Главные герои".into());
    window.invoke_create_subcategory();
    snapshot(window, "custom-types.png")?;

    window.set_form(0);
    window.invoke_begin_edit(3);
    assert_eq!(
        window.get_draft_kinds().iter().collect::<Vec<_>>(),
        ["Персонаж", "Хранитель"]
    );
    let mut draft = window.get_draft();
    draft.kind = 1;
    window.set_draft(draft);
    window.invoke_draft_kind_changed(1);
    window.set_draft_subcategory_index(1);
    window.invoke_save_draft();
    assert_eq!(window.get_selected().category, "Хранитель / Главные герои");
    assert_eq!(window.get_selected().tags, "#Поворот · #Сюжет");
    let index = window
        .get_catalog_kinds()
        .iter()
        .position(|label| label == "Хранитель")
        .unwrap();
    window.invoke_select_filter(0, index as i32);
    assert_eq!(window.get_records().row_count(), 1);
    assert_eq!(
        window.get_catalog_subcategories().row_data(2).unwrap(),
        "Главные герои"
    );

    window.invoke_begin_edit(5);
    window.set_type_base_index(view::kind_index(Kind::Event) as i32);
    window.set_record_type_name("Сражение".into());
    window.invoke_create_record_type();
    window.set_form(0);
    window.invoke_begin_edit(2);
    let index = window
        .get_draft_kinds()
        .iter()
        .position(|label| label == "Сражение")
        .unwrap() as i32;
    window.set_draft(Draft {
        kind: index,
        title: "Битва за пролив".into(),
        year: "415".into(),
        ..Default::default()
    });
    window.invoke_draft_kind_changed(index);
    assert!(window.get_draft_has_dates());
    window.invoke_save_draft();
    let event = window.get_timeline().row_data(0).unwrap();
    assert_eq!(event.title, "Битва за пролив");
    assert_eq!(event.stamp, "415 г.");
    assert_eq!(event.category, "Сражение");

    let (fresh, fresh_app) = open_window(root.join("appdata"), &root.join("config"))?;
    assert!(fresh
        .get_catalog_kinds()
        .iter()
        .any(|label| label == "Хранитель"));
    assert_eq!(
        fresh.get_timeline().row_data(0).unwrap().category,
        "Сражение"
    );
    let state = fresh_app.borrow();
    let world = state.world.as_ref().unwrap();
    let file = root.join("custom-export.json");
    let json_options = settings::ExportOptions {
        markdown: false,
        ..state.preferences.export.clone()
    };
    export::save(&file, &json_options, world, &state.archive)?;
    let payload: serde_json::Value = serde_json::from_str(&fs::read_to_string(file)?)?;
    let types = payload["customRecordTypes"].as_array().unwrap();
    let event_type = types
        .iter()
        .find(|entry| entry["name"] == "Сражение")
        .unwrap();
    assert!(payload["records"].as_array().unwrap().iter().any(|entry| {
        entry["title"] == "Битва за пролив" && entry["customTypeId"] == event_type["id"]
    }));
    assert_eq!(app.borrow().world.as_ref().unwrap().records.len(), 2);
    Ok(())
}

fn verify_prompts(window: &ArchiveWindow) -> Result<()> {
    window.set_settings_tab(6);
    assert!(window.get_prompt_text().contains("иллюстративный пример"));
    snapshot(window, "prompts.png")?;
    window.set_prompt_text("Проверка пользовательского промпта.".into());
    window.invoke_switch_prompt(1);
    assert!(window.get_prompt_text().contains("observed_at"));
    window.set_prompt_text("Черновик второго промпта.".into());
    window.invoke_switch_prompt(0);
    assert_eq!(
        window.get_prompt_text(),
        "Проверка пользовательского промпта."
    );
    window.invoke_switch_prompt(1);
    assert_eq!(window.get_prompt_text(), "Черновик второго промпта.");
    window.invoke_restore_prompt();
    window.invoke_save_prompts();
    assert_eq!(window.get_status(), "Системные промпты сохранены.");
    Ok(())
}

fn verify_catalog(window: &ArchiveWindow) -> Result<()> {
    window.invoke_begin_edit(5);
    assert_eq!(window.get_form(), 5);
    window.set_subcategory_name("Главные герои".into());
    window.invoke_create_subcategory();
    assert_eq!(
        window.get_manager_subcategories().row_data(0).unwrap(),
        "Главные герои"
    );
    for tag in ["Сюжет", "Отдельный тег"] {
        window.set_project_tag_name(tag.into());
        window.invoke_create_tag(false);
    }
    snapshot(window, "catalog-manager.png")?;
    window.set_form(0);
    window.invoke_begin_edit(3);
    window.set_draft_subcategory_index(1);
    let story_tag = window
        .get_draft_tags()
        .iter()
        .position(|tag| tag.name == "Сюжет")
        .unwrap();
    window.invoke_toggle_draft_tag(story_tag as i32, true);
    window.set_card_tag_name("Поворот".into());
    window.invoke_create_tag(true);
    snapshot(window, "catalog-edit.png")?;
    window.invoke_save_draft();
    assert_eq!(window.get_selected().category, "Персонаж / Главные герои");
    assert_eq!(window.get_selected().tags, "#Поворот · #Сюжет");

    window.invoke_select_filter(0, 1);
    window.invoke_select_filter(1, 1);
    assert_eq!(window.get_records().row_count(), 0);
    window.invoke_select_filter(1, 2);
    assert_eq!(window.get_records().row_count(), 1);
    window.invoke_select_filter(2, 1);
    assert_eq!(window.get_records().row_count(), 0);
    window.invoke_select_filter(2, 3);
    assert_eq!(window.get_records().row_count(), 1);
    window.set_query("несуществующее".into());
    window.invoke_refresh_view();
    assert_eq!(window.get_records().row_count(), 0);
    window.set_query("Поворот".into());
    window.invoke_refresh_view();
    assert_eq!(window.get_records().row_count(), 1);
    snapshot(window, "catalog-filters.png")?;
    window.invoke_begin_edit(2);
    assert_eq!(window.get_draft_subcategory_index(), 1);
    window.set_form(0);
    Ok(())
}

pub(crate) fn snapshot(window: &ArchiveWindow, name: &str) -> Result<()> {
    let Some(folder) = std::env::var_os("WRITER_ARCHIVE_CAPTURE_DIR") else {
        return Ok(());
    };
    let pixels = window.window().take_snapshot()?;
    let path = PathBuf::from(folder).join(name);
    let mut png = png::Encoder::new(
        BufWriter::new(fs::File::create(path)?),
        pixels.width(),
        pixels.height(),
    );
    png.set_color(png::ColorType::Rgba);
    png.write_header()?.write_image_data(pixels.as_bytes())?;
    Ok(())
}

fn open_wiki_world(window: &ArchiveWindow, label: &str) -> Result<()> {
    let points = match label {
        "classic" => (90.0, 420.0),
        "cabinet" => (80.0, 267.0),
        "editorial" => (395.0, 64.0),
        "atlas" => (47.0, 218.0),
        other => panic!("unknown interface design label: {other}"),
    };
    window.window().take_snapshot()?;
    drag(window, &[points]);
    assert_eq!(window.get_page(), 8, "{label}: clicking the encyclopedia button did not open the wiki world page");
    assert!(window.get_wiki_directory());
    assert_eq!(window.get_wiki_categories().row_count(), 9);
    assert!(window.get_wiki_items().row_count() > 0);
    snapshot(window, &format!("{label}-world.png"))?;
    Ok(())
}

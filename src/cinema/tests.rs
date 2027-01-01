use super::*;

fn frame(ctx: &Context, app: &mut App, events: Vec<Event>) {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(860., 620.))),
        events,
        ..Default::default()
    };
    let _ = ctx.run(input, |ctx| {
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                if matches!(app.tab, 4..=7) {
                    app.utility_page(ui);
                } else {
                    ui.add_enabled_ui(true, |ui| app.library(ui));
                }
            });
    });
}

fn click(ctx: &Context, app: &mut App, x: f32, y: f32) {
    let pos = pos2(x, y);
    frame(ctx, app, vec![Event::PointerMoved(pos)]);
    frame(ctx, app, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(
            ctx,
            app,
            vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            }],
        );
    }
    frame(ctx, app, vec![]);
}

#[test]
fn navigate_from_filtered_cover_and_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, dir.path().join("library.json"), Library::default());
    app.db.games = vec![
        Game {
            title: "First".into(),
            ..Default::default()
        },
        Game {
            title: "Second".into(),
            favorite: true,
            ..Default::default()
        },
    ];
    app.query = "sec".into();
    app.view.favorites = true;
    click(&ctx, &mut app, 153., 215.);
    assert_eq!(app.view.game, Some((1, Page::Overview)));

    for (name, page) in [
        ("Files & backups", Page::Files),
        ("Cloud saves", Page::Saves),
        ("Engines", Page::Engines),
        ("Mods", Page::Mods),
        ("Artwork", Page::Artwork),
        ("Configuration", Page::Configuration),
        ("Activity", Page::Activity),
        ("Overview", Page::Overview),
    ] {
        let texts = layout_text(&ctx, &mut app, vec2(860., 620.));
        let center = texts
            .iter()
            .find(|(t, r)| t == name && r.left() < 208.)
            .unwrap()
            .1
            .center();
        click(&ctx, &mut app, center.x, center.y);
        assert_eq!(app.view.game, Some((1, page)));
        assert_eq!(app.cloud.page, (page == Page::Saves).then_some(1));
    }
    let texts = layout_text(&ctx, &mut app, vec2(860., 620.));
    let y = texts
        .iter()
        .find(|(name, r)| name == "Set up" && r.left() < 208.)
        .unwrap()
        .1
        .center()
        .y;
    click(&ctx, &mut app, 175., y);
    assert!(!app.db.games[1].favorite);
    assert_eq!(app.view.game, Some((1, Page::Overview)));
    click(&ctx, &mut app, 175., y);
    assert!(app.db.games[1].favorite);
    click(&ctx, &mut app, 48., 28.);
    assert!(app.view.game.is_none());
    assert!(app.view.favorites);
    assert_eq!(app.query, "sec");
    Ok(())
}

#[test]
fn home_favorite_and_list_preference_survive_reload() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let path = dir.path().join("library.json");
    let mut app = App::new(&ctx, path.clone(), Library::default());
    let mut game = Game {
        title: "Fixture".into(),
        ..Default::default()
    };
    game.history.start(10, "Test".into());
    app.db.games.push(game);
    let labels = layout_text(&ctx, &mut app, vec2(860., 620.));
    let shelf = labels
        .iter()
        .find(|(s, _)| s == "My games")
        .unwrap()
        .1
        .center()
        .y;
    click(&ctx, &mut app, 204., shelf + 55.);
    assert!(app.db.games[0].favorite);
    assert!(app.view.game.is_none());
    click(&ctx, &mut app, 824., shelf);
    let saved = Library::load(&path)?;
    assert!(saved.games[0].favorite && saved.list_view);
    click(&ctx, &mut app, 294., shelf - 78.);
    assert!(!app.db.games[0].favorite);
    Ok(())
}

fn layout_text(ctx: &Context, app: &mut App, size: Vec2) -> Vec<(String, Rect)> {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    let output = ctx.run(input, |ctx| {
        CentralPanel::default()
            .frame(Frame::NONE.fill(BG))
            .show(ctx, |ui| {
                if matches!(app.tab, 4..=7) {
                    app.utility_page(ui);
                } else {
                    ui.add_enabled_ui(true, |ui| app.library(ui));
                }
            });
    });
    output
        .shapes
        .into_iter()
        .filter_map(|shape| match shape.shape {
            Shape::Text(t) => Some((
                t.galley.text().to_owned(),
                Rect::from_min_size(t.pos, t.galley.size()),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn overview_and_status_controls_at_both_window_sizes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, root.path().join("library.json"), Library::default());
    let dir = root.path().join("Artwork");
    fs::create_dir(&dir)?;
    let mut game = Game {
        title: "Example Gallery".into(),
        ..Default::default()
    };
    game.info.description = "A local example.".into();
    game.info.genres = "Puzzle, Adventure".into();
    game.info.release = "2003".into();
    game.info.developer = "Local Studio".into();
    game.history.start(1_600_000_000, "Version 1".into());
    for digit in ["a", "b"] {
        let file = format!("{}.png", digit.repeat(64));
        fs::write(dir.join(&file), include_bytes!("../../mark.png"))?;
        game.info.screenshots.push(file);
    }
    app.db.games.push(game);
    app.open_game(0, Page::Overview);
    for size in [vec2(1220., 800.), vec2(860., 620.)] {
        let _ = layout_text(&ctx, &mut app, size);
        let texts = layout_text(&ctx, &mut app, size);
        assert!(!texts.iter().any(|(name, _)| matches!(
            name.as_str(),
            "Edit game…" | "Look up on Steam" | "Refresh details"
        )));
        let bounds = |key: &str| texts.iter().find(|(name, _)| name == key).unwrap().1;
        let tab = bounds("Overview");
        assert!(
            bounds("About the game").left() > 208.,
            "Content overlaps navigation"
        );
        assert!(bounds("Game details").left() > 208.);
        assert!(bounds("Manage").bottom() < tab.top());
        for name in [
            "About the game",
            "Game details",
            "Activity",
            "Screenshots",
            "Manage",
            "Overview",
            "Cloud saves",
            "Files & backups",
            "Engines",
            "Artwork",
            "Mods",
            "Configuration",
        ] {
            let (_, rect) = texts
                .iter()
                .find(|(value, _)| value == name)
                .unwrap_or_else(|| panic!("missing {name} at {size:?}"));
            assert!(
                rect.right() <= size.x && rect.top() >= 0.,
                "{name} outside window at {size:?}"
            );
        }
    }
    click(&ctx, &mut app, 142., 28.);
    assert!(ctx.memory(|m| m.any_popup_open()));
    let menu = layout_text(&ctx, &mut app, vec2(860., 620.));
    for label in ["Edit game…", "Look up on Steam", "Find or change match…"] {
        assert!(menu.iter().any(|(t, _)| t == label));
    }
    assert!(menu.iter().any(|(t, _)| t
        == if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in folder"
        }));
    ctx.memory_mut(|m| m.close_popup());
    for (name, page) in [
        ("No storage", Page::Files),
        ("Cloud saves", Page::Saves),
        ("Set up", Page::Files),
    ] {
        app.open_game(0, Page::Overview);
        let texts = layout_text(&ctx, &mut app, vec2(860., 620.));
        let (_, r) = texts
            .iter()
            .find(|(t, r)| t == name && r.left() > 208.)
            .unwrap();
        click(&ctx, &mut app, r.center().x, r.center().y);
        assert_eq!(app.view.game, Some((0, page)));
    }
    Ok(())
}

#[test]
fn missing_store_copy_requires_install_in_its_own_vault() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut app = App::new(
        &Context::default(),
        temp.path().join("library.json"),
        Library::default(),
    );
    app.db.games.push(Game {
        sync_data: "a".repeat(64),
        sync_vault: "b".repeat(32),
        data: temp.path().join("steamapps/common/Removed"),
        ..Default::default()
    });
    assert!(!app.needs_install(0));
    app.live.vault = Some("b".repeat(32));
    assert!(app.needs_install(0));
    assert_eq!(app.install_state(0).0, "Cloud only");
    fs::create_dir_all(&app.db.games[0].data)?;
    assert_eq!(app.install_state(0).0, "Data only");
    app.db.games[0].engines.push(Engine {
        exe: temp
            .path()
            .join("Installed")
            .join("e".repeat(64))
            .join("engine"),
        ..Default::default()
    });
    app.db.games[0].active = 1;
    assert_eq!(app.install_state(0).0, "Needs engine");
    Ok(())
}

#[test]
#[cfg(target_os = "macos")]
fn native_mac_game_navigation() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, tmp.path().join("library.json"), Library::default());
    let bundle = arch::fixture_app(tmp.path())?;
    let mut g = Game {
        title: "Night Sky".into(),
        data: bundle.clone(),
        ..Default::default()
    };
    g.detect_app();
    assert_eq!(g.launch, bundle);
    assert!(g.ready() && g.simple_mac_game());
    app.db.games.push(g);
    for size in [vec2(860., 620.), vec2(1220., 800.)] {
        for page in [Page::Overview, Page::Files, Page::Configuration] {
            app.open_game(0, page);
            let _ = layout_text(&ctx, &mut app, size);
            let rows = layout_text(&ctx, &mut app, size);
            let has = |label: &str| rows.iter().any(|(t, _)| t == label);
            assert!(has("Play"));
            assert!(
                !has("Engines")
                    && !has("Original launcher")
                    && !has("Choose engine")
                    && !has("Manage engines")
            );
            if page == Page::Files {
                assert!(has("Mac application"));
            }
        }
    }
    app.db.games[0].engines.push(Engine {
        name: "Alternative".into(),
        exe: bundle,
        ..Default::default()
    });
    assert!(!app.db.games[0].simple_mac_game());
    app.open_game(0, Page::Overview);
    let rows = layout_text(&ctx, &mut app, vec2(1220., 800.));
    assert!(rows.iter().any(|(t, _)| t == "Engines"));
    Ok(())
}

#[test]
fn sidebar_navigates_utility_pages_and_returns_home() -> Result<()> {
    use StoragePage::*;
    let root = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(
        &ctx,
        root.path().join("library.json"),
        Library {
            remote: "mock".into(),
            ..Default::default()
        },
    );
    app.storage_library();
    for (name, tab, page) in [
        ("Schedules", 4, Schedules),
        ("Connection", 4, Connection),
        ("Settings", 7, Games),
        ("Transfers", 5, Games),
        ("Recovery points", 4, Recovery),
        ("Archives", 4, Archives),
        ("Library", 4, Games),
        ("Home", 0, Games),
    ] {
        let labels = layout_text(&ctx, &mut app, vec2(860., 620.));
        let r = labels
            .iter()
            .find(|(s, r)| s == name && r.left() < 194.)
            .unwrap_or_else(|| panic!("Missing {name}"))
            .1;
        assert!(r.right() < 194. && r.bottom() <= 620.);
        click(&ctx, &mut app, r.center().x, r.center().y);
        assert_eq!(app.tab, tab, "{name}");
        assert!(app.storage_page == page, "{name}");
        assert!(app.pending.is_none());
    }
    Ok(())
}

#[test]
fn home_sidebar_resize_shortcut_and_persistence() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("library.json");
    let ctx = Context::default();
    let mut app = App::new(&ctx, path.clone(), Library::default());
    let expanded = |app: &mut App, w| {
        layout_text(&ctx, app, vec2(w, 620.))
            .iter()
            .any(|(t, _)| t == "LudoKeep")
    };
    assert!(!expanded(&mut app, 860.));
    assert!(expanded(&mut app, 1220.));
    click(&ctx, &mut app, 35., 70.);
    assert!(expanded(&mut app, 860.));
    let modifiers = Modifiers::COMMAND;
    let hotkey = Event::Key {
        key: Key::S,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1220., 800.))),
            modifiers,
            events: vec![hotkey],
            ..Default::default()
        },
        |ctx| {
            CentralPanel::default().show(ctx, |ui| app.library(ui));
        },
    );
    let db = Library::load(&path)?;
    assert!(db.collapse_home && db.expand_compact_home);
    let mut app = App::new(&ctx, path, db);
    assert!(expanded(&mut app, 860.));
    assert!(!expanded(&mut app, 1220.));
    Ok(())
}

#[test]
fn home_sidebar_destinations_and_collection_filter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, dir.path().join("library.json"), Library::default());
    app.db.expand_compact_home = true;
    app.db.games.push(Game {
        title: "Fixture".into(),
        favorite: true,
        ..Default::default()
    });
    app.db.games[0].info.collections = "Classics".into();
    let select = |app: &mut App, name: &str| {
        let labels = layout_text(&ctx, app, vec2(860., 620.));
        let center = labels
            .iter()
            .find(|(s, r)| s == name && r.left() < 210.)
            .unwrap_or_else(|| panic!("No {name}"))
            .1
            .center();
        click(&ctx, app, center.x, center.y);
    };
    select(&mut app, "Favorites");
    assert!(app.view.favorites);
    select(&mut app, "Collections");
    select(&mut app, "Classics");
    assert!(!app.view.favorites);
    assert_eq!(app.view.collection, "Classics");
    select(&mut app, "Home");
    assert!(app.view.collection.is_empty());
    select(&mut app, "Collections");
    select(&mut app, "Transfers");
    assert!(app.tab == 5 && app.view.home_transfers);
    select(&mut app, "Settings");
    assert_eq!(app.tab, 7);
    select(&mut app, "Home");
    select(&mut app, "Storage");
    assert!(app.tab == 4 && app.storage_page == StoragePage::Games);
    Ok(())
}

#[test]
fn home_recent_game_controls_and_filtered_shelf() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, dir.path().join("library.json"), Library::default());
    for n in 1..=3 {
        let mut g = Game {
            title: format!("Game {n}"),
            favorite: n == 2,
            ..Default::default()
        };
        g.history.start(n, "Test".into());
        app.db.games.push(g);
    }
    let size = vec2(860., 620.);
    let labels = layout_text(&ctx, &mut app, size);
    let next = labels
        .iter()
        .find(|(s, r)| s == "›" && r.left() > 700.)
        .unwrap()
        .1
        .center();
    click(&ctx, &mut app, next.x, next.y);
    assert_eq!(app.view.recent_index, 1);
    let labels = layout_text(&ctx, &mut app, size);
    assert!(labels.iter().any(|(s, r)| s == "Game 2" && r.top() < 230.));
    click(&ctx, &mut app, 35., 166.);
    let labels = layout_text(&ctx, &mut app, size);
    assert!(app.view.favorites);
    assert!(
        !labels
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "Recently played" | "Game 1" | "Game 3"))
    );
    assert!(labels.iter().any(|(s, _)| s == "Game 2"));
    Ok(())
}

#[test]
fn engine_workspace_navigation_and_inline_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, temp.path().join("library.json"), Library::default());
    let exe = std::env::current_exe()?;
    let engine = Engine {
        name: "Night Sky".into(),
        exe: exe.clone(),
        arguments: "--save-dir\n{saves}".into(),
        shared_id: "a".repeat(64),
        ..Default::default()
    };
    app.db.games.push(Game {
        title: "Night".into(),
        data: temp.path().into(),
        engines: vec![
            engine,
            Engine {
                name: "Other build".into(),
                exe,
                shared_id: "b".repeat(64),
                ..Default::default()
            },
        ],
        active: 1,
        ..Default::default()
    });
    app.open_game(0, Page::Engines);
    let compact = vec2(860., 620.);
    let find = |a: &mut App, name: &str| {
        let _ = layout_text(&ctx, a, compact);
        let rows = layout_text(&ctx, a, compact);
        let (_, r) = rows
            .iter()
            .find(|(s, _)| s == name)
            .unwrap_or_else(|| panic!("Missing {name}: {rows:?}"));
        assert!(
            r.right() <= compact.x + 1. && r.bottom() <= compact.y + 1.,
            "{name} {r:?}"
        );
        r.center()
    };
    let select = |a: &mut App, name: &str| {
        let p = find(a, name);
        click(&ctx, a, p.x, p.y);
    };
    find(&mut app, "Launch arguments");
    select(&mut app, "Other build");
    assert_eq!(app.db.games[0].active, 2);
    select(&mut app, "Night Sky");
    assert_eq!(app.db.games[0].active, 1);
    select(&mut app, "Versions");
    find(&mut app, "Engine versions");
    find(&mut app, "Replace build…");
    find(&mut app, "Build aaaaaaaaaaaa");
    select(&mut app, "Save location");
    select(&mut app, "Change location");
    find(&mut app, "Managed by LudoKeep");
    select(&mut app, "Cancel");
    assert!(app.engines_ui.folder.is_none());
    select(&mut app, "Launch options");
    select(&mut app, "Edit");
    assert!(app.manager.is_some());
    for size in [compact, vec2(1360., 820.)] {
        let rows = layout_text(&ctx, &mut app, size);
        assert!(rows.iter().any(|(s, _)| s == "Engine name and version"));
        assert!(!rows.iter().any(|(s, _)| s == "Engine settings"));
    }
    app.manager = None;
    #[cfg(target_os = "macos")]
    {
        let original = serde_json::to_vec(&app.db)?;
        engine_picker::PICK_RESULT.set(Some(None));
        select(&mut app, "+  Add engine…");
        assert!(engine_picker::PICK_RESULT.take().is_none());
        assert_eq!(original, serde_json::to_vec(&app.db)?);
        assert!(app.pending.is_none());
        find(&mut app, "Launch arguments");
        let rows = layout_text(&ctx, &mut app, compact);
        assert!(
            !rows
                .iter()
                .any(|(t, _)| matches!(t.as_str(), "Import engine" | "Done" | "Add engine"))
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        select(&mut app, "+  Add engine…");
        find(&mut app, "Import engine");
        select(&mut app, "Done");
    }
    assert!(!app.market.open);
    Ok(())
}

#[test]
fn engine_replacement_preserves_launch_and_save_settings() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let ctx = Context::default();
    let path = temp.path().join("library.json");
    let mut app = App::new(&ctx, path.clone(), Library::load(&path)?);
    assert!(app.db.per_engine);
    let old = Engine {
        name: "Old".into(),
        exe: temp.path().join("old"),
        shared_id: "a".repeat(64),
        mode: engines::Mode::Executable,
        arguments: "--save-dir\n{saves}".into(),
        environment: "SDL_RENDER_DRIVER=metal".into(),
        saves: saves::Profile {
            key: "night".into(),
            minutes: 8,
            ..Default::default()
        },
        ..Default::default()
    };
    let next = Engine {
        name: "New".into(),
        exe: temp.path().join("new"),
        shared_id: "b".repeat(64),
        ..Default::default()
    };
    app.db.games.push(Game {
        title: "Night".into(),
        engines: vec![old.clone()],
        active: 1,
        ..Default::default()
    });
    assert!(app.replace_engine(0, &old, old.clone()).is_err());
    app.replace_engine(0, &old, next.clone())?;
    let db = Library::load(&app.path)?;
    let g = &db.games[0];
    assert_eq!(g.engines.len(), 1);
    let e = g.selected_engine().unwrap();
    assert_eq!(e.shared_id, next.shared_id);
    assert!(
        e.arguments == old.arguments
            && e.environment == old.environment
            && e.mode == old.mode
            && e.saves == old.saves
    );
    assert!(app.replace_engine(0, &old, next).is_err());
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn direct_picker_imports_into_selected_game_and_handles_ambiguous_folders() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let path = dir.path().join("library/library.json");
    let mut db = Library {
        per_engine: true,
        remote: "testcrypt".into(),
        ..Default::default()
    };
    for name in ["First", "Second"] {
        let data = dir.path().join(name);
        fs::create_dir(&data)?;
        db.games.push(Game {
            title: name.into(),
            data,
            ..Default::default()
        });
    }
    let mut app = App::new(&ctx, path, db);
    app.open_game(1, Page::Engines);
    let tap = |app: &mut App, t: &str| {
        let size = vec2(860., 620.);
        let _ = layout_text(&ctx, app, size);
        let rows = layout_text(&ctx, app, size);
        let pos = rows
            .iter()
            .find(|(s, _)| s == t)
            .unwrap_or_else(|| panic!("Missing {t}"))
            .1
            .center();
        click(&ctx, app, pos.x, pos.y);
    };
    let choose = |app: &mut App, p: PathBuf| -> Result<()> {
        engine_picker::PICK_RESULT.set(Some(Some(p)));
        tap(app, "+  Add engine…");
        assert!(engine_picker::PICK_RESULT.take().is_none() && app.pending.is_some());
        let start = std::time::Instant::now();
        while app.pending.is_some() {
            ensure!(start.elapsed().as_secs() < 15, "engine import timed out");
            app.poll(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(())
    };
    let folder = dir.path().join("choices");
    fs::create_dir(&folder)?;
    for file in ["a", "b"] {
        fs::copy("/usr/bin/true", folder.join(file))?;
    }
    choose(&mut app, folder)?;
    assert!(app.market.choices.is_some(), "{}", app.notice);
    tap(&mut app, "Cancel");
    assert!(!app.market.open && app.db.imports.is_empty());
    choose(&mut app, dir.path().join("missing"))?;
    assert!(!app.market.open && !app.notice.is_empty());
    let bundle = arch::fixture_app(dir.path())?;
    choose(&mut app, bundle)?;
    assert!(!app.market.open && !app.market.direct_import);
    assert!(app.db.games[0].engines.is_empty());
    assert!(app.db.games[1].ready(), "{}", app.notice);
    assert_eq!(app.db.imports.len(), 1);
    assert!(app.view.game == Some((1, Page::Engines)));
    Ok(())
}

#[test]
fn installed_local_progress_warning_opens_folder_setup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let ctx = Context::default();
    let mut app = App::new(&ctx, dir.path().join("library.json"), Library::default());
    let iso = dir.path().join("example.iso");
    fs::write(&iso, b"test")?;
    let mut game = Game::from_disc(iso);
    game.link_disc_engine(std::env::current_exe()?);
    app.db.games.push(game);
    app.db.remote = "fixture".into();
    app.open_game(0, Page::Overview);
    for size in [vec2(1220., 800.), vec2(860., 620.)] {
        let _ = layout_text(&ctx, &mut app, size);
        let texts = layout_text(&ctx, &mut app, size);
        assert!(texts.iter().any(|(t, r)| t == "!" && r.left() < 240.));
        let rect = texts
            .iter()
            .find(|(t, _)| t == "Local saves only")
            .expect("missing local warning")
            .1;
        assert!(rect.right() <= size.x);
        if size.x == 860. {
            click(&ctx, &mut app, rect.center().x, rect.center().y);
        }
    }
    assert_eq!(app.view.game, Some((0, Page::Saves)));
    let texts = layout_text(&ctx, &mut app, vec2(860., 620.));
    assert!(texts.iter().any(|(t, _)| t == "Choose save folder…"));
    assert!(!app.cloud.engaged());
    Ok(())
}

#[test]
fn sync_activity_keeps_bounds_and_rotates_only_arrows() {
    let ctx = Context::default();
    skin(&ctx);
    for size in [
        vec2(38., 38.),
        vec2(130., 38.),
        vec2(156., 39.),
        vec2(163., 43.),
    ] {
        let r = Rect::from_min_size(pos2(40., 40.), size);
        let draw = |label: &str, time: f64| {
            let mut cloud = Vec::new();
            let mut arrows = Vec::new();
            let mut fill = false;
            let mut text = false;
            let out = ctx.run(
                RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        sync_control(ui, r, label);
                    });
                },
            );
            for item in out.shapes {
                match item.shape {
                    Shape::Rect(rect) if rect.rect == r => fill = true,
                    Shape::CubicBezier(c) => cloud.push(c.points),
                    Shape::Path(path) => arrows.push(path.points),
                    Shape::Text(t) if t.galley.text() == label => {
                        assert!(r.contains_rect(Rect::from_min_size(t.pos, t.galley.size())));
                        text = true;
                    }
                    _ => {}
                }
            }
            assert!(fill && text == (size.x > 100.));
            assert_eq!(cloud.len(), 3);
            assert_eq!(arrows.len(), 4);
            (cloud, arrows)
        };
        let (fixed, a) = draw("Syncing", 0.);
        let (still, b) = draw("Syncing", 0.3);
        assert_eq!(fixed, still);
        assert_ne!(a, b);
        draw("Launching", 0.6);
    }
}

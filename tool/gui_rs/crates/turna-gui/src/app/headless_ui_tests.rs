use super::*;
use crate::settings::SettingsCategory;
use crate::views::editor::LessonTab;

fn make_headless_ctx() -> Context {
    let ctx = Context::default();
    egui_extras::install_image_loaders(&ctx);
    apply_theme_with_density(&ctx, ThemeMode::Dark, false);
    ctx
}

fn step_frames(ctx: &Context, app: &mut TurnaEditorApp, frames: usize) {
    for _ in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440.0, 900.0),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            app.render_frame(ui);
        });
        out.textures_delta.clear();
        assert!(
            !out.shapes.is_empty(),
            "headless frame must produce non-empty paint shapes"
        );
    }
}

fn scaffold_temp_course(root: &Path) -> PathBuf {
    let course_dir = root.join("sample-course");
    let cfg = NewCourseConfig {
        display_name: "Sample Turkish".to_string(),
        language: "tr".to_string(),
        source_language: "zh-CN".to_string(),
        ..Default::default()
    };
    init_new_course(&course_dir, &cfg).expect("init_new_course");
    course_dir
}

#[test]
fn headless_empty_shell_and_ui_kit_gallery_all_themes() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data_root = tmp.path().join("appdata");
    let mut app = TurnaEditorApp::new_for_test(None, data_root, AppSettings::default());
    let ctx = make_headless_ctx();

    // Empty shell (no course loaded)
    step_frames(&ctx, &mut app, 2);
    assert!(!app.store.is_loaded());

    // UI Kit Gallery across all 4 tabs and all 4 themes
    app.enable_gallery_mode();
    for theme in [
        ThemeMode::Dark,
        ThemeMode::Light,
        ThemeMode::HighContrastDark,
        ThemeMode::HighContrastLight,
    ] {
        apply_theme_with_density(&ctx, theme, false);
        for tab in 0..=3u8 {
            app.gallery_tab = tab;
            step_frames(&ctx, &mut app, 1);
            assert_eq!(app.last_window_title, "Turna UI Kit Gallery");
        }
    }
}

#[test]
fn headless_all_presets_panes_editor_modes_and_resource_tabs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = scaffold_temp_course(tmp.path());
    let data_root = tmp.path().join("appdata");
    let mut app = TurnaEditorApp::new_for_test(Some(course_dir), data_root, AppSettings::default());
    assert!(app.store.is_loaded());
    let ctx = make_headless_ctx();

    // Cycle all 4 workspace presets
    for preset in WorkspacePreset::ALL {
        app.workspace.apply_preset(preset);
        step_frames(&ctx, &mut app, 2);
    }

    // Select Section / Unit / Lesson and render Editor across Blueprint / Form / Json
    let sec = app.store.bundle.sections.first().expect("section");
    let sid = sec.id.clone();
    let unit = sec.units.first().expect("unit");
    let uid = unit.id.clone();
    let lid = unit.lessons.first().expect("lesson").id.clone();

    for node in [
        SelectedNode::Section(sid.clone()),
        SelectedNode::Unit {
            section_id: sid.clone(),
            unit_id: uid.clone(),
        },
        SelectedNode::Lesson {
            section_id: sid,
            unit_id: uid,
            lesson_id: lid,
        },
    ] {
        app.selected = node;
        app.workspace.focus_or_open(Pane::Editor);
        for tab in [LessonTab::Blueprint, LessonTab::Form, LessonTab::Json] {
            app.editor_state.lesson_tab = tab;
            step_frames(&ctx, &mut app, 1);
        }
    }

    // Focus every first-class Pane
    for pane in Pane::ALL {
        app.workspace.focus_or_open(pane);
        step_frames(&ctx, &mut app, 2);
    }

    // Cycle all 4 Resource tabs (including GitLibrary)
    app.workspace.focus_or_open(Pane::Resources);
    for tab in [
        ResourceTab::Vocab,
        ResourceTab::Expressions,
        ResourceTab::Grammar,
        ResourceTab::GitLibrary,
    ] {
        app.resources_state.tab = tab;
        step_frames(&ctx, &mut app, 2);
    }
}

#[test]
fn headless_all_major_dialogs_render_cleanly() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = scaffold_temp_course(tmp.path());
    let data_root = tmp.path().join("appdata");
    let mut app = TurnaEditorApp::new_for_test(Some(course_dir), data_root, AppSettings::default());
    let ctx = make_headless_ctx();
    step_frames(&ctx, &mut app, 1);

    // Settings dialog across all 8 tabs
    app.dialogs.settings_dialog.open = true;
    for cat in [
        SettingsCategory::Appearance,
        SettingsCategory::Editor,
        SettingsCategory::Ai,
        SettingsCategory::AiUsage,
        SettingsCategory::Experience,
        SettingsCategory::ExtractionPrompt,
        SettingsCategory::GitLibrary,
        SettingsCategory::OperationLog,
    ] {
        app.dialogs.settings_dialog.category = cat;
        step_frames(&ctx, &mut app, 1);
    }
    app.dialogs.settings_dialog.open = false;

    // Command palette
    app.dialogs.palette_state.trigger_open();
    step_frames(&ctx, &mut app, 2);
    app.dialogs.palette_state.open = false;

    // New course dialog
    app.dialogs.new_course_dialog.open = true;
    step_frames(&ctx, &mut app, 2);
    app.dialogs.new_course_dialog.open = false;

    // New lesson wizard dialog
    if let Some(sec) = app.store.bundle.sections.first() {
        if let Some(unit) = sec.units.first() {
            app.dialogs.new_lesson_dialog.section_id = sec.id.clone();
            app.dialogs.new_lesson_dialog.unit_id = unit.id.clone();
            app.dialogs.new_lesson_dialog.open = true;
            step_frames(&ctx, &mut app, 2);
            app.dialogs.new_lesson_dialog.open = false;
        }
    }

    // Course plan window
    app.dialogs.course_plan_state.open = true;
    step_frames(&ctx, &mut app, 2);
    app.dialogs.course_plan_state.open = false;

    // Delivery dialog + Manifest dialog
    app.open_delivery_dialog();
    step_frames(&ctx, &mut app, 2);
    app.dialogs.delivery_dialog.open = false;

    app.dialogs.manifest_dialog.open_and_load(&app.store);
    step_frames(&ctx, &mut app, 2);
    app.dialogs.manifest_dialog.open = false;

    // Audio TTS & Web Preview dialogs
    app.dialogs.audio_dialog.scan(&app.store, &app.settings);
    app.dialogs.audio_dialog.open = true;
    step_frames(&ctx, &mut app, 2);
    app.dialogs.audio_dialog.open = false;

    app.dialogs.preview_dialog.open = true;
    step_frames(&ctx, &mut app, 2);
    app.dialogs.preview_dialog.open = false;

    // AI tools modals (Node Edit, Batch Fix, Quality Campaign, Error Analyzer)
    let target = app.selected.clone();
    app.dialogs.ai_tools.open_node_edit(target, "润色教学示例");
    step_frames(&ctx, &mut app, 1);
    app.dialogs.ai_tools.node_edit_open = false;

    app.dialogs.ai_tools.batch_fix_open = true;
    step_frames(&ctx, &mut app, 1);
    app.dialogs.ai_tools.batch_fix_open = false;

    app.dialogs.ai_tools.campaign_open = true;
    step_frames(&ctx, &mut app, 1);
    app.dialogs.ai_tools.campaign_open = false;

    app.dialogs.ai_tools.error_analyzer_open = true;
    step_frames(&ctx, &mut app, 1);
    app.dialogs.ai_tools.error_analyzer_open = false;

    // Unsaved changes guard modal
    app.dialogs.pending_dirty_action = Some(PendingDirtyAction::CloseApp);
    step_frames(&ctx, &mut app, 1);
    app.dialogs.pending_dirty_action = None;
    step_frames(&ctx, &mut app, 1);
}

#[test]
fn headless_edit_save_undo_redo_validate_and_experience_intents() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = scaffold_temp_course(tmp.path());
    let data_root = tmp.path().join("appdata");
    let mut app =
        TurnaEditorApp::new_for_test(Some(course_dir), data_root.clone(), AppSettings::default());
    let ctx = make_headless_ctx();

    // Edit via store with Undo tracking
    let original_name = app.store.bundle.sections[0].name.clone();
    app.store.push_undo();
    app.store.bundle.sections[0].name = "Updated Section Title".to_string();
    assert!(app.store.is_dirty());
    step_frames(&ctx, &mut app, 1);
    assert!(
        app.last_window_title.contains('*'),
        "dirty window title should include `*`: {}",
        app.last_window_title
    );

    // Save cleanly & verify persistence isolation into data_root
    assert!(
        app.do_save(),
        "do_save should succeed: {}",
        app.status_message
    );
    assert!(!app.store.is_dirty());
    assert!(app.last_saved_hhmm.is_some());
    app.settings.save();
    app.workspace.save();
    assert!(data_root.join("settings.toml").is_file());
    assert!(data_root.join("workspace_layout.json").is_file());
    step_frames(&ctx, &mut app, 1);

    // Undo / Redo & Validate
    assert!(app.store.undo());
    assert_eq!(app.store.bundle.sections[0].name, original_name);
    assert!(app.store.redo());
    assert_eq!(app.store.bundle.sections[0].name, "Updated Section Title");
    app.do_validate();
    step_frames(&ctx, &mut app, 1);

    // Deterministic Experience OS slash commands
    for cmd in [
        "/help",
        "/outline",
        "/save.brief",
        "/publish.brief",
        "/autopilot.preview",
    ] {
        let meta = route_user_intent_meta(cmd, &app.store);
        app.handle_routed_intent(meta.intent);
        step_frames(&ctx, &mut app, 1);
    }
}

#[test]
fn headless_real_nouveau_turkish_course_smoke() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..")
        .join("..")
        .join("assets")
        .join("courses")
        .join("nouveau-turkish");
    if !repo_root.join("index.json").is_file() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let data_root = tmp.path().join("appdata");
    let mut app = TurnaEditorApp::new_for_test(Some(repo_root), data_root, AppSettings::default());
    assert!(app.store.is_loaded());
    let ctx = make_headless_ctx();

    // Select first Section / Unit / Lesson (strictly read-only: NEVER call do_save)
    if let Some(sec) = app.store.bundle.sections.first() {
        let sid = sec.id.clone();
        let uid = sec.units.first().map(|u| u.id.clone());
        let lid = sec
            .units
            .first()
            .and_then(|u| u.lessons.first())
            .map(|l| l.id.clone());
        if let (Some(u), Some(l)) = (uid, lid) {
            app.selected = SelectedNode::Lesson {
                section_id: sid,
                unit_id: u,
                lesson_id: l,
            };
        } else {
            app.selected = SelectedNode::Section(sid);
        }
    }

    // Render Editor, Overview (+ Health audit), Resources, Teacher, Copilot
    app.workspace.focus_or_open(Pane::Editor);
    step_frames(&ctx, &mut app, 2);

    app.workspace.focus_or_open(Pane::Overview);
    app.overview_state.show_health = true;
    app.overview_state.health.refresh(&app.store);
    step_frames(&ctx, &mut app, 2);

    for pane in [Pane::Resources, Pane::Teacher, Pane::Copilot] {
        app.workspace.focus_or_open(pane);
        step_frames(&ctx, &mut app, 2);
    }
    assert!(!app.store.is_dirty());
}

#[test]
fn headless_stepless_window_resize_all_views_and_dialogs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = scaffold_temp_course(tmp.path());
    let data_root = tmp.path().join("appdata");
    let ctx = make_headless_ctx();

    let step_at_size = |ctx: &Context, app: &mut TurnaEditorApp, w: f32, h: f32| {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w, h),
            )),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            app.render_frame(ui);
        });
        out.textures_delta.clear();
        assert!(
            !out.shapes.is_empty(),
            "frame at {w}x{h} must produce non-empty paint shapes"
        );
    };

    // 1. Welcome screen across stepless widths/heights
    let mut empty_app =
        TurnaEditorApp::new_for_test(None, data_root.join("empty"), AppSettings::default());
    for (w, h) in [
        (480.0, 360.0),
        (620.0, 460.0),
        (840.0, 580.0),
        (1180.0, 760.0),
        (1920.0, 1080.0),
    ] {
        step_at_size(&ctx, &mut empty_app, w, h);
    }

    // 2. Loaded workspace across narrow -> ultra-wide + all panes + dialogs
    let mut app = TurnaEditorApp::new_for_test(
        Some(course_dir),
        data_root.join("loaded"),
        AppSettings::default(),
    );
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        apply_theme_with_density(&ctx, mode, false);
        for (w, h) in [
            (480.0, 360.0),
            (680.0, 480.0),
            (960.0, 640.0),
            (1440.0, 900.0),
        ] {
            for pane in [
                Pane::CourseTree,
                Pane::Editor,
                Pane::Overview,
                Pane::Teacher,
                Pane::Resources,
                Pane::Workshop,
                Pane::Copilot,
                Pane::Validation,
            ] {
                app.workspace.focus_or_open(pane);
                step_at_size(&ctx, &mut app, w, h);
            }
        }
    }

    // 3. Responsive Settings & Command Palette on very narrow viewport (480x360)
    app.dialogs.settings_dialog.open = true;
    step_at_size(&ctx, &mut app, 480.0, 360.0);
    step_at_size(&ctx, &mut app, 900.0, 620.0);
    app.dialogs.settings_dialog.open = false;

    app.dialogs.palette_state.trigger_open();
    step_at_size(&ctx, &mut app, 480.0, 360.0);
    app.dialogs.palette_state.open = false;
}

#[test]
fn headless_async_save_validate_and_concurrent_edit_reconciliation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = scaffold_temp_course(tmp.path());
    let ctx = make_headless_ctx();
    let mut app = TurnaEditorApp::new_for_test(
        Some(course_dir.clone()),
        tmp.path().join("appdata"),
        AppSettings::default(),
    );
    step_frames(&ctx, &mut app, 1);

    let sid = app.store.bundle.sections[0].id.clone();
    let uid = app.store.bundle.sections[0].units[0].id.clone();
    let lid = app.store.bundle.sections[0].units[0].lessons[0].id.clone();
    app.store
        .rename_lesson(&sid, &uid, &lid, "Async Saved Lesson".to_string());
    assert!(app.store.is_dirty());

    // 1. Trigger background save and render frames until completion
    app.do_save_async();
    assert!(app.save_in_flight);
    for _ in 0..200 {
        step_frames(&ctx, &mut app, 1);
        if !app.save_in_flight {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!app.save_in_flight, "async save did not complete in time");
    assert!(
        !app.store.is_dirty(),
        "store should be clean after async save"
    );

    // Verify disk contents match
    let mut reloaded = CourseStore::new();
    reloaded.load(&course_dir).expect("reload after async save");
    assert_eq!(
        reloaded.bundle.sections[0].units[0].lessons[0].name,
        "Async Saved Lesson"
    );

    // 2. Concurrent edit during async save must NOT be clobbered
    app.store
        .rename_lesson(&sid, &uid, &lid, "Saved Version A".to_string());
    app.do_save_async();
    app.store
        .rename_lesson(&sid, &uid, &lid, "Typed While Saving B".to_string());
    for _ in 0..200 {
        step_frames(&ctx, &mut app, 1);
        if !app.save_in_flight {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!app.save_in_flight);
    assert_eq!(
        app.store.bundle.sections[0].units[0].lessons[0].name,
        "Typed While Saving B"
    );
    assert!(
        app.store.is_dirty(),
        "concurrent post-save edit must stay dirty"
    );

    // 3. Background validation completes and opens Validation pane
    app.do_validate_async();
    assert!(app.validate_in_flight);
    for _ in 0..200 {
        step_frames(&ctx, &mut app, 1);
        if !app.validate_in_flight {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!app.validate_in_flight);
    assert!(app.workspace.is_open(Pane::Validation));
}

#[test]
fn headless_stale_background_events_are_dropped() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let course_dir = scaffold_temp_course(tmp.path());
    let mut app = TurnaEditorApp::new_for_test(
        Some(course_dir),
        tmp.path().join("appdata"),
        AppSettings::default(),
    );
    let before_len = app.store.bundle.sections.len();

    // Anki result tagged with another course epoch must not append into the open course.
    let extra_section = app.store.bundle.sections[0].clone();
    app.app_bg_tx
        .send(AppBgEvent::AnkiImportDone {
            epoch: app.open_course_seq.wrapping_add(1),
            result: Ok((vec![extra_section], 1)),
        })
        .expect("send stale anki event");
    app.poll_app_bg_events();
    assert_eq!(app.store.bundle.sections.len(), before_len);

    // Validation result computed against an older store revision must be ignored.
    app.app_bg_tx
        .send(AppBgEvent::ValidateDone {
            seq: app.validate_seq,
            open_course_seq: app.open_course_seq,
            base_revision: app.store.revision().wrapping_add(1),
            problems: Vec::new(),
        })
        .expect("send stale validate event");
    app.poll_app_bg_events();
    assert!(
        app.status_message.contains("过期校验结果"),
        "stale validate should report ignored result, got: {}",
        app.status_message
    );
}

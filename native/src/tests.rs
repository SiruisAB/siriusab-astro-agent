use super::*;
use std::sync::mpsc;

fn workbench() -> (
    NativeWorkbench,
    Receiver<CommandMessage>,
    Sender<EventMessage>,
) {
    let (command_tx, command_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let app = NativeWorkbench::new(command_tx, event_rx, 0.95);
    assert!(matches!(
        command_rx.try_recv(),
        Ok(CommandMessage::RefreshState { .. })
    ));
    (app, command_rx, event_tx)
}

fn waiting_task(app: &mut NativeWorkbench) {
    app.session = Some("test-session".to_owned());
    app.profile = "currently-selected".to_owned();
    app.pending = Some(json!({
        "status": "waiting", "run_id": "test-run", "profile": "original-profile",
    }));
}

#[test]
fn session_filter_stays_in_the_selected_archive_scope() {
    let active = json!({"title": "Crab Nebula 脉冲星"});
    let archived = json!({"title": "Crab Nebula 脉冲星", "archived": true});
    assert!(matches_session_filter(&active, false, "crab"));
    assert!(matches_session_filter(&active, false, "脉冲"));
    assert!(!matches_session_filter(&archived, false, "crab"));
    assert!(matches_session_filter(&archived, true, "crab"));
    assert!(!matches_session_filter(&archived, true, "mars"));
}

#[test]
fn assistant_markdown_uses_one_font_family_for_cjk_and_latin_markers() {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let expected = theme::chat_font_family();
    let mut applied = false;
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(640.0, 240.0),
            )),
            ..Default::default()
        },
        |ui| {
            theme::use_chat_markdown_font(ui);
            applied = [
                egui::TextStyle::Body,
                egui::TextStyle::Heading,
                egui::TextStyle::Button,
                egui::TextStyle::Small,
            ]
            .into_iter()
            .all(|style| {
                ui.style()
                    .text_styles
                    .get(&style)
                    .is_some_and(|font| font.family == expected)
            });
        },
    );
    output.textures_delta.clear();
    assert!(
        applied,
        "Markdown text styles should share the CJK font family"
    );
}

fn render_test_shell(app: &mut NativeWorkbench, size: [f32; 2]) -> egui::FullOutput {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let mut out = egui::FullOutput::default();
    for _ in 0..3 {
        out = render_test_frame(app, &ctx, size, vec![]);
    }
    out
}

fn render_test_frame(
    app: &mut NativeWorkbench,
    ctx: &egui::Context,
    size: [f32; 2],
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    let mut out = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            events,
            ..Default::default()
        },
        |ui| app.render_shell(ui),
    );
    // The test checks paint geometry without uploading the font atlas.
    out.textures_delta.clear();
    out
}

fn painted_text_position(out: &egui::FullOutput, expected: &str) -> Option<egui::Pos2> {
    fn position(shape: &egui::Shape, clip: egui::Rect, expected: &str) -> Option<egui::Pos2> {
        match shape {
            egui::Shape::Text(text) => {
                let center = text.galley.rect.translate(text.pos.to_vec2()).center();
                (text.galley.text() == expected && clip.contains(center)).then_some(center)
            }
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .find_map(|shape| position(shape, clip, expected)),
            _ => None,
        }
    }
    out.shapes
        .iter()
        .find_map(|shape| position(&shape.shape, shape.clip_rect, expected))
}

fn painted_text(out: &egui::FullOutput, expected: &str) -> bool {
    painted_text_position(out, expected).is_some()
}

fn painted_text_height(out: &egui::FullOutput, expected_fragment: &str) -> Option<f32> {
    fn height(shape: &egui::Shape, expected_fragment: &str) -> Option<f32> {
        match shape {
            egui::Shape::Text(text) => text
                .galley
                .text()
                .contains(expected_fragment)
                .then_some(text.galley.rect.height()),
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .find_map(|shape| height(shape, expected_fragment)),
            _ => None,
        }
    }
    out.shapes
        .iter()
        .find_map(|shape| height(&shape.shape, expected_fragment))
}

fn painted_glyph_anchors(
    out: &egui::FullOutput,
    expected_text: &str,
    expected_glyph: char,
) -> Option<(f32, f32, f32)> {
    fn find(
        shape: &egui::Shape,
        expected_text: &str,
        expected_glyph: char,
    ) -> Option<(f32, f32, f32)> {
        match shape {
            egui::Shape::Text(text) if text.galley.text().contains(expected_text) => {
                for row in &text.galley.rows {
                    if let Some(glyph) = row.glyphs.iter().find(|glyph| glyph.chr == expected_glyph)
                    {
                        return Some((
                            text.pos.y + row.pos.y + glyph.pos.y,
                            text.pos.x + row.pos.x + glyph.logical_rect().center().x,
                            // Measure the font box, excluding the added line leading.
                            text.pos.y + row.pos.y + glyph.pos.y - glyph.font_ascent
                                + glyph.font_height * 0.5,
                        ));
                    }
                }
                None
            }
            egui::Shape::Vec(shapes) => shapes
                .iter()
                .find_map(|shape| find(shape, expected_text, expected_glyph)),
            _ => None,
        }
    }

    out.shapes
        .iter()
        .find_map(|shape| find(&shape.shape, expected_text, expected_glyph))
}

fn painted_circle_centers(out: &egui::FullOutput) -> Vec<egui::Pos2> {
    fn collect(shape: &egui::Shape, centers: &mut Vec<egui::Pos2>) {
        match shape {
            egui::Shape::Circle(circle) => centers.push(circle.center),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, centers);
                }
            }
            _ => {}
        }
    }

    let mut centers = Vec::new();
    for shape in &out.shapes {
        collect(&shape.shape, &mut centers);
    }
    centers
}

fn click_test_position(
    app: &mut NativeWorkbench,
    ctx: &egui::Context,
    size: [f32; 2],
    pos: egui::Pos2,
) -> egui::FullOutput {
    for pressed in [true, false] {
        render_test_frame(
            app,
            ctx,
            size,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    render_test_frame(app, ctx, size, vec![])
}

fn enter_key(modifiers: egui::Modifiers, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

fn enter_tap(modifiers: egui::Modifiers) -> Vec<egui::Event> {
    vec![enter_key(modifiers, true), enter_key(modifiers, false)]
}

#[test]
fn composer_accepts_typing_with_no_model_configured() {
    for size in [[1280.0, 820.0], [800.0, 600.0]] {
        let (mut app, commands, _events) = workbench();
        let ctx = egui::Context::default();
        theme::install(&ctx);
        render_test_frame(&mut app, &ctx, size, vec![]);
        let out = render_test_frame(&mut app, &ctx, size, vec![]);
        let pos = painted_text_position(&out, "输入问题或描述你想完成的任务…")
            .unwrap_or_else(|| panic!("composer hint must be visible at {size:?}"));
        click_test_position(&mut app, &ctx, size, pos);
        render_test_frame(
            &mut app,
            &ctx,
            size,
            vec![
                egui::Event::Text("你好，天文工作台".into()),
                enter_key(egui::Modifiers::SHIFT, true),
                enter_key(egui::Modifiers::SHIFT, false),
                egui::Event::Paste("粘贴一行".into()),
            ],
        );
        render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
        assert_eq!(
            app.prompt, "你好，天文工作台\n粘贴一行",
            "viewport {size:?}"
        );
        assert!(commands.try_recv().is_err());
    }
}

#[test]
fn composer_enter_sends_once_and_shift_enter_preserves_a_newline() {
    let (mut app, commands, _events) = workbench();
    app.profile = "test".into();
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [800.0, 600.0];
    render_test_frame(&mut app, &ctx, size, vec![]);
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let hint = painted_text_position(&out, "输入问题或描述你想完成的任务…").unwrap();
    click_test_position(&mut app, &ctx, size, hint);
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(app.prompt.is_empty());
    render_test_frame(
        &mut app,
        &ctx,
        size,
        vec![
            egui::Event::Text("第一行".into()),
            enter_key(egui::Modifiers::SHIFT, true),
            enter_key(egui::Modifiers::SHIFT, false),
            egui::Event::Text("第二行".into()),
        ],
    );
    assert!(commands.try_recv().is_err());
    assert_eq!(app.prompt, "第一行\n第二行");
    app.pending_loading = true;
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(commands.try_recv().is_err());
    assert_eq!(app.prompt, "第一行\n第二行");
    app.pending_loading = false;
    render_test_frame(
        &mut app,
        &ctx,
        size,
        vec![enter_key(egui::Modifiers::NONE, true)],
    );
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::StartTurn(payload)) if payload["text"] == "第一行\n第二行"
    ));
    assert!(app.prompt.is_empty());
    assert!(app.busy);

    render_test_frame(
        &mut app,
        &ctx,
        size,
        vec![
            egui::Event::Text("补充内容".into()),
            enter_key(egui::Modifiers::NONE, true),
            enter_key(egui::Modifiers::NONE, false),
        ],
    );
    assert!(
        commands.try_recv().is_err(),
        "held Enter must not send again"
    );
    assert_eq!(app.prompt, "补充内容");
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::Decision(payload))
            if payload["kind"] == "steer" && payload["text"] == "补充内容"
    ));
    assert!(commands.try_recv().is_err());
    assert!(app.prompt.is_empty());
}

#[test]
fn composer_enter_does_not_submit_ime_candidates_or_unfocused_draft() {
    let (mut app, commands, _events) = workbench();
    app.profile = "test".into();
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1280.0, 820.0];
    render_test_frame(&mut app, &ctx, size, vec![]);
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let hint = painted_text_position(&out, "输入问题或描述你想完成的任务…").unwrap();
    click_test_position(&mut app, &ctx, size, hint);
    render_test_frame(
        &mut app,
        &ctx,
        size,
        vec![egui::Event::Ime(egui::ImeEvent::Preedit {
            text: "nihao".into(),
            active_range_chars: None,
        })],
    );
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(commands.try_recv().is_err());
    let mut commit = enter_tap(egui::Modifiers::NONE);
    commit.insert(0, egui::Event::Ime(egui::ImeEvent::Commit("你好".into())));
    render_test_frame(&mut app, &ctx, size, commit);
    assert!(commands.try_recv().is_err());
    assert_eq!(app.prompt, "你好");
    let focused = ctx.memory(|memory| memory.focused()).unwrap();
    ctx.memory_mut(|memory| memory.surrender_focus(focused));
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(commands.try_recv().is_err());
    assert_eq!(app.prompt, "你好");

    click_test_position(&mut app, &ctx, size, hint);
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::StartTurn(payload)) if payload["text"] == "你好"
    ));
}

#[derive(Debug)]
struct TestDrop(PathBuf);

impl egui::DroppedFile for TestDrop {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("the UI must not read files synchronously")
    }
}

#[test]
fn agent_drop_prepares_files_without_sending_and_allows_attachment_only_message() {
    let (mut app, commands, events) = workbench();
    app.profile = "test".into();
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [800.0, 600.0];
    let pdf = PathBuf::from("C:/test/观测报告.pdf");
    let image = PathBuf::from("C:/test/图片.png");
    let mut dropped_frame = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
            dropped_files: [&pdf, &image]
                .map(|path| std::sync::Arc::new(TestDrop(path.clone())) as egui::DroppedFileHandle)
                .to_vec(),
            ..Default::default()
        },
        |ui| app.render_shell(ui),
    );
    dropped_frame.textures_delta.clear();
    let CommandMessage::UploadAttachments {
        id,
        selection: AttachmentSelection::Dropped(paths),
        slots,
        ..
    } = commands.try_recv().unwrap()
    else {
        panic!("expected dropped paths to go to the upload worker");
    };
    assert_eq!(paths, [pdf, image]);
    assert_eq!(slots, 8);
    app.send_prompt();
    assert!(commands.try_recv().is_err());

    let pdf_path = "@upload/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/观测报告.pdf";
    let image_path = "@upload/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb/图片.png";
    events
        .send(EventMessage::AttachmentsUploaded {
            id,
            result: Ok(network::AttachmentBatch {
                files: vec![(pdf_path.into(), 1024), (image_path.into(), 100)],
                issues: vec![],
            }),
        })
        .unwrap();
    app.receive_events();
    render_test_frame(&mut app, &ctx, size, vec![]);
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    assert!(painted_text(&out, "观测报告.pdf"));
    assert!(painted_text(&out, "图片.png"));
    let remove = painted_text_position(&out, "×").unwrap();
    click_test_position(&mut app, &ctx, size, remove);
    assert_eq!(app.panels.attachments, [image_path]);
    assert!(commands.try_recv().is_err());
    let hint = painted_text_position(&out, "输入问题或描述你想完成的任务…").unwrap();
    click_test_position(&mut app, &ctx, size, hint);
    render_test_frame(&mut app, &ctx, size, enter_tap(egui::Modifiers::NONE));
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::StartTurn(payload))
            if payload["attachments"] == json!([image_path])
                && payload["text"] == "请分析这些附件。"
    ));
    assert!(app.messages[0].text.contains("图片.png"));
    assert!(app.panels.attachments.is_empty());
}

#[test]
fn agent_ignores_an_upload_result_after_switching_conversations() {
    let (mut app, commands, events) = workbench();
    app.add_agent_attachments(AttachmentSelection::Dropped(vec![PathBuf::from(
        "C:/test/data.csv",
    )]));
    let CommandMessage::UploadAttachments { id, .. } = commands.try_recv().unwrap() else {
        panic!("expected upload command");
    };
    app.new_session();
    events
        .send(EventMessage::AttachmentsUploaded {
            id,
            result: Ok(network::AttachmentBatch {
                files: vec![(
                    "@upload/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/data.csv".into(),
                    8,
                )],
                issues: vec![],
            }),
        })
        .unwrap();
    app.receive_events();
    assert!(app.panels.attachments.is_empty());
    assert!(app.attachment_upload.is_none());
}

#[test]
fn composer_controls_stay_pinned_below_the_scrolling_draft() {
    let labels = [
        "Test Provider · test-model",
        "操作：默认审批",
        "思考：关闭",
        "↑",
    ];
    for size in [[1280.0, 820.0], [800.0, 600.0], [666.0, 500.0]] {
        let (mut app, _commands, _events) = workbench();
        app.profile = "test".into();
        app.profiles = vec![json!({
            "id":"test", "provider":"Test Provider", "model":"test-model",
            "reasoning_efforts":["low", "high"]
        })];
        let ctx = egui::Context::default();
        theme::install(&ctx);
        render_test_frame(&mut app, &ctx, size, vec![]);
        let empty = render_test_frame(&mut app, &ctx, size, vec![]);
        let position = |out: &egui::FullOutput, label| {
            painted_text_position(out, label)
                .unwrap_or_else(|| panic!("{label} should be visible at {size:?}"))
        };
        let baseline = labels.map(|label| position(&empty, label));
        let input = position(&empty, "输入问题或描述你想完成的任务…");
        assert!(baseline.iter().all(|pos| pos.y > input.y));
        if size[0] >= 1200.0 {
            assert!(
                baseline
                    .iter()
                    .all(|pos| (pos.y - baseline[0].y).abs() <= 3.0),
                "wide composer controls should share one toolbar row: {baseline:?}"
            );
        }
        assert!(
            (15.0..=45.0).contains(&(size[1] - baseline[3].y)),
            "send should sit near the bottom edge at {size:?}: {:?}",
            baseline[3]
        );
        app.prompt = "Scrollable draft line\n".repeat(80);
        app.panels.usage = json!({"rate": 12.5});
        app.error = "Extra diagnostics on multiple lines.\n".repeat(12);
        let draft_origin = |out: &egui::FullOutput| {
            out.shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text)
                        if text.galley.text().starts_with("Scrollable draft") =>
                    {
                        Some(text.pos.y)
                    }
                    _ => None,
                })
                .expect("draft text is rendered")
        };
        render_test_frame(&mut app, &ctx, size, vec![]);
        let before =
            render_test_frame(&mut app, &ctx, size, vec![egui::Event::PointerMoved(input)]);
        let rate = position(&before, "速率 12.5 tok/s");
        assert!(rate.y < input.y, "details should be above the draft");
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        render_test_frame(&mut app, &ctx, size, vec![wheel]);
        let after = render_test_frame(&mut app, &ctx, size, vec![]);
        assert!(
            draft_origin(&after) < draft_origin(&before),
            "draft did not scroll at {size:?}"
        );
        for (i, label) in labels.iter().enumerate() {
            let actual = position(&after, label);
            assert!(
                actual.distance(baseline[i]) <= 1.1,
                "{label} moved at {size:?}: {:?} -> {actual:?}",
                baseline[i]
            );
        }
    }
}

#[test]
fn archive_switch_and_session_overflow_menu_still_work() {
    let (mut app, commands, _events) = workbench();
    app.sessions = vec![
        json!({"id":"short","title":"Short"}),
        json!({"id":"long","title":"A considerably longer conversation title"}),
        json!({"id":"archived","title":"Archived chat","archived":true}),
    ];
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1280.0, 820.0];
    render_test_frame(&mut app, &ctx, size, vec![]);
    let active = render_test_frame(&mut app, &ctx, size, vec![]);
    let archive = painted_text_position(&active, "已归档").unwrap();
    assert!(painted_text(&active, "Short"));
    let archived = click_test_position(&mut app, &ctx, size, archive);
    assert!(app.archived_view);
    assert!(!painted_text(&archived, "Short"));
    let title = painted_text_position(&archived, "Archived chat").unwrap();
    let overflow = painted_text_position(&archived, "⋯").unwrap();
    assert!(
        (title.y - overflow.y).abs() <= 2.0,
        "{title:?}, {overflow:?}"
    );
    click_test_position(&mut app, &ctx, size, overflow);
    let menu = render_test_frame(&mut app, &ctx, size, vec![]);
    let restore = painted_text_position(&menu, "恢复会话").unwrap();
    click_test_position(&mut app, &ctx, size, restore);
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::ArchiveSession { session, archived: false, .. }) if session == "archived"
    ));
}

#[test]
fn project_list_selects_a_different_project() {
    let (mut app, commands, _events) = workbench();
    app.projects = json!({
        "current":"one",
        "projects":[
            {"id":"one","name":"Project One","available":true},
            {"id":"two","name":"Project Two","available":true}
        ]
    });
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1280.0, 820.0];
    render_test_frame(&mut app, &ctx, size, vec![]);
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let project = painted_text_position(&out, "Project Two").unwrap();
    click_test_position(&mut app, &ctx, size, project);
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::OpenProject { id: Some(id) }) if id == "two"
    ));
}

#[test]
fn session_recency_labels_cover_time_boundaries_and_bad_values() {
    let now = "2026-11-30T12:00:00";
    for (updated, expected) in [
        ("2026-11-30T11:59:30", "刚刚"),
        ("2026-11-30T11:55:00", "5分"),
        ("2026-11-30T10:00:00", "2时"),
        ("2026-11-27T12:00:00", "3天"),
        ("2026-10-01T12:00:00", "2月"),
        ("2025-01-01T12:00:00", "1年"),
        ("2026-11-30T12:01:00", "刚刚"),
    ] {
        assert_eq!(
            session_recency_label(updated, now).as_deref(),
            Some(expected)
        );
    }
    assert_eq!(session_recency_label("bad", now), None);
    assert_eq!(session_recency_label("2026-02-31T12:00:00", now), None);
}

#[test]
fn opening_a_history_row_paints_both_saved_messages() {
    let (mut app, commands, events) = workbench();
    app.sessions = vec![json!({"id":"saved","title":"Saved session"})];
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1280.0, 820.0];
    render_test_frame(&mut app, &ctx, size, vec![]);
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let pos = painted_text_position(&out, "Saved session").expect("session row must be visible");
    click_test_position(&mut app, &ctx, size, pos);
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::LoadSession { session, .. }) if session == "saved"
    ));
    events
        .send(EventMessage::Session {
            mode: "agent".into(),
            id: "saved".into(),
            value: json!([
                {"role":"user", "text":"Previously sent message"},
                {"role":"assistant", "markdown":"Previously saved reply"}
            ]),
        })
        .unwrap();
    app.receive_events();
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    assert!(
        painted_text(&out, "Previously sent message"),
        "user message is clipped"
    );
    assert!(
        painted_text(&out, "Previously saved reply"),
        "assistant reply is clipped"
    );
}

#[test]
fn composer_single_menu_groups_models_and_selects_across_providers() {
    let (mut app, _commands, _events) = workbench();
    app.profiles = vec![
        json!({"id":"profile-a", "provider":"Provider A", "label":"Alias A", "model":"model-a"}),
        json!({"id":"profile-b", "provider":"Provider B", "label":"Alias B", "model":"model-b"}),
        json!({"id":"profile-c", "provider":"Provider B", "label":"Alias C", "model":"model-c"}),
    ];
    app.profile = "profile-a".into();
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1280.0, 820.0];
    render_test_frame(&mut app, &ctx, size, vec![]);
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    assert!(painted_text(&out, "Provider A · model-a"));
    assert!(!painted_text(&out, "Alias A"));
    assert!(!painted_text(&out, "Provider A"));
    let model_box = painted_text_position(&out, "Provider A · model-a").unwrap();
    let out = click_test_position(&mut app, &ctx, size, model_box);
    let provider_a = painted_text_position(&out, "Provider A").expect("first group heading");
    let model_a = painted_text_position(&out, "model-a").expect("actual first model name");
    let provider_b = painted_text_position(&out, "Provider B").expect("second group heading");
    let model_b = painted_text_position(&out, "model-b").expect("first model from Provider B");
    let model_c = painted_text_position(&out, "model-c").expect("other model from Provider B");
    assert!(provider_a.y < model_a.y && model_a.y < provider_b.y);
    assert!(provider_b.y < model_b.y && model_b.y < model_c.y);
    assert!(!painted_text(&out, "Alias B"));
    let out = click_test_position(&mut app, &ctx, size, model_c);
    assert_eq!(app.profile, "profile-c");
    assert!(painted_text(&out, "Provider B · model-c"));
    assert!(
        !painted_text(&out, "model-c"),
        "the single menu closes after selection"
    );
    assert!(!painted_text(&out, "Alias C"));
}

#[test]
fn shell_keeps_send_and_settings_visible_and_file_layout_adapts() {
    let (mut app, _commands, _events) = workbench();
    app.prompt = "测试草稿".into();
    app.profile = "local-test".into();
    app.profiles = vec![json!({
        "id": "local-test",
        "provider": "测试供应商",
        "label": "测试模型",
        "reasoning_efforts": ["low", "high"]
    })];
    for size in [[1280.0, 820.0], [666.0, 500.0]] {
        let out = render_test_shell(&mut app, size);
        if !painted_text(&out, "↑") {
            for shape in &out.shapes {
                if let egui::Shape::Text(text) = &shape.shape {
                    eprintln!(
                        "{:?} {:?} {:?}",
                        text.galley.text(),
                        text.pos,
                        shape.clip_rect
                    );
                }
            }
            panic!("send control not visible at {size:?}");
        }
        assert!(
            painted_text(&out, "⚙  设置"),
            "settings not visible at {size:?}"
        );
    }
    app.panels.file_pane = true;
    assert!(painted_text(
        &render_test_shell(&mut app, [1280.0, 820.0]),
        "↑"
    ));
    let compact = render_test_shell(&mut app, [666.0, 500.0]);
    assert!(painted_text(&compact, "项目文件"));
    assert!(!painted_text(&compact, "↑"));
    app.panels.file_pane = false;
    app.panels.page = Page::Settings;
    let settings = render_test_shell(&mut app, [1280.0, 820.0]);
    assert!(!painted_text(&settings, "↑"));
    assert_eq!(app.prompt, "测试草稿");
}

#[test]
fn history_prefers_markdown_and_never_renders_html_as_source() {
    let message = message_from_value(&json!({
        "role": "assistant", "markdown": "**中文**", "html": "<b>中文</b>",
    }))
    .unwrap();
    assert_eq!(message.text, "**中文**");
    let legacy = message_from_value(&json!({"role": "assistant", "text": "原文"})).unwrap();
    assert_eq!(legacy.text, "原文");
    let missing =
        message_from_value(&json!({"role": "assistant", "html": "<b>旧格式</b>"})).unwrap();
    assert!(!missing.text.contains("<b>"));
}

#[test]
fn long_markdown_list_items_wrap_inside_the_assistant_bubble() {
    let (mut app, _commands, _events) = workbench();
    let long_item = "查阅天体信息：恒星、星系、星云和行星的观测数据与详细背景资料";
    app.messages = vec![ChatMessage::now(
        "assistant",
        format!("- {long_item}，并给出来源、测量范围以及适用的观测条件。"),
    )];
    let out = render_test_shell(&mut app, [620.0, 680.0]);
    let height = painted_text_height(&out, long_item).expect("Markdown list text should render");
    assert!(
        height > 20.0,
        "long list item should wrap onto multiple lines, got a {height:.1}px galley"
    );
}

#[test]
fn markdown_ordered_marker_shares_the_chinese_text_baseline() {
    let (mut app, _, _) = workbench();
    app.messages = vec![ChatMessage::now(
        "assistant",
        "1. 中文列表项目与编号应共用同一基线。".to_owned(),
    )];
    let out = render_test_shell(&mut app, [760.0, 620.0]);
    let marker = painted_glyph_anchors(&out, "1.", '1').expect("number marker should render");
    let text =
        painted_glyph_anchors(&out, "中文列表项目", '中').expect("Chinese list text should render");
    assert!(
        // egui rounds text galleys and painter coordinates separately.
        (marker.0 - text.0).abs() <= 1.0,
        "number baseline {:.2} should match CJK baseline {:.2}",
        marker.0,
        text.0
    );
}

#[test]
fn markdown_bullet_center_tracks_the_chinese_text_metrics() {
    let (mut app, _, _) = workbench();
    app.messages = vec![ChatMessage::now(
        "assistant",
        "- 中文列表项目的圆点应跟随文字字形定位。".to_owned(),
    )];
    let out = render_test_shell(&mut app, [760.0, 620.0]);
    let (_, text_x, text_center) =
        painted_glyph_anchors(&out, "中文列表项目", '中').expect("Chinese list text should render");
    let bullet_center = painted_circle_centers(&out)
        .into_iter()
        .filter(|center| center.x < text_x && center.x > text_x - 60.0)
        .min_by(|a, b| {
            (a.y - text_center)
                .abs()
                .total_cmp(&(b.y - text_center).abs())
        })
        .expect("unordered list bullet should render");
    assert!(
        (bullet_center.y - text_center).abs() <= 1.0,
        "bullet center {:.2} should match CJK glyph center {:.2}",
        bullet_center.y,
        text_center
    );
}

#[test]
fn assistant_markdown_adds_leading_to_wrapped_lines_and_neighboring_items() {
    let markdown = format!(
        "- 第一条：{}\n- 第二条：简短条目\n- 第三条：简短条目",
        "这是用来检查同一个列表条目里多行间距的中文句子。".repeat(4)
    );
    let render = |leading, item_gap| {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut cache = CommonMarkCache::default();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(420.0, 580.0),
                )),
                ..Default::default()
            },
            |ui| {
                theme::use_chat_markdown_font(ui);
                ui.spacing_mut().item_spacing.y = item_gap;
                CommonMarkViewer::new()
                    .extra_prose_line_height(leading)
                    .show(ui, &mut cache, &markdown);
            },
        );
        out.textures_delta.clear();
        out
    };
    let compact = render(0.0, 4.0);
    let relaxed = render(4.0, 6.0);
    let height = |out| painted_text_height(out, "第一条").expect("wrapped text should render");
    assert!(height(&relaxed) >= height(&compact) + 8.0);
    let gap = |out| {
        let second = painted_glyph_anchors(out, "第二条", '第').unwrap();
        let third = painted_glyph_anchors(out, "第三条", '第').unwrap();
        third.0 - second.0
    };
    assert!(gap(&relaxed) >= gap(&compact) + 4.0);
}

#[test]
fn history_markdown_keeps_nested_bullets_and_wrapped_text_aligned() {
    let (mut app, _, events) = workbench();
    app.load_session("saved".into());
    let markdown = "1. 外层编号\n   - 子项正文：".to_owned()
        + &"接着测试中文正文在较窄窗口按同一列折行。".repeat(5);
    events
        .send(EventMessage::Session {
            mode: "agent".into(),
            id: "saved".into(),
            value: json!([{"role":"assistant", "markdown":markdown}]),
        })
        .unwrap();
    app.receive_events();
    let out = render_test_shell(&mut app, [680.0, 760.0]);
    let nested = painted_glyph_anchors(&out, "子项正文", '子').expect("nested text should render");
    let outer = painted_glyph_anchors(&out, "外层编号", '外').expect("outer text should render");
    assert!(nested.1 > outer.1 && nested.0 > outer.0);
    assert!(
        painted_circle_centers(&out).into_iter().any(|center| {
            (0.0..60.0).contains(&(nested.1 - center.x)) && (center.y - nested.2).abs() <= 1.0
        }),
        "nested marker should be left of the body and line up with its first row"
    );
    let height = painted_text_height(&out, "子项正文").expect("nested body should render");
    assert!(height > 30.0, "nested body should wrap, got {height:.1}");
}

#[test]
fn final_markdown_replaces_stream_and_keeps_supplemental_answers() {
    let (mut app, _, _) = workbench();
    app.busy = true;
    app.apply_turn_event(json!({"kind": "delta", "text": "临时"}));
    app.apply_turn_event(json!({"kind": "done", "markdown": "最终回复", "user_replies": ["补充"]}));
    assert_eq!(app.messages.len(), 2);
    assert_eq!(app.messages[0].role, "user");
    assert_eq!(app.messages[0].text, "补充");
    assert_eq!(app.messages[1].text, "最终回复");
    assert!(app.stream.is_empty());
    assert!(app.busy, "only TurnClosed may unlock the UI");
}

#[test]
fn final_answer_falls_back_to_stream_without_markdown() {
    let (mut app, _, _) = workbench();
    app.apply_turn_event(json!({"kind": "delta", "text": "第一段"}));
    app.apply_turn_event(json!({"kind": "delta", "text": "第二段"}));
    app.apply_turn_event(json!({"kind": "done", "html": "<p>第一段第二段</p>"}));
    assert_eq!(app.messages[0].text, "第一段第二段");
}

#[test]
fn resume_uses_original_profile_and_cannot_start_twice() {
    let (mut app, commands, _) = workbench();
    waiting_task(&mut app);
    app.resume_pending();
    app.resume_pending();
    let CommandMessage::StartTurn(payload) = commands.try_recv().unwrap() else {
        panic!("expected resume request");
    };
    assert_eq!(payload["profile"], "original-profile");
    assert_eq!(payload["session"], "test-session");
    assert_eq!(payload["resume"], true);
    assert!(payload.get("skills").is_none());
    assert!(app.busy);
    assert!(
        commands.try_recv().is_err(),
        "duplicate resume must not be queued"
    );
}

#[test]
fn running_task_is_not_resumable() {
    let (mut app, commands, _) = workbench();
    waiting_task(&mut app);
    app.pending.as_mut().unwrap()["status"] = json!("running");
    app.resume_pending();
    assert!(!app.busy);
    assert!(commands.try_recv().is_err());
}

#[test]
fn failed_resume_does_not_lock_the_ui() {
    let (mut app, commands, _) = workbench();
    waiting_task(&mut app);
    drop(commands);
    app.resume_pending();
    assert!(!app.busy);
    assert!(app.pending.is_some());
    assert!(!app.error.is_empty());
}

#[test]
fn stop_and_continue_waits_for_stop_confirmation_and_no_pending_task() {
    let (mut app, commands, events) = workbench();
    app.session = Some("test-session".into());
    app.profile = "default".into();
    app.profiles = vec![json!({"id":"default","model":"test-model"})];
    app.busy = true;
    app.prompt = "按新方向继续".into();
    app.request_stop_and_continue();

    assert_eq!(app.prompt, "");
    assert!(matches!(commands.try_recv(), Ok(CommandMessage::Stop)));
    app.apply_turn_event(json!({"kind":"stopped","pending":[]}));
    events.send(EventMessage::TurnClosed).unwrap();
    app.receive_events();
    assert!(!app.busy);
    assert!(app.continue_waiting_for_pending);
    while let Ok(command) = commands.try_recv() {
        assert!(!matches!(command, CommandMessage::StartTurn(_)));
    }

    events
        .send(EventMessage::Pending {
            mode: "agent".into(),
            id: "test-session".into(),
            value: Value::Null,
        })
        .unwrap();
    app.receive_events();
    let CommandMessage::StartTurn(payload) = commands.try_recv().unwrap() else {
        panic!("expected the explicitly queued continuation after stop and pending checks");
    };
    assert_eq!(payload["text"], "按新方向继续");
    assert_eq!(payload["session"], "test-session");
    assert!(app.busy);
    assert!(app.prompt.is_empty());
}

#[test]
fn stop_and_continue_never_autosends_after_disconnect_or_a_pending_task() {
    let (mut app, commands, events) = workbench();
    app.session = Some("test-session".into());
    app.busy = true;
    app.continue_after_stop = Some("保留这条补充".into());
    events.send(EventMessage::TurnClosed).unwrap();
    app.receive_events();
    assert_eq!(app.prompt, "保留这条补充");
    assert!(
        commands
            .try_iter()
            .all(|command| !matches!(command, CommandMessage::StartTurn(_)))
    );

    app.busy = false;
    app.prompt.clear();
    app.pending = None;
    app.continue_after_stop = Some("仍要保留".into());
    app.stop_confirmed = true;
    app.continue_waiting_for_pending = true;
    events
        .send(EventMessage::Pending {
            mode: "agent".into(),
            id: "test-session".into(),
            value: json!({"status":"waiting","run_id":"still-pending"}),
        })
        .unwrap();
    app.receive_events();
    assert_eq!(app.prompt, "仍要保留");
    assert!(app.pending.is_some());
    assert!(
        commands
            .try_iter()
            .all(|command| !matches!(command, CommandMessage::StartTurn(_)))
    );
}

#[test]
fn failed_submission_keeps_the_unsent_prompt() {
    let (mut app, commands, _) = workbench();
    app.profile = "test-profile".to_owned();
    app.prompt = "尚未发送的中文问题".to_owned();
    drop(commands);
    app.send_prompt();
    assert!(!app.busy);
    assert_eq!(app.prompt, "尚未发送的中文问题");
    assert!(app.messages.is_empty());
    assert!(!app.error.is_empty());
}

#[test]
fn pending_task_blocks_new_questions() {
    let (mut app, commands, _) = workbench();
    waiting_task(&mut app);
    app.prompt = "不要绕过待审批任务".to_owned();
    app.send_prompt();
    assert!(commands.try_recv().is_err());
    assert_eq!(app.prompt, "不要绕过待审批任务");
}

#[test]
fn loading_a_session_checks_pending_state_before_accepting_a_prompt() {
    let (mut app, commands, events) = workbench();
    app.profile = "test-profile".into();
    app.prompt = "保留输入直到确认任务状态".into();
    app.load_session("test-session".into());
    assert!(app.pending_loading);
    app.send_prompt();
    assert_eq!(app.prompt, "保留输入直到确认任务状态");
    assert!(
        commands
            .try_iter()
            .all(|command| !matches!(command, CommandMessage::StartTurn(_)))
    );

    events
        .send(EventMessage::Pending {
            mode: "agent".into(),
            id: "test-session".into(),
            value: json!({"status":"waiting","run_id":"existing"}),
        })
        .unwrap();
    app.receive_events();
    assert!(!app.pending_loading);
    assert!(app.pending.is_some());
    app.send_prompt();
    assert_eq!(app.prompt, "保留输入直到确认任务状态");
    assert!(
        commands
            .try_iter()
            .all(|command| !matches!(command, CommandMessage::StartTurn(_)))
    );
}

#[test]
fn stale_history_and_pending_events_do_not_replace_current_session() {
    let (mut app, _, events) = workbench();
    app.mode = "code".to_owned();
    app.session = Some("current".to_owned());
    events
        .send(EventMessage::Session {
            mode: "code".to_owned(),
            id: "old".to_owned(),
            value: json!([{"role": "assistant", "markdown": "过期"}]),
        })
        .unwrap();
    events
        .send(EventMessage::Pending {
            mode: "agent".to_owned(),
            id: "current".to_owned(),
            value: json!({"status": "waiting"}),
        })
        .unwrap();
    app.receive_events();
    assert!(app.messages.is_empty());
    assert!(app.pending.is_none());
}

#[test]
fn invalidation_clears_cached_approval_choices() {
    let (mut app, _, _) = workbench();
    app.interactions.push(json!({"id": "old"}));
    app.chosen_decisions
        .insert("old".to_owned(), vec![Some(json!({"type": "approve"}))]);
    app.edit_buffers.insert("old:0".to_owned(), "{}".to_owned());
    app.note_buffers
        .insert("old:0".to_owned(), "旧决策".to_owned());
    app.submitted_interactions.insert("old".to_owned());
    app.apply_turn_event(json!({"kind": "decision_invalidated", "ids": ["old"]}));
    assert!(app.interactions.is_empty());
    assert!(app.chosen_decisions.is_empty());
    assert!(app.edit_buffers.is_empty());
    assert!(app.note_buffers.is_empty());
    assert!(app.submitted_interactions.is_empty());
}

#[test]
fn approval_error_requires_batch_choices_to_be_reviewed_again() {
    let (mut app, _, _) = workbench();
    app.submitted_interactions.insert("review".to_owned());
    app.chosen_decisions
        .insert("review".to_owned(), vec![Some(json!({"type": "approve"}))]);
    app.apply_turn_event(
        json!({"kind": "decision_error", "id": "review", "text": "文件已变化，请重新审核。"}),
    );
    assert!(!app.submitted_interactions.contains("review"));
    assert!(!app.chosen_decisions.contains_key("review"));
    assert!(app.error.contains("重新审核"));
}

#[test]
fn stopping_does_not_unlock_an_active_turn_early() {
    let (mut app, _, events) = workbench();
    app.busy = true;
    app.apply_turn_event(json!({"kind": "stopped", "text": "已停止"}));
    assert!(app.busy);
    events.send(EventMessage::TurnClosed).unwrap();
    app.receive_events();
    assert!(!app.busy);
}

#[test]
fn new_session_drops_stream_and_cached_interactions() {
    let (mut app, _, _) = workbench();
    app.stream = "旧回答".to_owned();
    app.draft = "旧草稿".to_owned();
    app.error = "旧错误".to_owned();
    app.edit_buffers
        .insert("old".to_owned(), "旧决策".to_owned());
    app.new_session();
    assert!(app.stream.is_empty());
    assert!(app.draft.is_empty());
    assert!(app.error.is_empty());
    assert!(app.edit_buffers.is_empty());
}

#[test]
fn single_decision_matches_batched_and_per_call_protocols() {
    let decision = json!({"type": "approve"});
    assert_eq!(
        single_decision_value(&json!({"protocol": "batched"}), decision.clone()),
        json!({"decisions": [decision.clone()]})
    );
    assert_eq!(
        single_decision_value(&json!({"protocol": "per_call"}), decision.clone()),
        decision
    );
}

#[test]
fn edited_approval_preserves_tool_name_and_requires_an_object() {
    let action = json!({"name": "write_file", "allowed_decisions": ["edit"]});
    let args = r#"{"file_path":"中文.txt","content":"你好"}"#.to_owned();
    let decision = make_approval_decision("edit", &action, Some(&args), None).unwrap();
    assert_eq!(decision["edited_action"]["name"], "write_file");
    assert_eq!(decision["edited_action"]["args"]["file_path"], "中文.txt");
    for bad in ["not-json", "[]", "null", "42"] {
        assert!(make_approval_decision("edit", &action, Some(&bad.to_owned()), None).is_err());
    }
}

#[test]
fn unsupported_approval_is_rejected_locally() {
    let action = json!({"name": "write_file", "allowed_decisions": ["reject"]});
    assert!(make_approval_decision("approve", &action, None, None).is_err());
    assert!(make_approval_decision("unexpected", &action, None, None).is_err());
}

#[test]
fn reject_has_a_reason_and_respond_requires_nonempty_text() {
    let action = json!({"name": "run_powershell", "allowed_decisions": ["reject", "respond"]});
    let reject = make_approval_decision("reject", &action, None, None).unwrap();
    assert!(!reject["message"].as_str().unwrap().is_empty());
    assert!(make_approval_decision("respond", &action, None, Some(&"  ".to_owned())).is_err());
    let respond =
        make_approval_decision("respond", &action, None, Some(&" 已手动完成 ".to_owned())).unwrap();
    assert_eq!(respond["message"], "已手动完成");
}

#[test]
fn native_api_urls_are_limited_to_same_loopback_api_origin() {
    let query = vec![
        ("mode".to_owned(), "chat".to_owned()),
        ("path".to_owned(), "中文/含 空格.txt".to_owned()),
    ];
    let url = network::api_url("http://127.0.0.1:8765", "/api/files", &query).unwrap();
    assert_eq!(url.origin().ascii_serialization(), "http://127.0.0.1:8765");
    assert!(
        url.as_str()
            .contains("%E4%B8%AD%E6%96%87%2F%E5%90%AB+%E7%A9%BA%E6%A0%BC.txt")
    );
    for path in [
        "/",
        "/api/files?url=https://example.com",
        "/api/../settings",
        "//example.com/api/settings",
    ] {
        assert!(
            network::api_url("http://127.0.0.1:8765", path, &[]).is_err(),
            "unexpectedly accepted {path}"
        );
    }
}

#[test]
fn api_route_segments_escape_unicode_and_path_separators() {
    assert_eq!(panels::segment("job/中文"), "job%2F%E4%B8%AD%E6%96%87");
    assert_eq!(panels::segment("a b?c"), "a%20b%3Fc");
}

#[test]
fn ui_scale_preferences_are_limited_to_supported_steps() {
    assert_eq!(nearest_ui_scale(0.951), 0.95);
    assert_eq!(nearest_ui_scale(1.18), 1.20);
    assert_eq!(nearest_ui_scale(3.0), 1.20);
}

#[test]
fn chat_submission_keeps_attachments_skills_and_qwen_effort_in_payload() {
    let (mut app, commands, _) = workbench();
    app.profile = "qwen-test".into();
    app.profiles = vec![json!({"id":"qwen-test","model":"qwen3.8-27b-coder390"})];
    app.prompt = "  查看星表  ".into();
    app.mode = "chat".into();
    app.panels.attachments = vec!["data/catalog.csv".into()];
    app.panels.selected_skills = vec![json!({"name":"table-reader","checksum":"abc"})];
    app.panels.reasoning_effort = "xhigh".into();
    app.send_prompt();
    let CommandMessage::StartTurn(payload) = commands.try_recv().unwrap() else {
        panic!("expected start turn");
    };
    assert_eq!(payload["text"], "查看星表");
    assert_eq!(payload["attachments"][0], "data/catalog.csv");
    assert_eq!(payload["skills"][0]["name"], "table-reader");
    assert_eq!(payload["reasoning_effort"], "xhigh");
    assert!(app.messages[0].text.contains("catalog.csv"));
    assert!(app.panels.attachments.is_empty());
    assert!(app.panels.selected_skills.is_empty());
}

#[test]
fn chat_submission_sends_only_declared_model_reasoning_levels() {
    let (mut app, commands, _) = workbench();
    app.profile = "reasoner".into();
    app.profiles = vec![
        json!({"id":"reasoner","provider":"Example","model":"reasoning-model","reasoning_efforts":["low","high"]}),
    ];
    app.prompt = "分析观测数据".into();
    app.panels.reasoning_effort = "high".into();
    app.send_prompt();
    let CommandMessage::StartTurn(payload) = commands.try_recv().unwrap() else {
        panic!("expected start turn");
    };
    assert_eq!(payload["reasoning_effort"], "high");
}

#[test]
fn unapplied_supplements_are_restored_once_without_losing_current_draft() {
    let (mut app, _, _) = workbench();
    app.supplements
        .insert("supplement-1".into(), "补充约束".into());
    app.prompt = "继续说明".into();
    app.restore_supplements(&json!([{"id":"supplement-1"}]));
    assert_eq!(app.prompt, "补充约束\n\n继续说明");
    app.restore_supplements(&json!([{"id":"supplement-1"}]));
    assert_eq!(app.prompt, "补充约束\n\n继续说明");
}

#[test]
fn archived_session_requires_restore_before_a_new_turn() {
    let (mut app, commands, events) = workbench();
    app.profile = "local".into();
    app.session = Some("archived".into());
    app.sessions = vec![json!({"id":"archived", "archived":true})];
    app.prompt = "继续".into();
    app.send_prompt();
    assert!(commands.try_recv().is_err());
    assert_eq!(app.prompt, "继续");
    events
        .send(EventMessage::SessionArchived {
            mode: "agent".into(),
            id: "archived".into(),
            archived: false,
        })
        .unwrap();
    app.receive_events();
    commands.try_iter().for_each(drop);
    app.approval_mode = "read_only".into();
    app.send_prompt();
    let CommandMessage::StartTurn(payload) = commands.try_recv().unwrap() else {
        panic!("expected new turn");
    };
    assert_eq!(payload["approval_mode"], "read_only");
}

#[test]
fn project_switch_clears_project_data_and_keeps_unsent_text() {
    let (mut app, commands, events) = workbench();
    app.session = Some("previous-project".into());
    app.prompt = "未发送的文字".into();
    app.panels.attachments = vec!["previous.txt".into()];
    app.panels.selected_skills = vec![json!({"name":"previous"})];
    app.project_switching = true;
    events
        .send(EventMessage::ProjectChanged(
            json!({"path":"C:/new-project"}),
        ))
        .unwrap();
    app.receive_events();
    assert!(app.session.is_none());
    assert!(app.panels.attachments.is_empty());
    assert!(app.panels.selected_skills.is_empty());
    assert_eq!(app.prompt, "未发送的文字");
    assert!(!app.project_switching);
    assert!(matches!(
        commands.try_recv(),
        Ok(CommandMessage::RefreshState { .. })
    ));
}

#[test]
fn clicking_any_mode_from_settings_or_tool_page_opens_new_conversation() {
    let (mut app, commands, _) = workbench();
    let ctx = egui::Context::default();
    let size = [1000.0, 680.0];

    // Clicking the current mode ("Agent") from Settings opens a new conversation.
    app.session = Some("old-session".into());
    app.messages.push(ChatMessage::now("user", "旧消息"));
    app.panels.page = Page::Settings;
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let agent_pos = painted_text_position(&out, "Agent").unwrap();
    click_test_position(&mut app, &ctx, size, agent_pos);
    assert_eq!(app.mode, "agent");
    assert_eq!(app.panels.page, Page::Conversation);
    assert!(app.session.is_none());
    assert!(app.messages.is_empty());

    // Clicking another mode ("Chat") from a tool page (Subagents) also opens a new conversation.
    app.session = Some("another-session".into());
    app.messages.push(ChatMessage::now("user", "另一条消息"));
    app.panels.page = Page::Subagents;
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let chat_pos = painted_text_position(&out, "Chat").unwrap();
    click_test_position(&mut app, &ctx, size, chat_pos);
    assert_eq!(app.mode, "chat");
    assert_eq!(app.panels.page, Page::Conversation);
    assert!(app.session.is_none());
    assert!(app.messages.is_empty());
    assert!(
        std::iter::from_fn(|| commands.try_recv().ok())
            .any(|cmd| matches!(cmd, CommandMessage::RefreshState { mode } if mode == "chat"))
    );
}

#[test]
fn ui_preferences_parse_legacy_and_complete_formats() {
    let legacy = parse_ui_preferences(r#"{"scale": 1.0}"#);
    assert_eq!(legacy.scale, 1.0);
    assert_eq!(legacy.default_mode, "agent");
    assert!(!legacy.onboarding_done);

    let full = parse_ui_preferences(
        r#"{"scale": 1.1, "default_mode": "research", "onboarding_done": true}"#,
    );
    assert_eq!(full.scale, 1.1);
    assert_eq!(full.default_mode, "research");
    assert!(full.onboarding_done);

    let invalid = parse_ui_preferences("not-json");
    assert_eq!(invalid.default_mode, "agent");
    assert!(!invalid.onboarding_done);
}

#[test]
fn first_launch_onboarding_explains_modes_and_supports_skipping_to_preferred_mode() {
    let (command_tx, command_rx) = mpsc::channel();
    let (_event_tx, event_rx) = mpsc::channel();
    let mut app = NativeWorkbench::new_with_prefs(
        command_tx,
        event_rx,
        UiPreferences {
            scale: 0.95,
            default_mode: "agent".into(),
            onboarding_done: false,
            mode_prompt_disabled: Vec::new(),
        },
    );
    assert!(app.onboarding.open);
    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1000.0, 820.0];
    let out = render_test_frame(&mut app, &ctx, size, vec![]);

    for (_, title, _) in onboarding::MODE_CARDS {
        assert!(
            painted_text(&out, title),
            "onboarding should show mode card {title}"
        );
    }

    let research_pos = painted_text_position(&out, "Research · 科研构思模式").unwrap();
    let out = click_test_position(&mut app, &ctx, size, research_pos);
    assert_eq!(app.onboarding.preferred_mode, "research");

    let skip_pos = painted_text_position(&out, "暂时跳过，直接进入").unwrap();
    click_test_position(&mut app, &ctx, size, skip_pos);

    assert!(!app.onboarding.open);
    assert!(app.onboarding_done);
    assert_eq!(app.mode, "research");
    assert_eq!(app.default_mode, "research");
    assert!(
        std::iter::from_fn(|| command_rx.try_recv().ok())
            .any(|cmd| matches!(cmd, CommandMessage::RefreshState { mode } if mode == "research"))
    );
}

#[test]
fn onboarding_saves_api_key_and_enters_preferred_mode() {
    let (command_tx, command_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let mut app = NativeWorkbench::new_with_prefs(
        command_tx,
        event_rx,
        UiPreferences {
            scale: 0.95,
            default_mode: "agent".into(),
            onboarding_done: false,
            mode_prompt_disabled: Vec::new(),
        },
    );
    // Drain initial RefreshState and onboarding_settings GET
    let settings_req_id = std::iter::from_fn(|| command_rx.try_recv().ok())
        .find_map(|cmd| match cmd {
            CommandMessage::Api(req) if req.key == "onboarding_settings" => Some(req.id),
            _ => None,
        })
        .expect("should request initial settings");

    event_tx
        .send(EventMessage::Api {
            id: settings_req_id,
            key: "onboarding_settings".into(),
            result: Ok(json!({
                "revision": "rev-1",
                "port": 8765,
                "models": [],
                "web_advisor": {"enabled": false, "timeout": 180, "auto_close_minutes": 0}
            })),
        })
        .unwrap();
    app.receive_events();

    app.onboarding.preferred_mode = "code".into();
    // Empty API key should fail local validation
    assert!(app.onboarding.build_save_payload().is_err());

    app.onboarding.api_key = "test-onboarding-key".into();
    let (profile_id, payload) = app.onboarding.build_save_payload().unwrap();
    assert_eq!(profile_id, "default");
    assert_eq!(payload["models"][0]["api_key"], "test-onboarding-key");
    assert_eq!(payload["models"][0]["model"], "deepseek-chat");

    event_tx
        .send(EventMessage::Api {
            id: 99,
            key: "onboarding_save".into(),
            result: Ok(json!({
                "revision": "rev-2",
                "port": 8765,
                "models": [{"id": "default", "model": "deepseek-chat", "provider": "DeepSeek"}],
                "web_advisor": {"enabled": false, "timeout": 180, "auto_close_minutes": 0}
            })),
        })
        .unwrap();
    app.receive_events();

    assert!(!app.onboarding.open);
    assert!(app.onboarding.api_key.is_empty());
    assert!(app.onboarding_done);
    assert_eq!(app.mode, "code");
    assert_eq!(app.default_mode, "code");
    assert_eq!(app.profile, "default");
}

#[test]
fn ssh_workspace_renders_tabs_terminal_and_sends_output_to_ai() {
    use base64::Engine as _;

    let (mut app, commands, events) = workbench();
    app.panels.page = Page::Ssh;
    let ctx = egui::Context::default();

    // First frame triggers GET /api/ssh/state
    render_test_frame(&mut app, &ctx, [1280.0, 800.0], vec![]);
    let state_id = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            CommandMessage::Api(req) if req.key == "ssh_state" => Some(req.id),
            _ => None,
        })
        .expect("SSH page should load initial state");

    events
        .send(EventMessage::Api {
            id: state_id,
            key: "ssh_state".into(),
            result: Ok(json!({
                "profiles": [{
                    "id": "gpu-node",
                    "name": "GPU Cluster",
                    "group": "Compute",
                    "host": "gpu01.internal",
                    "port": 22,
                    "username": "astro",
                    "auth_type": "key",
                    "key_path": "~/.ssh/id_ed25519",
                    "remember_secret": true,
                    "has_saved_password": false,
                    "has_saved_passphrase": false
                }],
                "snippets": [{
                    "id": "gpu-smi",
                    "group": "Monitor",
                    "name": "GPU Status",
                    "command": "nvidia-smi",
                    "auto_enter": true
                }],
                "tabs": [{
                    "tab_id": "tab-1",
                    "profile_id": "gpu-node",
                    "title": "GPU Cluster",
                    "host": "gpu01.internal",
                    "port": 22,
                    "username": "astro",
                    "auth_type": "key",
                    "cols": 100,
                    "rows": 30,
                    "status": "connected",
                    "error": "",
                    "remote_cwd": "/home/astro"
                }]
            })),
        })
        .unwrap();
    app.receive_events();

    let encoded = base64::engine::general_purpose::STANDARD.encode("CUDA_ERROR: out of memory\r\n");
    events
        .send(EventMessage::SshWs {
            tab_id: "tab-1".into(),
            event: json!({"kind": "output", "data_b64": encoded, "seq": 1}),
        })
        .unwrap();
    app.receive_events();

    render_test_frame(&mut app, &ctx, [1280.0, 800.0], vec![]);
    let tab = app.panels.ssh.tabs.get("tab-1").expect("active tab exists");
    assert_eq!(tab.term.line_text(0), "CUDA_ERROR: out of memory");

    // Simulate clicking "输出发给 AI" handoff
    app.panels.ssh.send_to_ai_pending = Some(format!(
        "以下是远程服务器 `{}` 的终端输出，请帮我分析：\n```\n{}\n```\n",
        tab.title(),
        tab.term.tail_text(10)
    ));
    render_test_frame(&mut app, &ctx, [1280.0, 800.0], vec![]);
    assert_eq!(app.panels.page, Page::Conversation);
    assert!(app.prompt.contains("CUDA_ERROR: out of memory"));
}

#[test]
fn ssh_import_reveals_servers_in_toolbar_sidebar_and_welcome_view() {
    let (mut app, commands, events) = workbench();
    app.panels.page = Page::Ssh;
    app.panels.ssh.show_left = false;
    app.panels.ssh.profile_draft.editing = true;
    app.panels.ssh.server_filter = "stale".into();
    let ctx = egui::Context::default();

    render_test_frame(&mut app, &ctx, [1280.0, 800.0], vec![]);
    let state_id = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            CommandMessage::Api(req) if req.key == "ssh_state" => Some(req.id),
            _ => None,
        })
        .expect("initial ssh_state");

    events
        .send(EventMessage::Api {
            id: state_id,
            key: "ssh_state".into(),
            result: Ok(json!({"profiles": [], "snippets": [], "tabs": []})),
        })
        .unwrap();
    app.receive_events();

    let import_id = app.panels.next_request_id("ssh_import");
    events
        .send(EventMessage::Api {
            id: import_id,
            key: "ssh_import".into(),
            result: Ok(json!({
                "added": 2,
                "skipped": 0,
                "state": {
                    "profiles": [
                        {"id": "gpu-a", "name": "GPU Node A", "group": "SSH Config 导入", "host": "10.0.0.10", "port": 22, "username": "lee", "auth_type": "key"},
                        {"id": "gpu-b", "name": "GPU Node B", "group": "SSH Config 导入", "host": "10.0.0.11", "port": 22, "username": "lee", "auth_type": "key"}
                    ],
                    "snippets": [],
                    "tabs": []
                }
            })),
        })
        .unwrap();
    app.receive_events();

    assert!(app.panels.ssh.show_left);
    assert!(!app.panels.ssh.profile_draft.editing);
    assert!(app.panels.ssh.server_filter.is_empty());

    let out = render_test_frame(&mut app, &ctx, [1280.0, 800.0], vec![]);
    assert!(painted_text(&out, "选择服务器 (2) ▾"));
    assert!(painted_text(&out, "GPU Node A"));
    assert!(painted_text(&out, "GPU Node B"));

    // Drag the left SSH splitter right by 48 px across frames and verify left_width tracks smoothly.
    app.panels.ssh.left_width = 248.0;
    let before = render_test_frame(&mut app, &ctx, [1280.0, 800.0], vec![]);
    let (splitter_x, splitter_y) = before
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::LineSegment { points: [a, b], .. }
                if (a.x - b.x).abs() < 0.5 && (b.y - a.y).abs() > 300.0 && a.x > 300.0 =>
            {
                Some((a.x, (a.y + b.y) * 0.5))
            }
            _ => None,
        })
        .expect("SSH splitter vertical line should be rendered");
    // Left server labels must be clipped strictly to the left of the splitter.
    let gpu_pos = painted_text_position(&before, "GPU Node A").expect("GPU Node A painted");
    assert!(gpu_pos.x < splitter_x);

    render_test_frame(
        &mut app,
        &ctx,
        [1280.0, 800.0],
        vec![
            egui::Event::PointerMoved(egui::pos2(splitter_x, splitter_y)),
            egui::Event::PointerButton {
                pos: egui::pos2(splitter_x, splitter_y),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    render_test_frame(
        &mut app,
        &ctx,
        [1280.0, 800.0],
        vec![egui::Event::PointerMoved(egui::pos2(splitter_x + 48.0, splitter_y))],
    );
    render_test_frame(
        &mut app,
        &ctx,
        [1280.0, 800.0],
        vec![egui::Event::PointerButton {
            pos: egui::pos2(splitter_x + 48.0, splitter_y),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(
        app.panels.ssh.left_width > 248.0,
        "expected left_width > 248.0 after drag, got {}",
        app.panels.ssh.left_width
    );
}

#[test]
fn composer_prompt_button_opens_viewer_and_toggles_use_default_prompt() {
    let (mut app, commands, events) = workbench();
    app.profile = "p1".into();
    app.profiles = vec![json!({"id": "p1", "provider": "OpenAI", "model": "gpt-4o"})];
    events
        .send(EventMessage::State {
            mode: "agent".into(),
            value: json!({
                "profiles": app.profiles,
                "sessions": [],
                "projects": {},
                "workspace_path": "/tmp/ws",
                "mode_prompts": {
                    "agent": "AGENT_DEFAULT_PROMPT_BODY",
                    "chat": "CHAT_DEFAULT_PROMPT_BODY",
                    "research": "RESEARCH_DEFAULT_PROMPT_BODY",
                    "code": "CODE_DEFAULT_PROMPT_BODY"
                }
            }),
        })
        .unwrap();
    app.receive_events();

    let ctx = egui::Context::default();
    theme::install(&ctx);
    let size = [1100.0, 800.0];
    let out = render_test_frame(&mut app, &ctx, size, vec![]);
    let btn_pos = painted_text_position(&out, "提示词 ✓").expect("prompt toggle visible");
    let out = click_test_position(&mut app, &ctx, size, btn_pos);
    assert!(app.prompt_viewer_open);
    assert!(painted_text(&out, "AGENT_DEFAULT_PROMPT_BODY"));

    // Toggle off default prompt for agent mode, then send a prompt
    let chk_pos = painted_text_position(&out, "在「Agent」模式中启用默认系统提示词")
        .expect("checkbox visible");
    let out = click_test_position(&mut app, &ctx, size, chk_pos);
    assert!(!app.is_mode_prompt_enabled("agent"));
    assert!(app.is_mode_prompt_enabled("chat"));
    assert!(painted_text(&out, "提示词 ✕"));

    app.prompt = "hello without mode prompt".into();
    app.send_prompt();
    let payload = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            CommandMessage::StartTurn(p) => Some(p),
            _ => None,
        })
        .expect("StartTurn payload");
    assert_eq!(payload["use_default_prompt"], false);
}

#[test]
fn settings_page_shows_full_content_without_collapsing_height() {
    let (mut app, commands, events) = workbench();
    events
        .send(EventMessage::State {
            mode: "agent".into(),
            value: json!({
                "profiles": [{"id": "default", "provider": "OpenAI", "model": "gpt-4o"}],
                "sessions": [],
                "projects": {},
                "workspace_path": "/tmp/ws",
            }),
        })
        .unwrap();
    app.receive_events();
    app.panels.page = Page::Settings;

    let ctx = egui::Context::default();
    theme::install(&ctx);
    let _ = render_test_frame(&mut app, &ctx, [1280.0, 820.0], vec![]);
    let req_id = std::iter::from_fn(|| commands.try_recv().ok())
        .find_map(|cmd| match cmd {
            CommandMessage::Api(req) if req.key == "settings" => Some(req.id),
            _ => None,
        })
        .expect("settings request issued");
    events
        .send(EventMessage::Api {
            id: req_id,
            key: "settings".into(),
            result: Ok(json!({
                "revision": "r1",
                "port": 8765,
                "models": [{"id": "default", "label": "Default", "provider": "OpenAI", "model": "gpt-4o", "has_key": true}],
                "web_advisor": {"enabled": false, "timeout": 180, "auto_close_minutes": 0},
                "mode_prompts": {"agent": "A", "chat": "C", "research": "R", "code": "K"},
                "default_mode_prompts": {"agent": "A", "chat": "C", "research": "R", "code": "K"}
            })),
        })
        .unwrap();
    app.receive_events();

    let out = render_test_frame(&mut app, &ctx, [1280.0, 820.0], vec![]);
    let top_pos = painted_text_position(&out, "界面与启动偏好").expect("top section visible");
    let tabs_pos = painted_text_position(&out, "模型档案").expect("tabs visible");
    let port_pos =
        painted_text_position(&out, "服务端口（下次后端启动时生效）").expect("port field visible");
    let model_pos = painted_text_position(&out, "模型 ID").expect("model id visible");
    assert!(top_pos.y > 40.0 && top_pos.y < 250.0, "unexpected top_pos: {top_pos:?}");
    assert!(
        tabs_pos.y > top_pos.y && port_pos.y > tabs_pos.y && model_pos.y > port_pos.y,
        "tabs={tabs_pos:?}, port={port_pos:?}, model={model_pos:?}"
    );
    let tall_out = render_test_frame(&mut app, &ctx, [1280.0, 1800.0], vec![]);
    assert!(painted_text(&tall_out, "保存工作区设置"));
}

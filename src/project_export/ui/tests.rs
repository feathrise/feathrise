//! 导出浮窗的输入释放和失败日志回归，不以普通编译代替实窗验收。

use super::resources::ExportOverlayState;
use super::super::{components::*, messages::{CancelExport, RequestExport}, resources::ExportState};
use bevy::{ecs::message::MessageCursor, input_focus::InputFocus, prelude::*, text::EditableText};

fn input_app(working: bool) -> App {
    let mut app = App::new();
    app.insert_resource(ExportState { open: true, destination: "D:/中文工程/output".into(),
        status: "准备导出".into(), failed: None, receipt: None, revision: 1, working })
        .init_resource::<super::super::types::ExportOptions>()
        .init_resource::<InputFocus>().init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<feathrise_editor_core::EditorTextInputGuard>()
        .init_resource::<feathrise_editor_core::EditorHostOverlay>()
        .add_message::<RequestExport>().add_message::<CancelExport>()
        .add_systems(Update, super::systems::handle);
    super::install(&mut app);
    app.world_mut().spawn((ExportDestination, EditableText::new("尚未同步的原值")));
    app
}

#[test]
fn export_button_uses_current_native_input_and_keeps_author_shortcuts_blocked() {
    let mut app = input_app(false);
    app.update();
    let field = app.world_mut().query_filtered::<Entity, With<ExportDestination>>().single(app.world()).unwrap();
    assert_eq!(app.world().get::<EditableText>(field).unwrap().value(), "D:/中文工程/output");
    app.world_mut().get_mut::<EditableText>(field).unwrap().editor.set_text("D:/中文工程/发布 包");
    app.world_mut().spawn((ExportAction::Start, feathrise_editor_ui::EditorButtonClick::triggered()));
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::F12);
    app.update();
    let mut cursor = MessageCursor::<RequestExport>::default();
    let requests: Vec<_> = cursor.read(app.world().resource::<Messages<RequestExport>>()).collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].destination, std::path::PathBuf::from("D:/中文工程/发布 包"));
    assert!(app.world().resource::<feathrise_editor_core::EditorTextInputGuard>().block_shortcuts);
    assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::F12));
    assert!(app.world().resource::<ButtonInput<KeyCode>>().pressed(KeyCode::F12));
}

#[test]
fn cancel_waits_for_the_real_background_busy_gate_before_closing() {
    let mut app = input_app(true);
    let cancel = app.world_mut().spawn((ExportAction::Cancel, feathrise_editor_ui::EditorButtonClick::triggered())).id();
    app.update();
    let mut cursor = MessageCursor::<CancelExport>::default();
    assert_eq!(cursor.read(app.world().resource::<Messages<CancelExport>>()).count(), 1);
    assert!(app.world().resource::<ExportState>().open);
    assert!(app.world().resource::<ExportOverlayState>().close_when_idle);
    app.world_mut().get_mut::<feathrise_editor_ui::EditorButtonClick>(cancel).unwrap().invalidate();
    app.update();
    assert!(app.world().resource::<ExportState>().open);
    // 只模拟后台槽的真实完成回执；不把这项单测当成Cargo取消或实窗验收。
    app.world_mut().resource_mut::<ExportState>().working = false;
    app.update();
    assert!(!app.world().resource::<ExportState>().open);
    assert!(super::captures_input(app.world()));
    app.update();
    assert!(!super::captures_input(app.world()));
}

#[test]
fn busy_export_does_not_accept_a_second_start_or_an_edited_destination() {
    let mut app = input_app(true);
    let button = app.world_mut().spawn((ExportAction::Start, feathrise_editor_ui::EditorButtonClick::triggered())).id();
    app.update();
    let field = app.world_mut().query_filtered::<Entity, With<ExportDestination>>().single(app.world()).unwrap();
    app.world_mut().get_mut::<EditableText>(field).unwrap().editor.set_text("D:/另一个输出");
    app.update();
    let mut cursor = MessageCursor::<RequestExport>::default();
    assert_eq!(cursor.read(app.world().resource::<Messages<RequestExport>>()).count(), 0);
    assert_eq!(app.world().resource::<ExportState>().destination, "D:/中文工程/output");
    let frozen = app.world().resource::<super::super::types::ExportOptions>().clone();
    for action in [ExportAction::Assets(super::super::types::AssetMode::Embedded),
        ExportAction::Profile(feathrise_editor_core::ProjectBuildProfile::Debug),
        ExportAction::Backend(crate::native_play::ProjectBuildBackend::Dx)] {
        *app.world_mut().get_mut::<ExportAction>(button).unwrap() = action;
        app.update();
        assert_eq!(*app.world().resource::<super::super::types::ExportOptions>(), frozen, "构建中不能改写冻结配置");
    }
}

#[test]
fn export_overlay_keeps_one_release_frame_and_picker_ownership() {
    let mut state = ExportOverlayState::default();
    state.capture(true, false);
    assert!(state.captured);
    state.capture(false, false);
    assert!(state.captured, "关闭帧不能把取消输入穿透给场景");
    state.capture(false, false);
    assert!(!state.captured);
    state.capture(false, true);
    assert!(state.captured, "系统目录任务仍在途时保留所有权");
    state.capture(false, false);
    assert!(!state.captured);
}

#[test]
fn directory_error_is_logged_once_without_replacing_build_diagnostics() {
    use crate::project_log::{LogDecoder, LogSource, LogTaskKind};
    let mut app = input_app(false);
    let (_, probe) = crate::project_log::fixture_log_probe("导出目录错误夹具");
    let channel = probe.channel();
    let sink = channel.begin_task(LogTaskKind::Export);
    let mut decoder = LogDecoder::new(Some(sink), LogSource::Stderr);
    decoder.write("原有完整构建诊断\n".as_bytes());
    decoder.finish();
    app.insert_resource(channel);
    let button = app.world_mut().spawn((ExportAction::Browse, feathrise_editor_ui::EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().get_mut::<feathrise_editor_ui::EditorButtonClick>(button).unwrap().invalidate();
    let events = probe.drain();
    let original = events.iter().find(|event| event.text == "原有完整构建诊断").unwrap();
    let error = events.iter().find(|event| event.text.contains("当前窗口尚未准备好")).unwrap();
    assert_eq!(error.target, LogTaskKind::Export);
    assert_eq!(error.task, original.task, "目录错误不能换代隐藏已有构建输出");
    assert!(app.world().resource::<ExportState>().failed.is_some());
    app.update();
    assert!(probe.drain().is_empty(), "错误不能在每帧重复写入");
}

#[test]
fn export_form_localizes_asset_modes_and_preserves_diagnostics() {
    use super::super::types::{AssetMode, ExportOptions};
    use feathrise_editor_ui::localization::EditorLocale;
    let mut app = input_app(false);
    app.insert_resource(EditorLocale::English);
    let help = app.world_mut().spawn((ExportAssetHelp, Text::default())).id();
    for (mode, label) in [(AssetMode::External, "External Assets"), (AssetMode::Embedded, "Embedded Assets"), (AssetMode::Pak, "Incremental PAK")] {
        let button = app.world_mut().spawn((ExportActionLabel(ExportAction::Assets(mode)), Text::default())).id();
        app.world_mut().resource_mut::<ExportOptions>().assets = mode;
        super::systems::present(app.world_mut());
        assert_eq!(app.world().get::<Text>(button).unwrap().as_str(), label);
        let hint = app.world().get::<Text>(help).unwrap().as_str();
        assert_eq!(hint, EditorLocale::English.editor_label(mode.help()));
        assert_ne!(hint, mode.help());
    }
    assert_eq!(EditorLocale::English.editor_notice("导出设置已保存"), "Export settings saved");
    assert_eq!(EditorLocale::English.editor_notice("导出设置保存失败：中文工程/{path}"),
        "Failed to save export settings: 中文工程/{path}");
}

#[test]
fn completion_notice_requires_a_receipt_and_keeps_the_actual_build_directory() {
    use super::super::types::ExportReceipt;
    use feathrise_editor_ui::{colors as c, localization::EditorLocale};
    let mut app = input_app(false);
    let outcome = app.world_mut().spawn((ExportOutcome, Text::new(""), TextColor(c::TEXT_MUTED))).id();
    let directory = app.world_mut().spawn((ExportOutcomeDirectory, Text::new(""), Node::default())).id();
    let open = app.world_mut().spawn(ExportAction::OpenDirectory).id();
    app.world_mut().resource_mut::<ExportState>().status = "构建完成，正在收集运行文件和已保存资产…".into();
    super::systems::present(app.world_mut());
    assert_eq!(app.world().get::<Text>(outcome).unwrap().as_str(), "准备导出");
    assert_eq!(app.world().get::<Node>(directory).unwrap().display, Display::None);
    assert!(app.world().get::<bevy::ui::InteractionDisabled>(open).is_some());

    // 仅核对呈现层对回执的投影，实际成功发布与固定区域位置另由真实窗口验收证明。
    let actual = std::path::PathBuf::from("D:/中文工程/output/中文 工程-1.2.0-build-7");
    app.world_mut().resource_mut::<ExportState>().receipt = Some(ExportReceipt {
        executable: actual.join("game.exe"), directory: actual.clone(), files: 1, bytes: 1, warning: None,
    });
    super::systems::present(app.world_mut());
    assert_eq!(app.world().get::<Text>(outcome).unwrap().as_str(), "导出成功");
    assert_eq!(app.world().get::<TextColor>(outcome).unwrap().0, c::TEXT_GREEN);
    assert_eq!(app.world().get::<Text>(directory).unwrap().as_str(), "中文 工程-1.2.0-build-7");
    assert_eq!(app.world().get::<Node>(directory).unwrap().display, Display::Flex);
    assert!(app.world().get::<bevy::ui::InteractionDisabled>(open).is_none());
    app.world_mut().resource_mut::<ExportState>().destination = "D:/下次输出".into();
    app.insert_resource(EditorLocale::English);
    super::systems::present(app.world_mut());
    assert_eq!(app.world().get::<Text>(outcome).unwrap().as_str(), "Export successful");
    assert_eq!(app.world().get::<Text>(directory).unwrap().as_str(), "中文 工程-1.2.0-build-7");
    assert_eq!(app.world().resource::<ExportState>().receipt.as_ref().unwrap().directory, actual);

    app.insert_resource(EditorLocale::Chinese);
    app.world_mut().resource_mut::<ExportState>().working = true;
    super::systems::present(app.world_mut());
    assert_eq!(app.world().get::<Text>(outcome).unwrap().as_str(), "正在导出…");
    assert_eq!(app.world().get::<Node>(directory).unwrap().display, Display::None);
    assert!(app.world().get::<bevy::ui::InteractionDisabled>(open).is_some());
    {
        let mut state = app.world_mut().resource_mut::<ExportState>();
        state.working = false;
        state.receipt = None;
        state.failed = Some("很长的构建诊断".repeat(100));
    }
    super::systems::present(app.world_mut());
    assert_eq!(app.world().get::<Text>(outcome).unwrap().as_str(), "导出未完成，详情见日志");
    assert!(!app.world().get::<Text>(outcome).unwrap().as_str().contains("很长的构建诊断"));
    {
        let mut state = app.world_mut().resource_mut::<ExportState>();
        state.failed = None;
        state.status = "导出已取消，原输出与作者草稿保留".into();
    }
    super::systems::present(app.world_mut());
    assert_eq!(app.world().get::<Text>(outcome).unwrap().as_str(), "导出已取消");
}

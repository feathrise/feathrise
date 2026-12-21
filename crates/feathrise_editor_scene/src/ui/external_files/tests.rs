//! 验证菜单布局、场景回执以及外部打开的结构化意图，不启动用户应用。

use super::*;

#[derive(Resource, Default)]
pub(crate) struct ExternalRequestProbe(pub Vec<OpenExternalFile>);
pub(crate) fn install_probe(app: &mut App) {
    app.init_resource::<ExternalRequestProbe>().add_systems(Update, collect.after(crate::SceneEditorSystemSet::Input));
}
fn collect(mut requests: MessageReader<OpenExternalFile>, mut probe: ResMut<ExternalRequestProbe>) {
    probe.0.extend(requests.read().cloned()); // GPU验证确认真实菜单意图，避免启动用户正在使用的外部应用。
}

#[test]
fn external_installed_menu_only_includes_cached_editors_without_empty_rows() {
    let empty = ExternalEditors::default();
    assert_eq!(empty.menu_size(true, 2, 144.0), Vec2::new(144.0, 86.0)); // 无IDE仍有两种复制和文件夹。
    assert_eq!(empty.menu_size(true, 5, 168.0), Vec2::new(168.0, 164.0));
    let zed = ExternalEditors::for_tests(&[ExternalEditor::Zed]);
    assert!(zed.visible(ExternalFileAction::Zed(None), true));
    assert!(zed.visible(ExternalFileAction::ZedProject(None), true));
    assert!(!zed.visible(ExternalFileAction::VsCode(None), true));
    assert!(!zed.visible(ExternalFileAction::RustRover(None), true));
    assert!(zed.visible(ExternalFileAction::ZedProject(None), false));
    assert!(!zed.visible(ExternalFileAction::ZedProject(Some((3, 1))), false));
    assert_eq!(zed.menu_size(true, 2, 144.0), Vec2::new(240.0, 138.0));
    assert_eq!(zed.menu_size(false, 2, 144.0), Vec2::new(240.0, 138.0)); // 目录同样有当前项目入口。
    let all = ExternalEditors::for_tests(&ExternalEditor::ALL);
    assert_eq!(all.menu_size(true, 2, 144.0), Vec2::new(240.0, 242.0));
    assert_eq!(all.menu_size(false, 2, 144.0), Vec2::new(240.0, 242.0));
    assert_eq!(all.menu_size(true, 5, 168.0), Vec2::new(240.0, 320.0));
}

#[test]
fn external_reply_is_consumed_once_and_preserves_following_status() {
    let mut app = App::new();
    app.init_resource::<SceneEditorState>();
    install(&mut app);
    app.world_mut().resource_mut::<SceneEditorState>().open = true;
    let mut host = app.world_mut().resource_mut::<ExternalFilesHost>();
    host.installed = Some(ExternalEditor::ALL.map(|editor| editor == ExternalEditor::Zed));
    host.status = Some("仅检测到 Zed".into());
    app.update();
    let host = app.world().resource::<ExternalFilesHost>();
    assert!(host.open && host.status.is_none() && host.installed.is_none());
    assert!(app.world().resource::<ExternalEditors>().installed(ExternalEditor::Zed));
    assert_eq!(app.world().resource::<SceneEditorState>().status, "仅检测到 Zed");
    app.world_mut().resource_mut::<SceneEditorState>().status = "已保存".into();
    app.update();
    assert_eq!(app.world().resource::<SceneEditorState>().status, "已保存");
}

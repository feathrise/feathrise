//! 公共数值拖动、资产预览、资产右键菜单与场景编辑器其他鼠标入口之间的统一所有权仲裁。

#[cfg(test)]
use feathrise_editor_ui::UiInteraction;
use bevy::prelude::*; // 鼠标按钮、资源和Bevy系统条件。
#[cfg(test)]
use feathrise_editor_ui::ActiveNumericInputScrub;
use super::input_ownership::{EditorModals, FileInput, PointerCapture};
use super::asset_preview::AssetPreviewNavigation;
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::workbench::{WorkbenchFloatingPanel, WorkbenchFloatingPanels};

/// 与详情一致，原始鼠标和滚轮读者运行前先认领上一帧实际呈现的浮层区域。
pub(crate) fn track_floating_panel_pointer(
    panels: WorkbenchFloatingPanels,
    host_panels: Query<(), With<WorkbenchFloatingPanel>>,
    mouse: Res<ButtonInput<MouseButton>>,
    files: FileInput,
    studio: Option<Res<super::asset_preview::documents::animation_controller::Studio>>,
    mut guard: ResMut<SceneEditorNumericScrubMouseGuard>,
) {
    guard.floating_panel_hovered = panels.hovered().is_some_and(|entity| host_panels.contains(entity));
    if guard.floating_panel_hovered && mouse.get_just_pressed().next().is_some() {
        guard.advance(true, false, false); // 只为从面板开始的手势延续到松键和静默帧。
    }
    if studio.as_ref().is_some_and(|studio| studio.modal_open()) {
        guard.advance(true, false, false); // PreUpdate 的场景目录键盘入口也不能穿透状态机弹框。
    }
    // 场景目录的Delete早于Update总鼠标门；文件键盘焦点必须在PreUpdate先隔离同一键盘边沿。
    if files.owns_keys() {
        guard.advance(true, false, false);
    }
}

/// 在其余场景编辑器输入系统之前推进公共数值拖动鼠标门。
pub(crate) fn update_scene_editor_numeric_scrub_mouse_guard(
    capture: PointerCapture,
    files: FileInput,
    modals: EditorModals,
    mouse: Res<ButtonInput<MouseButton>>, // 和弦与release边沿必须覆盖左、右、中三枚作者鼠标键。
    mut guard: ResMut<SceneEditorNumericScrubMouseGuard>, // 唯一场景编辑器级鼠标所有权状态。
    preview: Option<Res<AssetPreviewNavigation>>,
    navigation: Option<Res<crate::viewport::navigation::ViewportNavigationState>>,
    editor: Option<Res<SceneEditorState>>,
) {
    let any_button_pressed = [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
        .into_iter()
        .any(|button| mouse.pressed(button)); // 主键松开但第二键仍按住时继续阻塞。
    let any_button_released = [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
        .into_iter()
        .any(|button| mouse.just_released(button)); // 最后一枚键的release帧仍丢弃UI与世界输入。
    guard.advance(
        capture.active() || files.owns_keys() || modals.captures_pointer()
            || editor.as_ref().is_some_and(|editor| editor.unsaved_changes_confirmation_open())
            || preview.as_ref().is_some_and(|state| state.dragging())
            || navigation.as_ref().is_some_and(|state| state.owns_mouse()),
        any_button_pressed,  // 和弦未全部松开时不归还所有权。
        any_button_released, // release边沿消失后的下一帧才允许新动作。
    );
}

/// 仅供没有`Changed`查询或`MessageReader`的世界作者系统使用的轻量运行条件。
pub(crate) fn scene_editor_numeric_scrub_mouse_available(
    guard: Res<SceneEditorNumericScrubMouseGuard>, // 读取本帧已经推进完成的统一门。
    host_page: Option<Res<crate::workbench::WorkbenchHostPageState>>,
) -> bool {
    !guard.blocked() && !host_page.as_ref().is_some_and(|page| page.active || page.menu_open)
    // 开始页只阻断世界作者输入；不占模态鼠标门，原设置入口仍能正常打开。
}

#[cfg(test)]
mod tests {
    use feathrise_scene_content::SceneAssetKind; // 构造一个真实可选择的资产目录行。

    use super::*; // 直接测试资源状态机，不启动窗口或渲染插件。
    use crate::components::SceneEditorAssetRow; // 固定资产行提供Changed<Interaction>回归入口。
    use crate::resources::{EditorAssetCatalog, SceneEditorState}; // 验证阻塞帧不修改目录与编辑会话。
    use crate::types::EditorAssetEntry; // 最小资产记录允许点击系统产生可观察副作用。

    #[test]
    fn timeline_dock_cancel_without_release_keeps_mouse_until_quiet_frame() {
        let mut app = App::new();
        app.init_resource::<ActiveNumericInputScrub>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<feathrise_editor_ui::animation_timeline::TimelineDockPointer>()
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard);
        app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, true, false);
        app.world_mut().resource_mut::<feathrise_editor_ui::animation_timeline::TimelineDockPointer>().owned_this_frame = true;
        app.update(); // 捕获取消但窗口没有上报松键时，总门仍须保护这一帧。
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.world_mut().resource_mut::<feathrise_editor_ui::animation_timeline::TimelineDockPointer>().owned_this_frame = false;
        app.update();
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    }

    #[test]
    fn scene_timeline_pan_cancel_without_release_is_owned_until_next_idle_frame() {
        use bevy::{ui::RelativeCursorPosition, window::PrimaryWindow};
        use feathrise_editor_ui::animation_timeline::{TimelineDockInputPlugin, TimelineDockPointer,
            TimelineLane, TimelineViewInput, TimelineViewInputSet, TimelineViewRoot};

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, TimelineDockInputPlugin))
            .init_resource::<ActiveNumericInputScrub>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard.after(TimelineViewInputSet::Input));
        app.world_mut().spawn((Window { focused: true, ..default() }, PrimaryWindow));
        let root = app.world_mut().spawn(TimelineViewRoot).id();
        let mut view = TimelineViewInput::default();
        view.identity = 1;
        view.available = true;
        view.can_start = true;
        view.duration = 2.0;
        let target = app.world_mut().spawn((view, ChildOf(root), InheritedVisibility::VISIBLE,
            ComputedNode { size: Vec2::new(500.0, 48.0), inverse_scale_factor: 1.0, ..default() },
            RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) })).id();
        app.world_mut().spawn((TimelineLane, ChildOf(root), InheritedVisibility::VISIBLE,
            ComputedNode { size: Vec2::new(350.0, 24.0), inverse_scale_factor: 1.0, ..default() },
            RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) }));

        // 通过公共系统启动场景视区平移，不安装 GLB 动画状态资源。
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        assert!(app.world().resource::<TimelineDockPointer>().owned_this_frame);
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset_all();
        app.world_mut().get_mut::<TimelineViewInput>(target).unwrap().available = false;
        app.update(); // 片段失效且窗口未报告松键，正常总门运行后仍必须阻止同帧穿透。
        assert!(app.world().resource::<TimelineDockPointer>().owned_this_frame);
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.update(); // 下一静默帧才归还。
        assert!(!app.world().resource::<TimelineDockPointer>().owned_this_frame);
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    }

    #[test]
    fn host_overlay_uses_the_existing_mouse_release_boundary() {
        let mut app = App::new();
        app.init_resource::<ActiveNumericInputScrub>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .insert_resource(feathrise_editor_core::EditorHostOverlay { active: true })
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.world_mut().resource_mut::<feathrise_editor_core::EditorHostOverlay>().active = false;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
        app.update();
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    }

    #[test]
    fn floating_panel_only_owns_hover_and_the_captured_mouse_release() {
        use crate::workbench::WorkbenchFloatingPanel;
        use bevy::ui::RelativeCursorPosition;

        let mut app = App::new();
        app.init_resource::<ActiveNumericInputScrub>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .add_systems(PreUpdate, track_floating_panel_pointer)
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard);
        let panel = app.world_mut().spawn((WorkbenchFloatingPanel, GlobalZIndex(426),
            ComputedNode { size: Vec2::splat(120.), ..default() }, InheritedVisibility::VISIBLE)).id();
        let blocked = |app: &App| app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked();

        app.update();
        assert!(!blocked(&app));
        app.world_mut().get_mut::<RelativeCursorPosition>(panel).unwrap().cursor_over = true;
        app.update();
        assert!(blocked(&app), "浮窗内滚轮不得落到场景");

        app.world_mut().get_mut::<RelativeCursorPosition>(panel).unwrap().cursor_over = false;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        assert!(!blocked(&app), "离开浮窗同帧开始的外部点击应正常受理");

        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().reset_all();
        app.world_mut().get_mut::<RelativeCursorPosition>(panel).unwrap().cursor_over = true;
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
        app.update();
        app.world_mut().get_mut::<RelativeCursorPosition>(panel).unwrap().cursor_over = false;
        app.update();
        assert!(blocked(&app), "拖选越出面板仍保持鼠标所有权");
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
        app.update();
        assert!(blocked(&app), "释放帧不得落到场景");
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
        app.update();
        assert!(!blocked(&app), "静默帧后恢复浮窗外的场景输入");
    }

    #[test]
    fn file_keyboard_focus_blocks_key_edges_without_holding_external_mouse_idle() {
        let mut app = App::new();
        app.init_resource::<ActiveNumericInputScrub>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<crate::ui::file_manager::FileManagerState>()
            .add_systems(PreUpdate, track_floating_panel_pointer)
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard);
        app.world_mut().resource_mut::<crate::ui::file_manager::FileManagerState>().focused = Some(1);
        app.update();
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(), "文件焦点空闲时不能阻断窗口外滚轮");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Delete);
        app.update();
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(), "文件Delete不能同时删除场景对象");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().release(KeyCode::Delete);
        app.update();
        assert!(app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
        app.update();
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked());
    }

    #[test]
    fn scrub_mouse_ownership_releases_only_after_the_chord_and_release_frame_clear() {
        let mut guard = SceneEditorNumericScrubMouseGuard::default(); // 初始普通作者输入可用。

        guard.advance(true, true, false); // 左键或右键数值拖动开始并持有主键。
        assert!(guard.blocked()); // 拖动开始的同帧必须立即锁住其他鼠标入口。

        guard.advance(false, true, true); // 主拖动键松开，但和弦中的第二枚键仍按住。
        assert!(guard.blocked()); // Active实体消失也不能让第二枚键补触发按钮或世界编辑。

        guard.advance(false, false, true); // 最后一枚鼠标键在本帧松开。
        assert!(guard.blocked()); // 最终release边沿所在帧仍由数值拖动拥有，不能同帧穿透。

        guard.advance(false, false, false); // 下一帧确认三键均未按下且没有release边沿。
        assert!(!guard.blocked()); // 只有完整静默帧才把鼠标归还给场景编辑器。
    }

    #[test]
    fn ordinary_mouse_buttons_do_not_activate_the_guard_without_a_numeric_scrub() {
        let mut guard = SceneEditorNumericScrubMouseGuard::default(); // 初始没有公共数值拖动事务。
        guard.advance(false, true, false); // 普通视口或按钮按键不应自行取得数值拖动所有权。
        assert!(!guard.blocked()); // 非数值操作继续按原有场景编辑器路径执行。
    }

    #[test]
    fn idle_mesh_edit_keeps_camera_navigation_available_without_unlocking_object_inputs() {
        let mut app = App::new();
        app.init_resource::<ActiveNumericInputScrub>()
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<crate::authoring::mesh_edit::MeshEditState>()
            .add_systems(Update, update_scene_editor_numeric_scrub_mouse_guard);
        app.world_mut().resource_mut::<crate::authoring::mesh_edit::MeshEditState>().activate_for_test();
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Middle);
        app.update();
        assert!(!app.world().resource::<SceneEditorNumericScrubMouseGuard>().blocked(), "空闲编辑允许作者环绕观察；普通对象入口另由active门阻止");
    }

    #[test]
    fn blocked_asset_row_press_is_consumed_instead_of_replayed_after_unlock() {
        let mut app = App::new(); // 最小ECS应用足够验证Changed tick推进，不加载窗口或渲染。
        let mut catalog = EditorAssetCatalog::default(); // 目录初始停留在assets根。
        catalog.entries.push(EditorAssetEntry {
            asset_path: "gltf/blocked.glb".to_owned(), // 若点击泄漏会被写入selected_asset。
            display_name: "阻塞测试模型".to_owned(),   // UI名称不参与业务判定。
            is_directory: false,                       // 文件点击走选择分支而非目录切换。
            kind: SceneAssetKind::Scene,                 // 合法场景资产会产生明确可观察副作用。
            metadata: Default::default(),
        });
        app.insert_resource(catalog) // 提供资产点击系统的目录数据。
            .init_resource::<SceneEditorState>() // 提供选中资产和状态文本。
            .init_resource::<SceneEditorNumericScrubMouseGuard>() // 提供统一所有权状态。
            .add_systems(Update, crate::asset_catalog::handle_asset_row_clicks); // 真实输入系统必须每帧运行。
        app.world_mut()
            .resource_mut::<SceneEditorNumericScrubMouseGuard>()
            .advance(true, true, false); // 数值拖动先取得鼠标所有权。
        app.world_mut().spawn((
            feathrise_editor_ui::EditorButtonClick::triggered(), UiInteraction::Pressed, // 明确的完成点击仍须被数值门消费。
            SceneEditorAssetRow {
                slot: 0,              // 固定行池第一个物理槽位。
                entry_index: Some(0), // 指向唯一合法测试资产。
            },
        ));

        app.update(); // 输入系统运行并推进Changed tick，但guard要求立即丢弃按下。
        assert!(
            app.world()
                .resource::<SceneEditorState>()
                .selected_asset
                .is_none()
        ); // 阻塞帧没有选择资产。

        app.world_mut()
            .resource_mut::<SceneEditorNumericScrubMouseGuard>()
            .advance(false, false, true); // 最终release帧仍保持所有权。
        app.update(); // 没有新的Interaction变化，仍不可产生动作。
        app.world_mut()
            .resource_mut::<SceneEditorNumericScrubMouseGuard>()
            .advance(false, false, false); // 下一静默帧才解除所有权。
        app.update(); // 若曾用run_if暂停系统，旧Changed按下会在此处错误重放。

        assert!(
            app.world()
                .resource::<SceneEditorState>()
                .selected_asset
                .is_none()
        ); // 已丢弃的按下不会在解锁后补执行。
    }
}

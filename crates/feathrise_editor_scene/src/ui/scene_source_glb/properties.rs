//! 外部 GLB 网格节点的四组独立属性，读取和提交都冻结当前源节点身份。

use crate::ui::scene_context_menu::SceneObjectAccess;
use super::{
    SourceGlbRequest,
    file_node::{FileContext, FileEdit},
    pose::{AdoptNodeSnapshot, Control as PoseControl, Inspector, SourcePublication, source_publication},
    spaces::{EditFrame, Frames, Space},
};
use crate::{
    SceneEditorSystemSet,
    authoring::{
        EditorAuthoringSession,
        source_glbs::SourceMeshProperties,
    },
    resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        context_help::section_header, gltf_browser::EditorGltfBrowserState,
        placement_transform::{self, PlacementTransformField as Field, numeric_field_style,
            property_column}, scene::FONT_PATH,
        scene_context_menu::SceneObjectTarget, theme,
    },
};
use bevy::{prelude::*, text::FontSourceTemplate, ui::InteractionDisabled};
use feathrise_editor_scene_model::source_glbs::inspector::{
    GeometrySummary, Height, InspectorStage, Lod, Mode, NumericSlot, Property, PropertyView,
    ReadStatus, ValueField,
};
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitted, NumericInputDisabled,
    NumericScrubFieldOptions, NumericValue, metrics,
};
use feathrise_scene_content::MeshLodPolicy;

pub(super) fn install(app: &mut App) {
    app.init_resource::<PropertyView>()
    .add_systems(
        Update,
        (setup, sample.in_set(InspectorStage::Properties))
            .chain()
            .after(AdoptNodeSnapshot)
            .in_set(SceneEditorSystemSet::Presentation),
    )
    .add_systems(
        Update,
        input
            .after(
                crate::ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
            )
            .in_set(SceneEditorSystemSet::Input),
    );
}

fn transform_field(property: Property) -> Field {
    match property {
        Property::HeightOffset => Field::TranslationY,
        Property::LodScreenError => Field::LodScreenError,
        Property::LodHysteresis => Field::LodHysteresis,
        Property::LodSafeNear => Field::LodSafeNear,
        Property::LodCollisionError => Field::LodCollisionError,
    }
}

fn value_field(property: Property) -> ValueField {
    ValueField { property, decimals: transform_field(property).decimals() }
}

fn mode_row(modes: impl IntoIterator<Item = Mode>) -> impl Scene {
    let buttons = modes.into_iter().map(mode_button).collect::<Vec<_>>();
    bsn! { Node { width: percent(100), flex_wrap: FlexWrap::Wrap, column_gap: px(3), row_gap: px(3), flex_shrink: 0.0 }
    Children [{buttons}] }
}

fn mode_button(mode: Mode) -> impl Scene {
    property_button(mode.label(), mode)
}

pub(super) fn property_button(label: &'static str, marker: impl Component + Clone + Unpin) -> impl Scene {
    // 子网格的四列 LOD 在窄窗可折行，按钮保留四字标签及公共边距。
    (placement_transform::property_button(label, marker, metrics::FONT_CONTROL * 4.0 + 10.0), bsn! { InteractionDisabled })
}

fn numeric_slot(field: Property) -> impl Scene {
    bsn! { ~{NumericSlot(value_field(field))}
    Node { display: Display::None, width: percent(100), min_width: px(0), height: px(24), flex_shrink: 0.0 } }
}

pub(super) fn geometry() -> impl Scene {
    bsn! { ~{property_column()} Children [
        @section_header("几何", "当前源网格的顶点、三角面和局部尺寸。应用变换后会更新几何数据。")--
        GeometrySummary::default() Text("暂无几何数据")
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_CONTROL) }
            TextColor(theme::TEXT_VALUE) TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
    ] }
}

pub(super) fn read_status() -> impl Scene {
    bsn! { ReadStatus Text("")
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(metrics::FONT_HINT) }
        TextColor(theme::TEXT_MUTED) TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
        Node { display: Display::None, width: percent(100), min_width: px(0) }
    }
}

pub(super) fn panel() -> impl Scene {
    let height_modes = Height::ALL.map(Mode::Height);
    let collision_modes = [
        Mode::Collision(None),
        Mode::Collision(Some(true)),
        Mode::Collision(Some(false)),
    ];
    let display_lod_modes = Lod::ALL.map(Mode::DisplayLod);
    let collision_lod_modes = Lod::ALL.map(Mode::CollisionLod);
    bsn! { ~{property_column()}
        Children [
            @section_header("高度与落点", "继承该 GLB 摆放的高度设置。跟随地形可以调整本节点的离地偏移，零米贴地。固定高度保留源节点姿态。")--
            @mode_row(height_modes)--
            @numeric_slot(Property::HeightOffset)--
            @crate::ui::asset_preview::source_collision_lod(bsn! { ~{property_column()}
                Children [
                    @section_header("碰撞", "可只为当前节点启用或关闭碰撞。该设置与碰撞 LOD 分开保存。")--
                    @mode_row(collision_modes)--
                    @section_header("显示 LOD", "继承摆放沿用所属 GLB 实例的策略。继承全局直接使用全局设置，自定义精度仍受全局开关约束。")--
                    @mode_row(display_lod_modes)--
                    @numeric_slot(Property::LodScreenError)--
                    @numeric_slot(Property::LodHysteresis)--
                    @section_header("碰撞 LOD", "继承摆放沿用所属 GLB 实例的策略。保持原始只关闭碰撞简化，碰撞开关单独控制。")--
                    @mode_row(collision_lod_modes)--
                    @numeric_slot(Property::LodSafeNear)--
                    @numeric_slot(Property::LodCollisionError)
                ]
            })
        ]
    }
}

fn setup(
    mut commands: Commands,
    slots: Query<(Entity, &NumericSlot), Added<NumericSlot>>,
    assets: Res<AssetServer>,
    settings: Res<feathrise_editor_core::EditorSettings>,
) {
    if slots.is_empty() {
        return;
    }
    let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
    for (slot, marker) in &slots {
        let field = transform_field(marker.0.property);
        let options = NumericScrubFieldOptions::new(
            if marker.0.property == Property::HeightOffset { "离地偏移" } else { field.label() },
            field.unit(),
            NumericValue::F32(0.0),
            field.spec(None, false),
            field.scrub_config(&settings, None, false),
        ).with_style(numeric_field_style(false));
        placement_transform::TransformInputs::Source.mount(&mut commands, slot, marker.0, font.clone(), options, false);
    }
}

fn sample(
    editor: Res<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    session: Res<EditorAuthoringSession>,
    state: Res<Inspector>,
    mut view: ResMut<PropertyView>,
) {
    let properties = state.mesh_properties;
    let enabled = properties.is_some()
        && !session.source_glb_busy
        && state.editable_target(&browser, &editor, &session).is_some();
    let notice = if state.file.is_some() || state.joint.is_some() || properties.is_some() {
        state.space_notice
    } else {
        state.read_error.as_deref().unwrap_or("正在读取源网格属性…")
    };
    view.mesh_properties = properties;
    view.enabled = enabled;
    view.selection_changed = state.selection_changed;
    view.geometry = state.geometry;
    if view.notice != notice {
        notice.clone_into(&mut view.notice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{gltf_browser::EditorGltfMeshSelection, scene_context_menu::SceneObjectKey};
    use feathrise_editor_scene_model::source_glbs::SourceMeshHeight;
    use feathrise_editor_ui::{
        ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitSource, NumericInputSetValue, NumericInputValue,
    };
    use feathrise_scene_content::MeshLodMode;

    #[test]
    fn mesh_property_modes_preserve_other_overrides_and_custom_precision() {
        let mut properties = SourceMeshProperties::default();
        let mut inspector = Inspector::default();
        inspector.mesh_properties = Some(properties);
        assert!(!inspector.has_collision_lod_overrides());
        let follow = Mode::Height(Height::FollowTerrain);
        let display_custom = Mode::DisplayLod(Lod::Custom);
        let collision_custom = Mode::CollisionLod(Lod::Custom);
        for mode in [
            follow,
            Mode::Collision(Some(false)),
            display_custom,
            collision_custom,
        ] {
            mode.apply(&mut properties);
        }
        let offset = value_field(Property::HeightOffset);
        let display_error = value_field(Property::LodScreenError);
        let collision_error = value_field(Property::LodCollisionError);
        *offset.slot(&mut properties).unwrap() = 0.625;
        *display_error.slot(&mut properties).unwrap() = 3.5;
        *collision_error.slot(&mut properties).unwrap() = 0.0002;
        for mode in [follow, display_custom, collision_custom] {
            mode.apply(&mut properties);
        }
        assert_eq!(offset.value(properties), Some(0.625));
        assert_eq!(display_error.value(properties), Some(3.5));
        assert_eq!(collision_error.value(properties), Some(0.0002));

        Mode::Height(Height::Inherit).apply(&mut properties);
        Mode::DisplayLod(Lod::Global).apply(&mut properties);
        assert_eq!(properties.height, None);
        assert_eq!(properties.collision, Some(false));
        assert_eq!(properties.display_lod, Some(MeshLodMode::Inherit));
        assert_eq!(collision_error.value(properties), Some(0.0002));
        Mode::DisplayLod(Lod::Placement).apply(&mut properties);
        assert_eq!(properties.display_lod, None);
        assert_eq!(collision_error.value(properties), Some(0.0002));
        inspector.mesh_properties = Some(properties);
        assert!(inspector.has_collision_lod_overrides(), "折叠时仍需标明碰撞和 LOD 的非继承配置");
    }

    #[test]
    fn source_mesh_legacy_snap_is_zero_offset_follow_until_height_is_edited() {
        let legacy = serde_json::json!({"mode":"snap_to_ground"});
        let mut properties: SourceMeshProperties =
            serde_json::from_value(serde_json::json!({"height":legacy})).unwrap();
        let follow = Mode::Height(Height::FollowTerrain);
        let offset = value_field(Property::HeightOffset);
        assert_eq!(
            Height::ALL.map(|height| Mode::Height(height).label()),
            ["继承", "跟随地形", "固定高度"]
        );
        assert!(follow.selected(properties));
        assert_eq!(offset.value(properties), Some(0.0));
        follow.apply(&mut properties);
        Mode::Collision(Some(true)).apply(&mut properties);
        assert_eq!(serde_json::to_value(properties).unwrap()["height"], legacy);

        *offset.slot(&mut properties).unwrap() = 1.25;
        let saved = serde_json::to_value(properties).unwrap();
        assert_eq!(
            saved["height"],
            serde_json::json!({"mode":"follow_terrain","offset":1.25})
        );
        let mut reopened = serde_json::from_value(saved).unwrap();
        assert!(follow.selected(reopened));
        assert_eq!(offset.value(reopened), Some(1.25));
        Mode::Height(Height::FixedHeight).apply(&mut reopened);
        assert_eq!(reopened.height, Some(SourceMeshHeight::FixedHeight));
        assert_eq!(offset.value(reopened), None);
    }

    #[test]
    fn source_node_numeric_blur_and_mode_release_share_one_frozen_request() {
        for (fast_click, switch_node, reload, switch_space) in [
            (false, false, false, false), (true, false, false, false),
            (false, true, false, false), (false, false, true, false), (false, false, false, true),
        ] {
            let (mut app, _, _) = crate::viewport::placement_move::interaction_tests::app();
            app.add_message::<NumericInputCommitted>()
                .add_message::<NumericInputSetValue>()
                .add_message::<SourceGlbRequest>();
            let world = app.world_mut();
            let session = world.resource::<EditorAuthoringSession>();
            let draft = session.draft.as_ref().unwrap();
            let path = draft.placements.placements[0].asset_path.clone();
            let mesh = EditorGltfMeshSelection {
                placement_id: draft.placements.placements[0].id.clone(),
                node_path: vec!["测试网格".into()],
                mesh_name: "mesh".into(),
                mesh_index: Some(0),
                node_index: Some(7),
                valid: true,
                empty_source_folder: false,
            };
            let target = SceneObjectTarget {
                scene_id: draft.scene_id.clone(),
                revision: session.revision,
                key: SceneObjectKey::Placement {
                    index: 0,
                    id: mesh.placement_id.clone(),
                    mesh: Some(mesh.clone()),
                },
                name: mesh.node_path[0].clone(),
                hidden: false,
                locked: false,
                copyable: false,
            };
            let mut browser = world.resource_mut::<EditorGltfBrowserState>();
            browser.selection = Some(mesh);
            browser.set_test_source_revision(path.clone(), 1);
            let mut properties = SourceMeshProperties::default();
            Mode::DisplayLod(Lod::Custom).apply(&mut properties);
            let snapshot = |world: &World, hash| Inspector::test_snapshot(
                target.clone(), Transform::IDENTITY, properties, hash,
                world.resource::<EditorGltfBrowserState>(), world.resource::<EditorAuthoringSession>(),
            );
            world.insert_resource(snapshot(world, "最初源版本"));
            let run_input = world.register_system(input);
            let offset = world.spawn(PoseControl(Field::TranslationY)).id();
            let display_error = world.spawn((value_field(Property::LodScreenError), NumericInputValue(NumericValue::F32(1.5)))).id();
            let collision_button = world
                .spawn((Mode::Collision(Some(false)), EditorButtonClick::default()))
                .id();

            for (entity, value) in [(offset, 1.5), (display_error, 2.75)] {
                world.write_message(NumericInputCommitted {
                    entity,
                    value: NumericValue::F32(value),
                    outcome: NumericInputCommitOutcome::Accepted,
                    source: NumericInputCommitSource::Text,
                    changed: true,
                    edited: true,
                });
            }
            world
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Left);
            if !fast_click {
                world.run_system(run_input).unwrap();
                assert!(
                    world.resource::<Messages<SourceGlbRequest>>().is_empty(),
                    "按下时只冻结失焦提交"
                );
            }
            if switch_node {
                world
                    .resource_mut::<EditorGltfBrowserState>()
                    .selection
                    .as_mut()
                    .unwrap()
                    .node_index = Some(8);
            }
            if reload {
                world.resource_mut::<EditorGltfBrowserState>().set_test_source_revision(path, 2);
                assert!(world.resource::<Inspector>().selected_pose(
                    world.resource::<EditorGltfBrowserState>(), world.resource::<SceneEditorState>(),
                    world.resource::<EditorAuthoringSession>(),
                ).is_none(), "同节点重载当帧已经不能使用旧数值");
                world.init_resource::<PropertyView>();
                let sample_view = world.register_system(sample);
                let run_sync = world.register_system(feathrise_editor_source_glb::sync_properties);
                let mut loading = Inspector::default();
                loading.selection_changed = true;
                world.insert_resource(loading);
                world.resource_mut::<ActiveNumericInput>().entity = Some(display_error);
                world.run_system(sample_view).unwrap();
                world.run_system(run_sync).unwrap();
                let reset = world.resource_mut::<Messages<NumericInputSetValue>>().drain().next().unwrap();
                assert_eq!(reset.entity, display_error);
                assert_eq!(reset.value, NumericValue::F32(1.5));
                assert!(reset.cancel_edit, "新快照还没读到值也应取消旧文本");
                world.insert_resource(snapshot(world, "重载后版本"));
                world.resource_mut::<ActiveNumericInputScrub>().entity = Some(display_error);
                world.run_system(sample_view).unwrap();
                world.run_system(run_sync).unwrap();
                assert!(world.get::<NumericInputDisabled>(display_error).is_some(), "旧鼠标捕获结束前不得启用同一控件");
            }
            world
                .resource_mut::<ButtonInput<MouseButton>>()
                .release(MouseButton::Left);
            if switch_space {
                let revision = world.resource::<EditorAuthoringSession>().revision;
                world.spawn((Space::World, EditorButtonClick::triggered()));
                world.run_system(run_input).unwrap();
                assert_eq!(world.resource::<Inspector>().space, Space::World);
                assert_eq!(world.resource::<EditorAuthoringSession>().revision, revision);
                assert!(world.resource::<Messages<SourceGlbRequest>>().is_empty(), "切换坐标不提交旧档失焦值");
                continue;
            }
            world
                .entity_mut(collision_button)
                .insert(EditorButtonClick::triggered());
            world.run_system(run_input).unwrap();
            if reload {
                assert!(world.resource::<Messages<SourceGlbRequest>>().is_empty(), "换代前的失焦和按钮释放均不得落到新版本");
                // 公开旧 SDK 可能仍在禁用根松手时发出 Accepted，编辑器必须独立拒绝该消息。
                world.resource_mut::<ActiveNumericInputScrub>().entity = None;
                world.write_message(NumericInputCommitted { entity: display_error, value: NumericValue::F32(9.0),
                    outcome: NumericInputCommitOutcome::Accepted, source: NumericInputCommitSource::Scrub, changed: true, edited: true });
                world.run_system(run_input).unwrap();
                assert!(world.resource::<Messages<SourceGlbRequest>>().is_empty());
                continue;
            }
            let mut messages = world.resource_mut::<Messages<SourceGlbRequest>>();
            assert_eq!(messages.len(), 1);
            let Some(SourceGlbRequest::NodeEdit {
                target: actual,
                expected_hash,
                pose: Some(pose),
                properties: Some(properties),
            }) = messages.drain().next()
            else {
                panic!("局部姿态和覆盖应在一笔请求交给源文件")
            };
            assert!(actual == target, "换选不能改派已确认的数值");
            assert_eq!(expected_hash, "最初源版本");
            assert_eq!(pose.translation.y, 1.5);
            assert_eq!(
                value_field(Property::LodScreenError).value(properties),
                Some(2.75)
            );
            assert_eq!(properties.collision, (!switch_node).then_some(false));
        }
    }
}

struct PendingNodeInput {
    target: SceneObjectTarget,
    publication: SourcePublication,
    expected_hash: String,
    pose: Option<(Transform, EditFrame, Mat4)>,
    properties: Option<SourceMeshProperties>,
}

/// 坐标换算、合法值检查和多轴确认只有一条路径。文件没有场景高度或 LOD 输入。
fn apply_fields(
    commits: &mut MessageReader<NumericInputCommitted>,
    pose_fields: &Query<&PoseControl, Without<NumericInputDisabled>>,
    fields: &Query<&ValueField, Without<NumericInputDisabled>>,
    frame: Option<EditFrame>,
    pose: &mut Transform,
    mut properties: Option<&mut SourceMeshProperties>,
    status: &mut String,
) {
    for event in commits.read() {
        if !event.edited || event.outcome != NumericInputCommitOutcome::Accepted { continue; }
        let Some(value) = event.value.as_f32().filter(|value| value.is_finite()) else { continue; };
        if let Ok(field) = pose_fields.get(event.entity) {
            if let Some(frame) = frame && let Err(error) = frame.apply(*field, pose, value) {
                *status = error;
            }
        } else if let Ok(field) = fields.get(event.entity)
            && let Some(slot) = properties.as_deref_mut().and_then(|properties| field.slot(properties))
        {
            *slot = value;
        }
    }
}

fn input(
    mut editor: ResMut<SceneEditorState>,
    browser: Res<EditorGltfBrowserState>,
    session: Res<EditorAuthoringSession>,
    mut state: ResMut<Inspector>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    mouse: Res<ButtonInput<MouseButton>>,
    buttons: Query<
        (&Mode, &EditorButtonClick),
        (Changed<EditorButtonClick>, Without<InteractionDisabled>),
    >,
    spaces: Query<(&Space, &EditorButtonClick), (Changed<EditorButtonClick>, Without<InteractionDisabled>)>,
    frames: Frames,
    // 兼容仍可能在禁用根上发出旧松手提交的 SDK。
    fields: Query<&ValueField, Without<NumericInputDisabled>>,
    pose_fields: Query<&PoseControl, Without<NumericInputDisabled>>,
    mut pending: Local<Option<PendingNodeInput>>,
    mut commits: MessageReader<NumericInputCommitted>,
    mut requests: MessageWriter<SourceGlbRequest>,
    mut file: FileContext,
) {
    if !guard.blocked()
        && let Some((space, _)) = spaces.iter().find(|(space, click)| click.is_clicked() && **space != state.space)
    {
        // 释放坐标按钮时先丢掉因失焦产生的旧坐标提交，浏览坐标不进入源文件历史。
        state.space = *space;
        *pending = None;
        commits.clear();
        return;
    }
    if let Some(model) = state.file.as_ref() {
        *pending = None;
        let mut pose = model.pose;
        apply_fields(&mut commits, &pose_fields, &fields, state.frame, &mut pose, None, &mut editor.status);
        if pose != model.pose && !session.source_glb_busy && state.display_frame(&frames) == state.frame {
            file.submit(model, &mut editor, &session, FileEdit::Transform(pose));
        }
        return;
    }
    let clicked = (!guard.blocked())
        .then(|| {
            buttons
                .iter()
                .find_map(|(mode, click)| click.is_clicked().then_some(*mode))
        })
        .flatten();
    if !session.source_glb_busy
        && (!commits.is_empty() || clicked.is_some())
        && let Some((target, before_pose, hash)) = state.selected_pose(&browser, &editor, &session)
        && let Some(publication) = source_publication(target, &browser, &session)
        && let Some(before_properties) = state.mesh_properties
        && pending
            .as_ref()
            .is_none_or(|pending| &pending.target == target && pending.expected_hash == hash && pending.publication == publication)
    {
        let parent = state.parent_in_glb;
        let frame = frames.get(state.space, target, parent).filter(|frame| Some(*frame) == state.frame);
        let mut pose = pending
            .as_ref()
            .and_then(|pending| pending.pose.filter(|(_, basis, _)| Some(*basis) == frame))
            .map(|(pose, _, _)| pose)
            .unwrap_or(before_pose);
        let mut properties = pending
            .as_ref()
            .and_then(|pending| pending.properties)
            .unwrap_or(before_properties);
        apply_fields(&mut commits, &pose_fields, &fields, frame, &mut pose, Some(&mut properties), &mut editor.status);
        if let Some(mode) = clicked {
            mode.apply(&mut properties);
        }
        let policy = MeshLodPolicy {
            display: properties.display_lod.unwrap_or_default(),
            collision: properties.collision_lod.unwrap_or_default(),
        };
        let pose = frame.filter(|_| pose != before_pose).map(|frame| (pose, frame, parent));
        let properties =
            (properties != before_properties && policy.validate().is_ok()).then_some(properties);
        *pending = (pose.is_some() || properties.is_some()).then(|| PendingNodeInput {
            target: target.clone(),
            publication,
            expected_hash: hash.to_owned(),
            pose,
            properties,
        });
    } else {
        commits.clear();
    }
    // 外部点击按下时数字框先失焦，松手后按钮才通过原捕获门。等该松手，
    // 使同节点的数值和模式只冻结一次，也保留切换选择前已确认的数值身份。
    if !mouse.pressed(MouseButton::Left)
        && let Some(PendingNodeInput {
            target,
            publication,
            expected_hash,
            pose,
            properties,
        }) = pending.take()
        && !session.source_glb_busy
        && target.current(&editor, &session)
        && source_publication(&target, &browser, &session) == Some(publication)
    {
        // 松手时仍需同一引用及矩阵。父级移动或实例换代后不能采用旧基准的数值。
        let pose = pose.and_then(|(pose, frame, parent)| {
            (state.space == frame.space && frames.get(frame.space, &target, parent) == Some(frame)).then_some(pose)
        });
        if pose.is_some() || properties.is_some() {
            requests.write(SourceGlbRequest::NodeEdit { target, expected_hash, pose, properties });
        }
    }
}

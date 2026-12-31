//! 同一播放头驱动场景中的已插帧对象。预览会在切页时按原根身份还原临时变换。

use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene::{SceneMotionMaterialOverrides, ScenePlacementInstance};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget, ScenePlacementRecord};
use crate::{
    authoring::{EditorAuthoringSession, placement_pose::placement_rotation, scene_motion::{SceneMotionCollider, SceneMotionTrack}},
    components::SceneEditorCamera, resources::SceneEditorState,
    ui::placement_instances::{PlacementInstanceIndex, PlacementRoots},
    viewport::SelectedPlacementViewportState,
};
use super::{Context, SceneAnimationFramePose, Target, Workbench};

#[derive(Clone, Copy)]
pub(in crate::ui) struct PreviewPose {
    pub(super) entity: Entity,
    parent: Option<Entity>,
    source: Transform,
    applied: Transform,
    material: Option<Entity>,
}

/// 动画与演出共用摆放的实时活动门。恢复仍只归还原父节点上由本次试播写过的分量。
#[derive(SystemParam)]
pub(in crate::ui) struct Roots<'w, 's> {
    pub(in crate::ui) placements: PlacementRoots<'w, 's>,
    published: Query<'w, 's, &'static crate::ui::mesh_projection::instance_scan::PublishedMeshGroup>,
    groups: Query<'w, 's, (&'static ChildOf, &'static crate::ui::mesh_projection::NodeSurfaceGroup,
        &'static Transform), Without<ScenePlacementInstance>>,
    pub(in crate::ui) poses: Query<'w, 's, (
        &'static mut Transform, Option<&'static ChildOf>, Option<&'static InheritedVisibility>,
    ), (With<ScenePlacementInstance>, Without<SceneEditorCamera>)>,
}

impl Roots<'_, '_> {
    fn material_root(&self, root: Entity) -> Option<Entity> {
        // 多图元作者预览只可接管已经整组发布的可视节点。正式根和单图元直接持有目录。
        let Ok(group) = self.published.get(root) else { return Some(root); };
        let (parent, owner, pose) = self.groups.get(group.0).ok()?;
        (owner.node == root && parent.parent() == root && *pose == Transform::IDENTITY).then_some(group.0)
    }
}

impl PreviewPose {
    pub(in crate::ui) fn absolute(
        entity: Entity, mut transform: Mut<Transform>, parent: Option<&ChildOf>, applied: Transform,
    ) -> Self {
        let source = *transform;
        transform.set_if_neq(applied);
        Self { entity, parent: parent.map(ChildOf::parent), source, applied, material: None }
    }

    pub(in crate::ui) fn restore(self, roots: &mut Roots, materials: &mut SceneMotionMaterialOverrides) {
        if let Some(group) = self.material { materials.apply(group, default()); }
        if let Ok((mut transform, parent, _)) = roots.poses.get_mut(self.entity)
            && parent.map(ChildOf::parent) == self.parent
        {
            // 各分量独立归还，保留协作热更新或作者系统已经接管的值。
            if transform.translation == self.applied.translation {
                transform.translation = self.source.translation;
            }
            if transform.rotation == self.applied.rotation {
                transform.rotation = self.source.rotation;
            }
            if transform.scale == self.applied.scale {
                transform.scale = self.source.scale;
            }
        }
    }
}

// 公开旧 SDK 只给 GLB 子网格定义碰撞。新 SDK 的固有方法还识别完整 GLB 实例。
#[allow(dead_code)]
trait LegacyGltfCollision {
    fn has_gltf_collision(&self) -> bool;
}

impl LegacyGltfCollision for ScenePlacementAssetTarget {
    fn has_gltf_collision(&self) -> bool { self.has_primitive_collision() }
}

/// 保留原有网格碰撞的参与意图。需要承托的普通立方体用实际尺寸，其余资产复用作者世界包围盒。
pub(super) fn initial_collision(
    record: &ScenePlacementRecord, scene: &SceneId, bounds: &SelectedPlacementViewportState,
) -> Option<Option<SceneMotionCollider>> {
    let collision = match record.asset_target {
        ScenePlacementAssetTarget::Cuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableCuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableMesh { collision, .. } => collision,
        _ => record.asset_target.has_gltf_collision(),
    };
    if !collision { return Some(None); }
    let (center, half_extents) = if let ScenePlacementAssetTarget::Cuboid { size_mm, .. } = record.asset_target {
        let size = Vec3::from_array(size_mm.map(|size| size as f32 / 1_000.0));
        (Vec3::ZERO, size * Vec3::from_array(record.scale).abs() * 0.5)
    } else {
        let (world_center, size) = bounds.whole_instance_bounds(scene, &record.id)?;
        let inverse = placement_rotation(record).inverse();
        let half = size * 0.5;
        let extent = (inverse * Vec3::X).abs() * half.x
            + (inverse * Vec3::Y).abs() * half.y + (inverse * Vec3::Z).abs() * half.z;
        (inverse * (world_center - Vec3::from_array(record.translation)), extent.max(Vec3::splat(0.001)))
    };
    Some(Some(SceneMotionCollider { center: center.to_array(), half_extents: half_extents.to_array() }))
}

pub(in crate::ui) fn sample(track: Option<&SceneMotionTrack>, seconds: f64, record: &ScenePlacementRecord) -> SceneAnimationFramePose {
    let base = SceneAnimationFramePose::base(record);
    let Some(track) = track else { return base; };
    let (translation, rotation_degrees, scale) = track.sample(seconds, base.translation, base.rotation_degrees, base.scale);
    SceneAnimationFramePose {
        translation, rotation_degrees, scale,
        material: if super::supports_material(record) { track.material.sample(seconds) } else { default() },
        ..base
    }
}

pub(in crate::ui) fn root_for(
    record: &ScenePlacementRecord, scene: &SceneId, session: &EditorAuthoringSession,
    index: &PlacementInstanceIndex, roots: &Roots,
) -> Option<Entity> {
    session.placement_previews.get(&record.id).copied().into_iter()
        .chain(index.roots_for(scene, &record.id).iter().copied()).find(|&entity| {
            roots.placements.is_active(entity, scene, &record.id)
                && roots.poses.get(entity).is_ok_and(|(_, _, inherited)| inherited.is_none_or(|visible| visible.get()))
        })
}

/// 场景动画工作台和演出试播共用摆放姿态与材质的写入。原父节点保持不变。
pub(in crate::ui) fn publish_animation(
    record: &ScenePlacementRecord, pose: SceneAnimationFramePose, root: Entity,
    previous: Option<PreviewPose>, roots: &mut Roots, materials: &mut SceneMotionMaterialOverrides,
) -> Option<PreviewPose> {
    let (mut transform, parent, _) = roots.poses.get_mut(root).ok()?;
    let parent = parent.map(ChildOf::parent);
    let mut source = *transform;
    if let Some(previous) = previous.filter(|pose| pose.parent == parent) {
        if source.translation == previous.applied.translation { source.translation = previous.source.translation; }
        if source.rotation == previous.applied.rotation { source.rotation = previous.source.rotation; }
        if source.scale == previous.applied.scale { source.scale = previous.source.scale; }
    }
    let base = SceneAnimationFramePose::base(record);
    // 正式根和作者预览根可以有各自的父变换。只叠加相对作者记录的变化，保留现有层级来源。
    let applied = Transform {
        translation: source.translation + (Vec3::from_array(pose.translation) - Vec3::from_array(base.translation)),
        rotation: (source.rotation * placement_rotation(record).inverse() * pose.rotation()).normalize(),
        scale: source.scale * (Vec3::from_array(pose.scale) / Vec3::from_array(base.scale)),
    };
    if !applied.translation.is_finite() || !applied.rotation.is_finite() || !applied.scale.is_finite() {
        return None;
    }
    if transform.translation != applied.translation { transform.translation = applied.translation; }
    if transform.rotation != applied.rotation { transform.rotation = applied.rotation; }
    if transform.scale != applied.scale { transform.scale = applied.scale; }
    let material = roots.material_root(root).filter(|_| !pose.material.is_empty());
    if let Some(old) = previous.and_then(|value| value.material).filter(|old| Some(*old) != material) {
        materials.apply(old, default());
    }
    if let Some(group) = material { materials.apply(group, pose.material); }
    Some(PreviewPose { entity: root, parent, source, applied, material })
}

fn publish(
    record: &ScenePlacementRecord, scene: &SceneId, pose: SceneAnimationFramePose,
    session: &EditorAuthoringSession, index: &PlacementInstanceIndex, roots: &mut Roots,
    state: &mut Workbench, materials: &mut SceneMotionMaterialOverrides,
) -> Option<PreviewPose> {
    let root = root_for(record, scene, session, index, roots)?;
    let previous = state.previews.get(&root).copied();
    let applied = publish_animation(record, pose, root, previous, roots, materials)?;
    state.previews.remove(&root);
    state.current_previews.insert(root, applied);
    Some(applied)
}

pub(super) fn apply(
    context: Context, editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    mut workbench: ResMut<Workbench>, time: Res<Time<Real>>, index: Res<PlacementInstanceIndex>,
    mut roots: Roots, mut materials: SceneMotionMaterialOverrides,
) {
    if context.mesh_edit.active() || context.mesh_edit.pending_scene_entry().is_some() {
        // 建模使用动画前的场景姿态；已保存的片段和未插帧草稿保留在原工作台。
        workbench.playing = false;
        workbench.sampled = None;
    }
    let scene = context.scene(&editor, &session).filter(|scene| workbench.scene.as_ref() == Some(*scene));
    let Some((scene, motion)) = scene.and_then(|scene| Some((scene, &session.draft.as_ref()?.motion)))
        .filter(|(_, motion)| workbench.clip_id.as_deref() == motion.active_clip_id())
    else {
        // 其他工作页只隐藏场景，暂停采样并归还临时变换；回到同一场景与片段时继续原工作台。
        // 关窗、场景切换、草稿替换或活动片段变化则必须清理旧身份，不能恢复过期状态。
        let resumable = editor.open && !editor.close_requested && !editor.scene_transition_in_progress
            && editor.pending_scene_transition.is_none()
            && workbench.scene.as_ref().zip(session.draft.as_ref()).is_some_and(|(scene, draft)| {
                editor.selected_scene_id.as_ref() == Some(scene) && draft.scene_id == *scene
                    && workbench.clip_id.as_deref() == draft.motion.active_clip_id()
            });
        if !resumable { workbench.close(); }
        for (_, pose) in workbench.previews.drain() { pose.restore(&mut roots, &mut materials); }
        workbench.pose = None;
        return;
    };
    let selected = context.record(&editor, &session).map(|(_, record)| record);
    let motion_ready = workbench.clip_id.is_some(); // 空片段也可先摆姿势，首键才生成通道。
    if !context.moving.owns_mouse() {
        workbench.target_for_selection(scene, selected.map(|record| Target::new(scene, record)), context.browser.selection.as_ref());
    }

    if motion_ready && workbench.playing {
        // 离屏编辑器暂停玩法时钟，作者播放沿用角色时间线的真实帧钟。
        let delta = time.delta_secs_f64().min(0.1) * f64::from(workbench.clock.speed);
        let timing = motion.timing();
        let mode = workbench.preview_mode.unwrap_or(timing.playback);
        let (position, ended) = mode.advance(&mut workbench.elapsed, delta, timing.duration_seconds);
        workbench.seconds = position;
        if ended { workbench.playing = false; }
    }
    let result = selected.filter(|_| motion_ready).map(|record| {
        let mut pose = sample(motion.get(&record.id), workbench.seconds, record);
        if pose.base_material.is_empty() && super::supports_material(record)
            && let Some(group) = root_for(record, scene, &session, &index, &roots)
                .and_then(|root| roots.material_root(root))
        {
            pose.base_material = materials.base(group);
        }
        pose
    });
    workbench.sampled = result;
    let selected_id = selected.map(|record| record.id.as_str());
    for track in motion.tracks() {
        if track.is_empty() || selected_id == Some(track.placement_id.as_str()) { continue; }
        let Some(record) = context.placement(&session, &track.placement_id) else { continue; };
        let pose = sample(Some(track), workbench.seconds, record);
        publish(record, scene, pose, &session, &index, &mut roots, &mut workbench, &mut materials);
    }
    workbench.pose = selected.and_then(|record| {
        let pose = context.moving.animation_pose(scene, &record.id).or_else(|| workbench.pose_for(record, scene))?;
        publish(record, scene, pose, &session, &index, &mut roots, &mut workbench, &mut materials)
    });
    for (_, pose) in workbench.previews.drain() { pose.restore(&mut roots, &mut materials); }
    let state = &mut *workbench;
    std::mem::swap(&mut state.previews, &mut state.current_previews);
}

#[cfg(test)]
mod tests {
    use feathrise_editor_scene_glb::motion::SceneMotionGlb;
    use super::*;
    use std::{path::Path, time::Duration};
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_editor_animation_model::assembly::{ClipFrameField, SceneClipCommand, SceneTimelineHost};
    use feathrise_editor_ui::animation_timeline::panel::{Action, Command, Host, PanelInput, PanelState};
    use feathrise_editor_core::PresetWorkspaceTab;
    use feathrise_editor_core::PresetWorkspaceState;
    use crate::{
        authoring::{scene_motion::SceneMotionDocument, test_heightfield_draft},
        ui::{gltf_browser::EditorGltfBrowserState},
        viewport::{multi_select::PlacementSelectionSet, placement_move::PlacementMoveState},
    };

    fn fixture() -> (App, Entity, SceneId, String) {
        const PATH: &str = "scenes/TEST/scene.glb";
        let mut draft = test_heightfield_draft(vec![0; 121].into());
        let record = crate::viewport::placement_move::interaction_tests::record();
        draft.placements.placements.push(record.clone());
        let bytes = feathrise_scene_glb::write_scene_placements_glb(&draft.placements, PATH, None).unwrap();
        draft.motion = SceneMotionDocument::from_glb(Path::new(PATH), bytes, &draft.placements).unwrap();
        draft.motion.create("动作").unwrap();
        let scene = draft.scene_id.clone();
        let clip = draft.motion.active_clip_id().unwrap().to_owned();
        let mut browser = EditorGltfBrowserState::default();
        browser.select_indexed_test_placement(&record.id, 0, 0);
        let mut workbench = Workbench::default();
        workbench.open(&scene, Some(&clip), true);
        workbench.target(Some(Target::new(&scene, &record)));
        workbench.seconds = 1.0;
        workbench.elapsed = 1.0;
        workbench.draft.position = Some([7.0, 8.0, 9.0]);
        std::sync::Arc::make_mut(&mut workbench.keys).insert(record.id.clone(), feathrise_editor_animation_model::types::KeySelection::single(0, 0.5));
        workbench.select_track(super::super::Channel::Scale, false);

        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, selected_scene_id: Some(scene.clone()), ..default() })
            .insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() })
            .insert_resource(browser)
            .insert_resource(workbench)
            .init_resource::<PresetWorkspaceState>()
            .init_resource::<crate::authoring::mesh_edit::MeshEditState>()
            .init_resource::<PlacementSelectionSet>()
            .init_resource::<PlacementMoveState>()
            .init_resource::<PlacementInstanceIndex>()
            .init_resource::<crate::workbench::WorkbenchHostPageState>()
            .init_resource::<Time<Real>>();
        let root = app.world_mut().spawn((
            ScenePlacementInstance::new(&scene, &record), Transform::IDENTITY, InheritedVisibility::VISIBLE,
        )).id();
        app.world_mut().resource_mut::<EditorAuthoringSession>().placement_previews.insert(record.id, root);
        app.world_mut().resource_mut::<Time<Real>>().advance_by(Duration::from_millis(100));
        app.world_mut().run_system_once(apply).unwrap();
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::new(2.0, 4.0, 4.0));
        (app, root, scene, clip)
    }

    #[test]
    fn direct_mesh_preview_only_overrides_keyed_or_edited_channels() {
        use feathrise_scene_content::{SceneMotionKey, SceneMotionMaterialSample};
        let (mut app, _, scene, _) = fixture();
        let mut record = crate::viewport::placement_move::interaction_tests::record();
        record.asset_target = ScenePlacementAssetTarget::Mesh {
            mesh: 5, materials: [Some(0), Some(1)].repeat(3).into(), collision: true,
        };
        let mut track = SceneMotionTrack {
            placement_id: record.id.clone(), duration_seconds: 2.0, playback: default(), position: vec![],
            rotation: vec![], scale: vec![], curves: default(), material: default(), supports_material: true, collider: None,
        };
        let mut workbench = app.world_mut().resource_mut::<Workbench>();
        let base = SceneMotionMaterialSample { color: Some([0.2, 0.3, 0.4]), roughness: Some(0.7) };
        let mut pose = sample(Some(&track), 1.0, &record);
        pose.base_material = base;
        workbench.sampled = Some(pose);
        let shown = workbench.pose_for(&record, &scene).unwrap();
        assert_eq!(shown.color(), base.color);
        assert!(shown.material.is_empty(), "首图元的显示值不能直接覆盖其他图元");
        track.material.roughness.push(SceneMotionKey { time: 1.0, value: [0.1, 0.0, 0.0] });
        let mut pose = sample(Some(&track), 1.0, &record);
        pose.base_material = base;
        workbench.sampled = Some(pose);
        let shown = workbench.pose_for(&record, &scene).unwrap();
        assert_eq!(shown.roughness(), Some(0.1));
        assert_eq!(shown.material.color, None);
        assert!(workbench.set_material_color(&scene, &record.id, [0.2, 0.6, 0.4]));
        assert_eq!(workbench.pose_for(&record, &scene).unwrap().material.color, Some([0.2, 0.6, 0.4]));
        record.asset_target = ScenePlacementAssetTarget::Scene0;
        assert!(sample(Some(&track), 1.0, &record).material.is_empty());
    }

    #[test]
    fn scene_motion_rejects_retired_outer_batch_before_visibility_propagates() {
        use feathrise_scene::{SubsceneActive, SubsceneInstance};
        use feathrise_scene_core::residency::SceneInstanceOwner;
        let (mut app, root, scene, _) = fixture();
        let world = app.world_mut();
        let batch = world.spawn_empty().id();
        let owner = world.spawn(SubsceneInstance {
            path: feathrise_scene_content::SceneInstancePath::root(scene.clone()),
            source_scene_id: scene, generation: 1, batch,
        }).id();
        world.entity_mut(root).insert(SceneInstanceOwner(owner));
        // 内层门和上一帧的可见性均为真。外层未采用时归还旧姿态，正式采用后才重新写入。
        world.run_system_once(apply).unwrap();
        assert_eq!(world.get::<Transform>(root).unwrap().translation, Vec3::ZERO);
        world.entity_mut(batch).insert(SubsceneActive);
        world.run_system_once(apply).unwrap();
        assert_eq!(world.get::<Transform>(root).unwrap().translation, Vec3::new(2.0, 4.0, 4.0));
        world.entity_mut(batch).remove::<SubsceneActive>();
        world.run_system_once(apply).unwrap();
        assert_eq!(world.get::<Transform>(root).unwrap().translation, Vec3::ZERO);
        assert!(world.resource::<Workbench>().previews.is_empty());
    }

    #[test]
    fn selecting_a_mesh_child_preserves_the_same_placements_unkeyed_pose() {
        use crate::ui::gltf_browser::EditorGltfMeshSelection;

        let (mut app, root, scene, _) = fixture();
        app.world_mut().resource_mut::<EditorGltfBrowserState>().selection = Some(EditorGltfMeshSelection {
            placement_id: "move-test".into(), node_path: vec!["Body".into()], mesh_name: "Body".into(),
            mesh_index: Some(0), node_index: Some(1), valid: true,
            empty_source_folder: false,
        });
        app.world_mut().run_system_once(apply).unwrap();
        let workbench = app.world().resource::<Workbench>();
        assert!(workbench.owns(&scene, "move-test") && workbench.sampled.is_none());
        assert_eq!(workbench.draft.position, Some([7.0, 8.0, 9.0]));
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::ZERO);

        app.world_mut().resource_mut::<EditorGltfBrowserState>().selection = None;
        app.world_mut().run_system_once(apply).unwrap();
        let workbench = app.world().resource::<Workbench>();
        assert!(workbench.can_pose(&scene, "move-test"));
        assert_eq!(workbench.draft.position, Some([7.0, 8.0, 9.0]));
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::new(2.0, 4.0, 4.0));
    }

    #[test]
    fn pending_modeling_restores_scene_pose_before_the_mesh_is_ready() {
        use crate::{authoring::{mesh_edit::SceneNativeEntry, source_glbs::SourceGlbTarget},
            ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};

        let (mut app, root, scene, _) = fixture();
        let session = app.world().resource::<EditorAuthoringSession>();
        let entry = SceneNativeEntry {
            object: SceneObjectTarget { scene_id: scene, revision: session.revision,
                key: SceneObjectKey::Placement { index: 0, id: "move-test".into(), mesh: None },
                name: "模型".into(), hidden: false, locked: false, copyable: true },
            source: SourceGlbTarget { path: "model.glb".into(), node: None, world: Mat4::IDENTITY },
            edits: session.draft.as_ref().unwrap().source_glb_edits.clone(), hash: "source".into(),
            root, node: 0, entity: root, world: Mat4::IDENTITY,
        };
        app.world_mut().resource_mut::<Workbench>().playing = true;
        app.world_mut().resource_mut::<crate::authoring::mesh_edit::MeshEditState>()
            .wait_for_scene_entry_for_test(entry);
        app.world_mut().run_system_once(apply).unwrap();

        let workbench = app.world().resource::<Workbench>();
        assert!(!workbench.playing && workbench.previews.is_empty());
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::ZERO);
        assert_eq!(workbench.draft.position, Some([7.0, 8.0, 9.0]));
    }

    #[test]
    fn active_modeling_stops_scene_playback_restores_roots_and_keeps_animation_draft() {
        let (mut app, root, scene, clip) = fixture();
        app.world_mut().resource_mut::<Workbench>().playing = true;
        app.world_mut().resource_mut::<crate::authoring::mesh_edit::MeshEditState>().activate_for_test();
        app.world_mut().run_system_once(apply).unwrap();

        let workbench = app.world().resource::<Workbench>();
        assert!(!workbench.playing && workbench.sampled.is_none());
        assert_eq!((workbench.seconds, workbench.elapsed), (1.0, 1.0));
        assert_eq!(workbench.scene.as_ref(), Some(&scene));
        assert_eq!(workbench.clip_id.as_deref(), Some(clip.as_str()));
        assert_eq!(workbench.draft.position, Some([7.0, 8.0, 9.0]));
        assert!(workbench.keys.get("move-test").is_some_and(|keys| keys.contains(0, 0.5)));
        assert!(!workbench.can_pose(&scene, "move-test"));
        assert!(workbench.previews.is_empty() && workbench.pose.is_none());
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::ZERO);

        // 退出建模后可继续编辑原草稿，但播放不会自动重新开始。
        *app.world_mut().resource_mut::<crate::authoring::mesh_edit::MeshEditState>() = default();
        app.world_mut().run_system_once(apply).unwrap();
        let workbench = app.world().resource::<Workbench>();
        assert!(!workbench.playing && workbench.can_pose(&scene, "move-test"));
        assert_eq!(workbench.draft.position, Some([7.0, 8.0, 9.0]));
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::new(2.0, 4.0, 4.0));
    }

    fn input_fixture() -> (App, u64) {
        use bevy::clipboard::Clipboard;
        use crate::{authoring::AuthoringRetirement, resources::SceneEditorNumericScrubMouseGuard,
            ui::scene_context_menu::SceneContextMenuState, viewport::SelectedPlacementViewportState};

        let (mut app, _, scene, clip) = fixture();
        app.add_plugins(feathrise_editor_scene_motion::SceneMotionPlugin)
            .add_message::<super::super::OpenSceneAnimation>()
            .add_message::<PanelInput>().init_resource::<AuthoringRetirement>()
            .init_resource::<SceneContextMenuState>().init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<SelectedPlacementViewportState>()
            .init_resource::<Clipboard>();
        let session = app.world().resource::<EditorAuthoringSession>();
        let source = session.draft.as_ref().unwrap().motion.source.clone();
        let revision = session.revision;
        let identity = app.world_mut().resource_mut::<super::super::tree::SceneTimeline>()
            .bind(Some((source, scene, clip, revision))).unwrap();
        (app, identity)
    }

    fn clip_command(app: &mut App, command: SceneClipCommand) {
        app.world_mut().run_system_once(super::super::controls::project).unwrap();
        app.world_mut().resource_mut::<SceneTimelineHost>().command = Some(command);
        app.world_mut().run_system_once(super::super::input::input).unwrap();
    }

    fn panel_fixture() -> App {
        let (mut app, id) = input_fixture();
        let mut animation = feathrise_editor_animation_model::resources::AnimationEditorState::default();
        animation.auto_key = false;
        app.insert_resource(animation);
        app.insert_resource(SceneTimelineHost { open: true, editable: true, identity: Some(id), ..default() });
        app.world_mut().spawn((Host::Animation, PanelState { identity: Some(id), ..default() }));
        app
    }

    #[test]
    fn opening_the_same_clip_again_returns_to_preview_at_the_current_frame() {
        let (mut app, _, scene, clip) = fixture();
        let mut state = app.world_mut().resource_mut::<Workbench>();
        state.draft = Default::default();
        state.open(&scene, Some(&clip), false);
        assert!(!state.editing && !state.can_pose(&scene, "move-test"));
        assert_eq!(state.seconds, 1.);
        state.open(&scene, Some(&clip), true);
        assert!(state.editing);
        assert_eq!(state.seconds, 1.);
    }

    #[test]
    fn read_only_panel_keeps_preview_but_rejects_pose_and_duration_writes() {
        use SceneClipCommand::*;
        let mut app = panel_fixture();
        clip_command(&mut app, ToggleEditing);
        assert!(app.world().resource::<Workbench>().editing); // 待插帧时先明确处理姿势。
        clip_command(&mut app, ResetPose);
        clip_command(&mut app, ToggleEditing);
        clip_command(&mut app, ToggleAutoKey);
        clip_command(&mut app, SetKeyFrame(2.0));
        clip_command(&mut app, Frame(ClipFrameField::EndFrame, 150.0));
        clip_command(&mut app, Frame(ClipFrameField::Frame, 15.0));
        let state = app.world().resource::<Workbench>();
        assert!(!state.editing && state.draft.is_empty());
        assert!(!app.world().resource::<feathrise_editor_animation_model::resources::AnimationEditorState>().auto_key);
        assert_eq!(state.seconds, 0.5);
        assert!(app.world().resource::<EditorAuthoringSession>().undo.is_empty());
        clip_command(&mut app, ToggleEditing);
        assert!(app.world().resource::<Workbench>().editing);
        assert_eq!(app.world().resource::<Workbench>().seconds, 0.5);
    }

    #[test]
    fn changing_channel_before_focus_loss_cannot_write_the_new_channel() {
        let mut app = panel_fixture();
        clip_command(&mut app, SceneClipCommand::ResetPose);
        app.world_mut().run_system_once(super::super::controls::project).unwrap();
        app.world_mut().resource_mut::<Workbench>().select_track(super::super::Channel::Rotation, false);
        app.world_mut().resource_mut::<SceneTimelineHost>().command = Some(SceneClipCommand::SetMaterial(1, 0.8));
        app.world_mut().run_system_once(super::super::input::input).unwrap();
        assert!(app.world().resource::<Workbench>().draft.is_empty());
    }

    #[test]
    fn property_edits_and_auto_key_share_one_pose_transaction() {
        use SceneClipCommand::*;
        bevy::tasks::AsyncComputeTaskPool::get_or_init(Default::default);
        let mut app = panel_fixture();
        clip_command(&mut app, ResetPose);
        let scene = app.world().resource::<Workbench>().scene.clone().unwrap();
        assert!(app.world().resource::<SceneTimelineHost>().view.key_values.is_empty());
        assert!(app.world_mut().resource_mut::<Workbench>().set_scale(&scene, "move-test", [1.1, 1.2, 2.5]));
        app.world_mut().run_system_once(super::super::input::input).unwrap();
        assert_eq!(app.world().resource::<Workbench>().draft.scale, Some([1.1, 1.2, 2.5]));
        clip_command(&mut app, ToggleAutoKey);
        assert!(!app.world().resource::<Workbench>().editing_keys());
        app.world_mut().resource_mut::<Workbench>().select_track(super::super::Channel::Rotation, true);
        assert!(app.world_mut().resource_mut::<Workbench>().set_rotation(&scene, "move-test", [0., 42., 0.]));
        app.world_mut().run_system_once(super::super::input::input).unwrap();
        let start = std::time::Instant::now();
        while app.world().resource::<Workbench>().editing_keys() {
            assert!(start.elapsed() < Duration::from_secs(10));
            app.world_mut().run_system_once(super::super::keys::finish).unwrap();
            std::thread::yield_now();
        }
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!(session.undo.len(), 1);
        let track = session.draft.as_ref().unwrap().motion.get("move-test").unwrap();
        assert_eq!(track.rotation[0].value[1], 42.0);
        assert_eq!(track.scale[0].value, [1.1, 1.2, 2.5]);
        assert!(track.position.is_empty());
        assert!(app.world().resource::<Workbench>().draft.is_empty());
    }

    #[test]
    fn active_modeling_blocks_real_scene_timeline_play_input() {
        for modeling in [false, true] {
            let (mut app, identity) = input_fixture();
            if modeling {
                app.world_mut().resource_mut::<crate::authoring::mesh_edit::MeshEditState>().activate_for_test();
            }
            let mut panel = PanelState { identity: Some(identity), duration: 2.0, ..default() };
            panel.animation_controls(false, |_| false);
            app.world_mut().spawn((Host::Animation, panel));
            app.world_mut().write_message(PanelInput { host: Host::Animation, identity, command: Command::Action(Action::Play) });
            app.world_mut().run_system_once(feathrise_editor_ui::animation_timeline::panel::collect_animation_commands).unwrap();
            app.world_mut().run_system_once(super::super::input::input).unwrap();
            assert_eq!(app.world().resource::<Workbench>().playing, !modeling);
            if modeling { assert_eq!(app.world().resource::<Workbench>().draft.position, Some([7.0, 8.0, 9.0])); }
        }
    }

    #[test]
    fn switching_work_pages_restores_roots_and_resumes_the_scene_workbench() {
        let (mut app, root, scene, clip) = fixture();
        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
        app.world_mut().run_system_once(apply).unwrap();
        let workbench = app.world().resource::<Workbench>();
        assert_eq!(workbench.scene.as_ref(), Some(&scene));
        assert_eq!(workbench.clip_id.as_deref(), Some(clip.as_str()));
        assert!(workbench.target.as_ref().is_some_and(|target| target.matches(&scene, "move-test")));
        assert_eq!(workbench.seconds, 1.0);
        assert_eq!(workbench.elapsed, 1.0);
        assert_eq!(workbench.draft.position, Some([7.0, 8.0, 9.0]));
        assert!(workbench.keys.get("move-test").is_some_and(|keys| keys.contains(0, 0.5)));
        assert!(workbench.keying_tracks.rows.iter().eq([super::super::Channel::Scale.index()]));
        assert!(workbench.previews.is_empty() && workbench.pose.is_none());
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::ZERO);

        app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
        app.world_mut().run_system_once(apply).unwrap();
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::new(2.0, 4.0, 4.0));
        assert_eq!(app.world().resource::<Workbench>().draft.position, Some([7.0, 8.0, 9.0]));

        // 工作页隐藏期间真实时钟仍前进，但场景片段只在重新可见后继续播放。
        let mut state = app.world_mut().resource_mut::<Workbench>();
        state.playing = true;
        state.clock.speed = 2.0;
        state.clock.fps = 60;
        app.world_mut().resource_mut::<crate::workbench::WorkbenchHostPageState>().active = true;
        app.world_mut().run_system_once(apply).unwrap();
        assert_eq!(app.world().resource::<Workbench>().elapsed, 1.0);
        assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::ZERO);
        app.world_mut().resource_mut::<crate::workbench::WorkbenchHostPageState>().active = false;
        app.world_mut().run_system_once(apply).unwrap();
        let workbench = app.world().resource::<Workbench>();
        assert!(workbench.playing && (workbench.seconds - 1.2).abs() < 0.0001);
        assert_eq!((workbench.clock.fps, workbench.clock.speed), (60, 2.0));
        assert!(workbench.keys.get("move-test").is_some_and(|keys| keys.contains(0, 0.5)));
    }

    #[test]
    fn invalid_scene_or_clip_identity_closes_hidden_workbench_and_restores_roots() {
        for case in 0..9 {
            let (mut app, root, _, _) = fixture();
            app.world_mut().resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::AssetPreview;
            let other = SceneId("OTHER".into());
            match case {
                0 => app.world_mut().resource_mut::<SceneEditorState>().open = false,
                1 => app.world_mut().resource_mut::<SceneEditorState>().close_requested = true,
                2 => app.world_mut().resource_mut::<SceneEditorState>().scene_transition_in_progress = true,
                3 => app.world_mut().resource_mut::<SceneEditorState>().pending_scene_transition = Some(other),
                4 => app.world_mut().resource_mut::<SceneEditorState>().selected_scene_id = Some(other),
                5 => app.world_mut().resource_mut::<EditorAuthoringSession>().draft = None,
                6 => app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().scene_id = other,
                7 => { app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().motion.create("其他动作").unwrap(); }
                _ => app.world_mut().resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().motion = SceneMotionDocument::default(),
            }
            app.world_mut().run_system_once(apply).unwrap();
            let workbench = app.world().resource::<Workbench>();
            assert!(workbench.scene.is_none() && workbench.clip_id.is_none() && workbench.target.is_none(), "失效情况 {case}");
            assert_eq!(workbench.seconds, 0.0, "失效情况 {case}");
            assert!(workbench.keys.is_empty() && workbench.draft.position.is_none());
            assert!(workbench.previews.is_empty() && workbench.pose.is_none());
            assert_eq!(app.world().get::<Transform>(root).unwrap().translation, Vec3::ZERO, "失效情况 {case}");
        }
    }
}

//! 通过实际树行、页签悬停、图元面板及文档队列验证跨文件材质拖放。

use super::*;
use crate::{
    data::{ContentItem, MaterialSlot, tests::TemporaryDirectory},
    editor_tests::{app_context, run_until_idle},
};
use bevy::gltf::gltf::binary::Glb;
use feathrise_editor_animation_model::{assembly::MaterialSlotsButton, host::AnimationHost, request::GlbContentDropTarget};
use feathrise_editor_core::{PresetWorkspaceTab, workspace_tabs};
use serde_json::{Value, json};
use std::fs;

pub(super) const TARGET: &str = "客栈.glb";
pub(super) const SOURCE: &str = "资源库.glb";
pub(super) const ROOF: MaterialSlot = MaterialSlot { node: 0, primitive: 4 };

pub(super) fn open(app: &mut App, file: &str) {
    let world = app.world_mut();
    let id = {
        let mut workspace = world.resource_mut::<AssetPreviewWorkspace>();
        let media = &mut *workspace;
        workspace_tabs::open(&mut media.expanded, &mut media.parked, &mut media.next_tab, file, &mut default());
        media.central_active = true;
        media.expanded.as_ref().unwrap().id
    };
    world.resource_mut::<AnimationHost>().selected_asset = Some(file.into());
    let mut preview = world.resource_mut::<AssetPreviewState>();
    preview.selected_tab = Some(id);
    preview.selected_path = Some(file.into());
    run_until_idle(app);
    app.update(); // 受检重载完成后由面板按当前会话恢复目标。
}

pub(super) fn click(app: &mut App, button: Button) {
    let world = app.world_mut();
    let entity = if button == Button::Slots {
        let mut clicks = world.query_filtered::<&mut EditorButtonClick, With<MaterialSlotsButton>>();
        *clicks.single_mut(world).unwrap() = EditorButtonClick::triggered();
        None
    } else {
        Some(world.spawn((button, EditorButtonClick::triggered())).id())
    };
    run_until_idle(app);
    if let Some(entity) = entity { app.world_mut().despawn(entity); }
    app.update();
}

fn slots_display(app: &mut App) -> Display {
    let world = app.world_mut();
    world.query_filtered::<&Node, With<MaterialSlotsButton>>().single(world).unwrap().display
}

pub(super) fn slot_fixture(library: Value) -> (TemporaryDirectory, App) {
    setup(library, |_, _| {})
}

/// 两个节点共用带 UV 的网格。第二页只有两个槽，确保落点取绝对图元号。
pub(super) fn setup(
    mut library: Value,
    prepare_target: impl FnOnce(&mut Value, &mut Glb<'_>),
) -> (TemporaryDirectory, App) {
    let temp = TemporaryDirectory::new();
    let root = temp.0.canonicalize().unwrap();
    let mut probe = Glb::from_slice(include_bytes!("../../../../../tests/fixtures/scene/probe.glb")).unwrap();
    let mut file: Value = serde_json::from_slice(&probe.json).unwrap();
    let primitive = file["meshes"][0]["primitives"][0].clone();
    file["meshes"][0]["primitives"] = json!(vec![primitive; 5]);
    file["nodes"] = json!([{"mesh":0,"name":"客栈"},{"mesh":0,"name":"分店"}]);
    file["scenes"][0]["nodes"] = json!([0,1]);
    file["textures"] = json!([{"source":0,"name":"墙面"},{"source":0,"name":"屋顶","sampler":0}]);
    prepare_target(&mut file, &mut probe);
    fs::write(root.join("albedo.png"), include_bytes!("../../../../../tests/fixtures/scene/albedo.png")).unwrap();
    probe.json = serde_json::to_vec(&file).unwrap().into();
    fs::write(root.join(TARGET), probe.to_vec().unwrap()).unwrap();
    // 来源没有场景、几何或二进制块，保留外链图像供公共资源复制流程读取。
    for key in ["asset", "textures", "samplers", "images"] {
        library[key] = file[key].take();
    }
    probe.json = serde_json::to_vec(&library).unwrap().into();
    probe.bin = None;
    fs::write(root.join(SOURCE), probe.to_vec().unwrap()).unwrap();

    let (mut app, _, _) = app_context();
    {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.asset_root = root.clone();
        host.project_identity = Some(AnimationProjectIdentity { asset_root: root.clone(), context: Some(3) });
        host.tab = PresetWorkspaceTab::Scene;
        host.selected_asset = None;
    }
    app.insert_resource(AnimationEditorState::default())
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<State>()
        .init_resource::<GlbTreeSelection>()
        .init_resource::<GarmentClipboard>()
        .init_resource::<GlbObjectMenu>()
        .add_message::<GlbObjectCommand>()
        .add_systems(Update, (input.in_set(SceneEditorSystemSet::Input), crate::drive::drive, sync).chain());
    drag::install(&mut app);
    // 场景属性第一次打开源文件前没有文档会话，入口仍需可见。初始隐藏，确保由 sync 实际显示。
    app.world_mut().resource_mut::<AssetPreviewState>().selected_path = None;
    app.world_mut().spawn((
        MaterialSlotsButton, Button::Slots, Node { display: Display::None, ..default() },
        BackgroundColor::default(), EditorButtonClick::default(),
    ));
    app.update();
    assert!(app.world().resource::<AnimationEditorState>().sessions.is_empty());
    assert_eq!(slots_display(&mut app), Display::Flex);
    app.world_mut().resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
    open(&mut app, TARGET);
    app.world_mut().resource_mut::<GlbTreeSelection>().select(
        root.join(TARGET), Some(ContentItem { kind: ContentKind::Node, id: ROOF.node }), false, false, false,
    );
    for button in [Button::Slots, Button::SlotsNext, Button::Slot(1)] {
        click(&mut app, button);
    }
    (temp, app)
}

pub(super) fn point(app: &mut App, target: impl Bundle) -> Entity {
    app.world_mut().spawn((
        target, RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) },
        ComputedNode { size: Vec2::new(90., 24.), ..default() }, InheritedVisibility::VISIBLE,
    )).id()
}

fn press_selection(app: &mut App, item: ContentItem) -> &Copied {
    let path = app.world().resource::<State>().path.clone().unwrap();
    let row = point(app, GlbTreeRow { path, item });
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    app.update();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.world_mut().despawn(row);
    app.world().resource::<State>().drag.as_ref().unwrap()
}

pub(super) fn press_row(app: &mut App, item: ContentItem) {
    let drag = press_selection(app, item);
    assert!(matches!(&*drag.spans, [s] if (s.kind, s.first, s.last) == (item.kind, item.id, item.id)));
}

pub(super) fn drag_over_tab(app: &mut App, item: ContentItem, destination: &str) {
    press_row(app, item);
    let id = app.world().resource::<AssetPreviewWorkspace>().parked.iter()
        .find(|tab| tab.path == destination).unwrap().id;
    let tab = point(app, (GlbContentDropTarget(destination.into(), id), EditorButtonClick::default()));
    app.update();
    assert!(app.world().get::<EditorButtonClick>(tab).unwrap().is_clicked());
    assert!(app.world().resource::<State>().drop_hint.is_none());
    app.world_mut().despawn(tab);
    open(app, destination);
    let panel = app.world().resource::<State>();
    assert!(panel.drag.is_some() && panel.pending_drop.is_none());
}

pub(super) fn drag_from_library(app: &mut App, item: ContentItem) {
    open(app, SOURCE);
    #[cfg(feature = "validation")]
    assert!(crate::workflow_validation::input_ready(app.world()), "无动画节点的资源库也能展开分组和切签");
    let path = app.world().resource::<State>().path.clone().unwrap();
    // 多选中只带实际按下的行。第一行与本地原材质同号，不能按一次本地替换处理。
    for id in [0, 1] {
        app.world_mut().resource_mut::<GlbTreeSelection>().select(
            path.clone(), Some(ContentItem { id, ..item }), id != 0, false, false,
        );
    }
    drag_over_tab(app, item, TARGET);
}

pub(super) fn release(app: &mut App, target: Entity) {
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(MouseButton::Left);
    run_until_idle(app);
    app.world_mut().despawn(target);
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.update();
    let panel = app.world().resource::<State>();
    assert!(panel.drag.is_none() && panel.slot_hover.is_none() && panel.pending_drop.is_none());
}

fn fixture() -> (TemporaryDirectory, App) {
    slot_fixture(json!({"materials":[
        {"name":"青瓦","pbrMetallicRoughness":{"baseColorTexture":{"index":1}}},
        {"name":"红瓦","pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}
    ]}))
}

fn hover_roof(app: &mut App, id: usize) -> Entity {
    drag_from_library(app, ContentItem { kind: ContentKind::Material, id });
    let panel = app.world().resource::<State>();
    assert!(panel.slots_open && panel.slot_page == 1 && panel.active_slot == Some(ROOF.primitive));
    let hit = point(app, Button::Slot(1));
    app.update();
    assert!(app.world().resource::<State>().slot_hover.is_some());
    hit
}

fn release_over_closed_slot(app: &mut App, id: usize) {
    drag_from_library(app, ContentItem { kind: ContentKind::Material, id });
    assert!(!app.world().resource::<State>().slots_open);
    let stale = point(app, Button::Slot(1));
    release(app, stale);
}

#[test]
fn dragging_a_selected_material_with_an_explicit_skin_never_restores_the_targets_slot() {
    let (_temp, mut app) = fixture();
    let target_tab = app.world().resource::<AssetPreviewState>().selected_tab.unwrap();
    let path = app.world().resource::<AnimationHost>().asset_root.join("角色.glb");
    fs::write(&path, crate::composition::tests::MODEL).unwrap();
    open(&mut app, "角色.glb");
    // 首项和实际按下行都为材质。显式选中的骨架决定整组走模型入口。
    let item = ContentItem { kind: ContentKind::Material, id: 0 };
    let mut selection = app.world_mut().resource_mut::<GlbTreeSelection>();
    selection.select(path.clone(), Some(item), false, false, false);
    selection.select(path, Some(ContentItem { kind: ContentKind::Skin, id: 0 }), true, false, false);
    let drag = press_selection(&mut app, item);
    assert_eq!((drag.kind(), drag.spans.len()), (ContentKind::Node, 2));
    let tab = point(&mut app, (GlbContentDropTarget(TARGET.into(), target_tab), EditorButtonClick::default()));
    app.update();
    assert!(app.world().get::<EditorButtonClick>(tab).unwrap().is_clicked());
    assert_eq!(app.world().resource::<State>().drop_hint.as_deref(), Some(TARGET));
    app.world_mut().despawn(tab);
    open(&mut app, TARGET);
    let panel = app.world().resource::<State>();
    assert!(panel.drag.is_some() && !panel.slots_open);
    let slot = point(&mut app, Button::Slot(1));
    release(&mut app, slot);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.current().unwrap().document.slot_material(ROOF), Some(Some(0)));
    assert!(state.sessions.values().all(|s| s.history.is_empty() && !s.dirty()));
}

#[test]
fn cross_tab_release_rejects_the_same_node_from_another_draft() {
    let (_temp, mut app) = fixture();
    let hit = hover_roof(&mut app, 0);
    let doc = app.world().resource::<State>().shown.clone().unwrap();
    let other = Arc::new((*doc).clone());
    let mut pick = app.world_mut().resource_mut::<GlbTreeSelection>();
    assert!(pick.matches_document(doc.source_path(), &doc));
    assert!(!pick.matches_document(doc.source_path(), &other), "恢复图元页应绑定宿主草稿");
    // 悬停后只把目录主行换到同路径的另一份草稿，保持当前宿主、节点号和图元不变。
    assert!(pick.retain_verified_primary(Some(Arc::downgrade(&other))));
    assert!(pick.matches_document(doc.source_path(), &other));
    assert_eq!(pick.single_item(), Some(ContentItem { kind: ContentKind::Node, id: ROOF.node }));
    release(&mut app, hit);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.current().unwrap().document.slot_material(ROOF), Some(Some(0)));
    assert!(state.sessions.values().all(|s| s.history.is_empty() && !s.dirty()));
}

#[test]
fn local_material_release_requires_the_same_single_node_even_during_selection_projection() {
    use feathrise_editor_animation_model::media::SceneAnimationTarget;

    for change in ["unchanged", "scene", "other-node", "projecting"] {
        let (_temp, mut app) = setup(json!({}), |file, _| {
            file["materials"].as_array_mut().unwrap().push(json!({"name":"本地青瓦"}));
        });
        if change == "scene" {
            // 原位工具持有自己的挂载号，后台同名文件标签不能替代它，也不能阻止同文件替换。
            let world = app.world_mut();
            world.resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::Scene;
            let target = SceneAnimationTarget {
                id: 0, scene: default(), asset_root: world.resource::<AnimationHost>().asset_root.clone(),
                path: TARGET.into(), instance: "客栈".into(), index: 0,
                root: world.resource::<AssetPreviewState>().scene_root().unwrap(),
                world: Mat4::IDENTITY, layer: 0, model_tool: true,
            };
            let id = world.resource_scope(|world, mut media: Mut<AssetPreviewWorkspace>| {
                media.central_active = false;
                crate::mounted::mount(&mut media, &mut world.resource_mut::<AnimationEditorState>(), target)
            });
            let mut preview = world.resource_mut::<AssetPreviewState>();
            preview.selected_tab = Some(id);
            preview.scene_animation_tab = Some(id);
            preview.scene_tool_layer = Some(0);
            app.update();
            assert!(app.world().resource::<State>().tab.is_none());
        }
        press_row(&mut app, ContentItem { kind: ContentKind::Material, id: 1 });
        let hit = point(&mut app, Button::Slot(1));
        app.update();
        let panel = app.world().resource::<State>();
        assert!(panel.slot_hover.is_some());
        let path = panel.path.clone().unwrap();
        // 改选与松手位于同一帧。begin_visible 还没有推进 revision，不能只检查修订号。
        match change {
            "other-node" => app.world_mut().resource_mut::<GlbTreeSelection>().select(
                path, Some(ContentItem { kind: ContentKind::Node, id: 1 }), false, false, false,
            ),
            "projecting" => app.world_mut().resource_mut::<GlbTreeSelection>().begin_visible(),
            _ => {}
        }
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        let expected = usize::from(matches!(change, "unchanged" | "scene"));
        assert_eq!((session.cursor, session.history.len()), (expected, expected), "{change}: {}", state.status);
        assert_eq!(session.document.slot_material(ROOF), Some(Some(expected)));
        assert_eq!(session.document.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
        assert!(!session.transfer_dirty());
    }
}

#[test]
fn rig_preview_never_transfers_the_hosts_slot_or_collapse_to_the_animation_source() {
    check_drop_after_rig_preview(false);
}

#[test]
fn picking_the_other_inn_during_rig_preview_revokes_only_the_hosts_drop_target() {
    check_drop_after_rig_preview(true);
}

pub(super) fn request_rig_preview(app: &mut App, motion: &str) {
    use feathrise_editor_animation_model::{media::AssetPreviewModelSession, request::PreviewRigAnimation};
    let root = app.world().resource::<AnimationHost>().asset_root.clone();
    let host_tab = app.world().resource::<AssetPreviewState>().selected_tab.unwrap();
    app.world_mut().resource_mut::<AssetPreviewState>().model = Some(AssetPreviewModelSession::new(7, default()));
    let request = PreviewRigAnimation {
        model_path: TARGET.into(), animation_path: motion.into(), clip_index: 0,
        host_path: TARGET.into(), host_generation: 7, host_tab, asset_root: root.clone(), recheck_source: true,
    };
    crate::request::select(&mut app.world_mut().resource_mut::<AnimationEditorState>(), request, root.join(motion));
}

fn check_drop_after_rig_preview(select_other_inn: bool) {
    use crate::components::{AnimationAction, AnimationButton};
    use crate::data::tests::copied_objects::weapons;

    let (_temp, mut app) = fixture();
    let root = app.world().resource::<AnimationHost>().asset_root.clone();
    let motion = "拔剑.glb";
    let source = root.join(motion);
    let host = root.join(TARGET);
    let sword = MaterialSlot { node: 1, primitive: 0 };
    fs::write(&source, weapons()).unwrap();
    // 动作源也有自己的材质槽。先用面板选长剑，再回客栈选择另一个节点。
    for (file, slot) in [(motion, sword), (TARGET, ROOF)] {
        open(&mut app, file);
        app.world_mut().resource_mut::<GlbTreeSelection>().select(
            root.join(file), Some(ContentItem { kind: ContentKind::Node, id: slot.node }), false, false, false,
        );
        click(&mut app, Button::Slots);
        if slot == ROOF {
            click(&mut app, Button::SlotsNext);
            click(&mut app, Button::Slot(1));
        }
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!(session.projected_material_slot(0, slot.primitive), Some(slot));
    }
    request_rig_preview(&mut app, motion);
    run_until_idle(&mut app);
    // 试播把作者历史指向动作源，面板和目录仍展示宿主。收起后迟到的选槽及折叠脉冲不能改动两侧记忆。
    for action in [None, Some(Button::Slot(0)), Some(Button::Slots)] {
        if let Some(button) = action { click(&mut app, button); } else { app.update(); }
        assert_eq!(slots_display(&mut app), Display::None);
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.author_path(), Some(source.as_path()), "{}", state.status);
        let panel = app.world().resource::<State>();
        assert_eq!(panel.path.as_ref(), Some(&host));
        assert!(!panel.slots_open && panel.slot_hover.is_none());
        assert_eq!(state.sessions[&source].projected_material_slot(0, sword.primitive), Some(sword));
        assert_eq!(state.sessions[&host].projected_material_slot(0, ROOF.primitive), Some(ROOF));
        assert!(state.sessions.values().all(|s| !s.dirty() && s.history.is_empty()));
    }

    if select_other_inn {
        // 分店和长剑恰好都是各自文件中的节点 1。目录属于客栈，只有客栈的旧落点失效。
        app.world_mut().resource_mut::<GlbTreeSelection>().select(
            host.clone(), Some(ContentItem { kind: ContentKind::Node, id: 1 }), false, false, false,
        );
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.author_path(), Some(source.as_path()));
        assert_eq!(state.sessions[&source].projected_material_slot(0, sword.primitive), Some(sword));
    }

    // 从当前绑定的“结束试播”按钮退出，直接跨签拖入，不重选屋顶或重新打开槽。
    app.add_systems(Update, crate::control::input.before(input));
    let binding = app.world().resource::<AnimationEditorState>().revision();
    let button = AnimationButton { action: AnimationAction::UnbindModel, binding };
    let stop = app.world_mut().spawn((button, EditorButtonClick::triggered())).id();
    run_until_idle(&mut app);
    app.world_mut().despawn(stop);
    assert_eq!(slots_display(&mut app), Display::Flex);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.author_path(), Some(host.as_path()));
    // 在切去资源库之前核对，防止切签重新绑定选区时顺带清掉旧落点而掩盖回归。
    assert_eq!(state.sessions[&host].material_target.is_none(), select_other_inn);
    if select_other_inn {
        release_over_closed_slot(&mut app, 0);
    } else {
        let hit = hover_roof(&mut app, 0);
        release(&mut app, hit);
    }
    let state = app.world().resource::<AnimationEditorState>();
    let inn = &state.sessions[&host];
    let expected = usize::from(!select_other_inn);
    assert_eq!(inn.material_target.is_none(), select_other_inn);
    assert_eq!(inn.document.slot_material(ROOF), Some(Some(expected)), "{}", state.status);
    assert_eq!(inn.document.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    assert_eq!((inn.cursor, inn.history.len()), (expected, expected));
    assert_eq!(state.sessions[&source].projected_material_slot(0, sword.primitive), Some(sword));
    assert!(state.sessions[&source].history.is_empty() && !state.sessions[&source].dirty());
}

#[test]
fn repeated_drag_from_library_preserves_the_previous_tabs_node_until_the_row_is_pressed() {
    let (_temp, mut app) = fixture();
    let target = app.world().resource::<AnimationHost>().asset_root.join(TARGET);
    for expected in 1..=2 {
        // 普通切签保留客栈的节点选区。展开分组后直接按青瓦行，不先点材料行或改选来帮助捕获。
        open(&mut app, SOURCE);
        let pick = app.world().resource::<GlbTreeSelection>();
        assert_eq!(pick.path.as_ref(), Some(&target));
        assert_eq!(pick.single_item(), Some(ContentItem { kind: ContentKind::Node, id: ROOF.node }));
        drag_over_tab(&mut app, ContentItem { kind: ContentKind::Material, id: 0 }, TARGET);
        let hit = point(&mut app, Button::Slot(1));
        app.update();
        #[cfg(feature = "validation")]
        assert_eq!(original_button(app.world_mut(), "hovered-slot"), Some(hit));
        if expected == 2 {
            use feathrise_editor_animation_model::request::{GlbNodeTransform, GlbTreeProperties};
            // 与目录 inspect_picked_node 同序。悬停后才补齐客栈草稿属性，松手前不再跑面板输入。
            let structure = app.world().resource::<AnimationEditorState>().current().unwrap().document.source_structure();
            let node = structure.node(ROOF.node).unwrap();
            let properties = GlbTreeProperties {
                name: node.name, kind: "对象", section: "局部变换 · 静置", action: None,
                local: Some(GlbNodeTransform::Trs(structure.node_transform(node.index).unwrap())),
                fields: vec![("父级", "场景根".into()), ("网格", format!("Mesh{}", node.mesh.unwrap())),
                    ("资源编号", format!("Node{}", node.index))],
            };
            let mut pick = app.world_mut().resource_mut::<GlbTreeSelection>();
            assert_eq!(pick.pending_node(&target), Some(ROOF.node));
            pick.properties = Some(properties);
            pick.revision = pick.revision.wrapping_add(1);
        }
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.cursor, session.history.len()), (expected, expected), "{}", state.status);
        assert_eq!(session.document.slot_material(ROOF), Some(Some(expected)));
        if expected == 1 {
            click(&mut app, Button::Undo);
            click(&mut app, Button::Redo);
        }
    }
}

#[test]
fn consecutive_material_drops_keep_the_same_slot_across_save_undo_and_redo() {
    for save_first in [false, true] {
        let (temp, mut app) = fixture();
        let source = fs::read(temp.0.join(SOURCE)).unwrap();
        for (id, name) in ["青瓦", "红瓦"].into_iter().enumerate() {
            let hit = hover_roof(&mut app, id);
            release(&mut app, hit);
            let state = app.world().resource::<AnimationEditorState>();
            let session = state.current().unwrap();
            let doc = &session.document;
            assert_eq!((session.cursor, session.history.len()), (id + 1, id + 1), "{}", state.status);
            assert!(session.material_action(&PendingAction::Undo) && session.transfer_dirty());
            assert_eq!(session.projected_material_slot(1, ROOF.primitive), Some(ROOF));
            assert_eq!(session.projected_material_slot(0, ROOF.primitive), None);
            assert_eq!(doc.slot_material(ROOF), Some(Some(id + 1)));
            assert_eq!(doc.material_name(id + 1), Some(name));
            assert_eq!(doc.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
            assert_eq!(doc.slot_material(MaterialSlot { primitive: 1, ..ROOF }), Some(Some(0)));
            if id == 0 && save_first {
                click(&mut app, Button::Save);
                let state = app.world().resource::<AnimationEditorState>();
                assert!(matches!(&state.project_save_receipt, Some((_, Ok(())))), "{}", state.status);
                let saved = AnimationDocument::load(&temp.0.join(TARGET)).unwrap();
                assert_eq!(saved.slot_material(ROOF), Some(Some(1)));
                for (button, cursor) in [(Button::Undo, 0), (Button::Redo, 1)] {
                    click(&mut app, button);
                    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
                    assert_eq!((session.cursor, session.saved_cursor), (cursor, Some(1)));
                    assert_eq!(session.document.slot_material(ROOF), Some(Some(cursor)));
                    assert_eq!(session.transfer_dirty(), cursor == 0);
                }
            }
        }
        let state = app.world().resource::<AnimationEditorState>();
        let path = app.world().resource::<AnimationHost>().asset_root.join(SOURCE);
        assert!(state.sessions[&path].history.is_empty() && !state.sessions[&path].dirty());
        assert_eq!(fs::read(path).unwrap(), source);
    }
}

#[test]
fn a_material_requiring_missing_uvs_leaves_both_files_and_histories_untouched() {
    let (temp, mut app) = slot_fixture(json!({"materials":[
        {"name":"青瓦","pbrMetallicRoughness":{"baseColorTexture":{"index":1,"texCoord":1}}},
        {"name":"不应回退到此材质"}
    ]}));
    let target = fs::read(temp.0.join(TARGET)).unwrap();
    let source = fs::read(temp.0.join(SOURCE)).unwrap();
    // 目标只有 TEXCOORD_0。让后台导入真正处理松手事件，错误应回到当前面板。
    let hit = hover_roof(&mut app, 0);
    release(&mut app, hit);
    let state = app.world().resource::<AnimationEditorState>();
    let english = feathrise_editor_ui::localization::EditorLocale::English.editor_notice(&state.status);
    assert_eq!(english, "The target primitive lacks valid UV coordinates for TEXCOORD_1.");
    assert_eq!(state.sessions.len(), 2);
    assert!(state.sessions.values().all(|s| s.cursor == 0 && s.history.is_empty() && !s.dirty()));
    let root = &app.world().resource::<AnimationHost>().asset_root;
    for (file, original) in [(TARGET, target), (SOURCE, source)] {
        let path = root.join(file);
        assert_eq!(state.sessions[&path].document.encode().unwrap(), original);
        assert_eq!(fs::read(path).unwrap(), original);
    }
}

#[test]
fn selecting_the_other_inns_primitive_after_collapse_revokes_the_material_target() {
    use feathrise_editor_animation_model::{
        media::{AssetPreviewModelTarget, AssetPreviewPrimitiveId},
        request::{GlbTreeAction, GlbTreeProperties},
    };
    for hide_sidebar in [false, true] {
        let (_temp, mut app) = fixture();
        let hit = hover_roof(&mut app, 0);
        release(&mut app, hit);
        if hide_sidebar {
            app.world_mut().resource_mut::<AnimationHost>().sidebar_assets_visible = false;
            app.update();
            app.world_mut().resource_mut::<AnimationHost>().sidebar_assets_visible = true;
        } else {
            open(&mut app, SOURCE);
            open(&mut app, TARGET);
        }
        assert!(!app.world().resource::<State>().slots_open);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!(session.projected_material_slot(1, ROOF.primitive), Some(ROOF));
        // 图元没有 ContentItem。与目录行相同，通过属性携带分店仍在使用的 Mesh0。
        let path = app.world().resource::<State>().path.clone().unwrap();
        let peer = AssetPreviewPrimitiveId { mesh: 0, primitive: ROOF.primitive };
        {
            let mut tree = app.world_mut().resource_mut::<GlbTreeSelection>();
            tree.select(path, None, false, false, false);
            tree.properties = Some(GlbTreeProperties {
                name: "分店".into(), kind: "图元", section: "网格", local: None, fields: vec![],
                action: Some(GlbTreeAction::Preview(AssetPreviewModelTarget::Primitive(peer), Some(0))),
            });
        }
        app.update();
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().material_target.is_none());
        release_over_closed_slot(&mut app, 1);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.cursor, session.history.len()), (1, 1));
        assert_eq!(session.document.slot_material(ROOF), Some(Some(1)));
        assert_eq!(session.document.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    }
}

#[test]
fn the_source_tab_and_file_canvas_block_a_stale_material_hover() {
    for source_tab in [false, true] {
        let (_temp, mut app) = fixture();
        let hit = hover_roof(&mut app, 0);
        if source_tab {
            let id = app.world().resource::<AssetPreviewWorkspace>().parked[0].id;
            point(&mut app, (GlbContentDropTarget(SOURCE.into(), id), EditorButtonClick::default()));
        } else {
            let tab = app.world().resource::<AssetPreviewState>().selected_tab.unwrap();
            app.world_mut().resource_mut::<AnimationHost>().glb_drop_hover = Some(tab);
        }
        app.update();
        let panel = app.world().resource::<State>();
        assert!(panel.slot_hover.is_none() && panel.drop_hint.is_none());
        release(&mut app, hit);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.sessions.values().all(|s| !s.dirty() && s.history.is_empty()));
    }
}

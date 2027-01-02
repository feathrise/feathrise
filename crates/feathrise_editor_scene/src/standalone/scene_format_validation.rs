//! 新场景格式实窗验收读取原作者状态，并通过新建场景表单提交原创建请求。

#[path = "cube_save_validation.rs"]
pub mod cube_save;

pub use super::{save_receipts::scene_save_files, validation_fixture::type_numeric};

use bevy::{
    prelude::*,
    text::{EditableText, TextEdit},
};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, UiInteraction};
use feathrise_scene::ResidentScenes;
use feathrise_scene_content::{SceneCatalogAsset, SceneContentRegistry, SceneId};

use super::validation_fixture::ui_visible;
use crate::{
    authoring::{
        EditorAuthoringSession,
        basic_shapes::{BasicShapeState, CuboidCreationRequest},
    },
    components::{
        NewSceneNameText, SceneEditorActionButton, SceneEditorGltfBrowserRowGlyph, SceneEditorSceneRootRow, SceneEditorSceneRow,
    },
    resources::{SceneBrowserIndexState, SceneBrowserState, SceneDeletionTask, SceneEditorState, SceneEditorViewportState},
    types::{EditorAction, EditorStatusKind, EditorStatusOperation, SceneBrowserItem, SceneDeletionMode},
    ui::{
        gltf_browser::{EditorGltfBrowserState, PlacementTreeExpander},
        scene_context_menu::{SceneObjectKey, SceneObjectRow},
        scene_documents::{SceneDocumentButton, SceneDocuments},
        scene_inspector::InspectorTree,
        sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarPage},
    },
};

#[derive(Default, Resource)]
struct OwnedSceneFixture {
    name_queued: bool,
    allows_copy: bool,
    dense_children: Vec<Entity>,
}

/// 由宿主在验证本轮工程与报告目录的归属后安装。普通作者实例没有此端口。
pub fn install(app: &mut App, allows_copy: bool) {
    app.insert_resource(OwnedSceneFixture { allows_copy, ..default() });
}

fn require_owned(world: &World) -> Result<(), String> {
    if world.contains_resource::<OwnedSceneFixture>() {
        Ok(())
    } else {
        Err("场景格式验收端口未安装".into())
    }
}

/// 只观察目录、草稿、摆放和成功保存序号，不替代正式加载或保存回执。
#[derive(Default)]
pub struct Observation {
    pub catalog: Option<Vec<(SceneId, String)>>,
    pub current: Option<SceneId>,
    pub selected_source: Option<SceneId>,
    pub subscenes: Vec<SceneId>,
    pub placement_count: usize,
    pub save_sequence: u64,
    pub save_ticket: u64,
    pub revision: u64,
    pub undo_len: usize,
    pub redo_len: usize,
    pub dirty: bool,
    pub dialog: bool,
    pub directory_visible: bool,
    pub directory_ready: bool,
    pub directory_menu_active: bool,
    pub tree_visible: bool,
    pub open: bool,
}

pub fn observe(world: &World) -> Result<Observation, String> {
    require_owned(world)?;
    let Some(editor) = world.get_resource::<SceneEditorState>() else {
        return Ok(Observation::default());
    };
    let sidebar = world.get_resource::<crate::ui::sidebars::SceneEditorSidebarState>();
    let directory_ready = world
        .get_resource::<SceneBrowserState>()
        .is_some_and(|browser| {
            browser.initial_load_resolved
                && world
                    .get_resource::<SceneBrowserIndexState>()
                    .is_some_and(|index| {
                        !index.rebuilding
                            && index.applied_projection.is_some()
                            && index.desired_projection == index.applied_projection
                    })
        });
    let mut observation = Observation {
        selected_source: editor.scene_list_selection_id.clone(),
        dirty: editor.dirty,
        dialog: editor.new_scene_dialog_open,
        open: editor.open,
        directory_visible: sidebar.is_some_and(|state| state.scene_browser_visible()),
        directory_ready,
        directory_menu_active: world
            .get_resource::<crate::ui::scene_sidebar::SceneDirectoryMenuState>()
            .is_some_and(|menu| menu.owns_mouse()),
        tree_visible: sidebar.is_some_and(|state| state.scene_tree_visible()),
        ..default()
    };
    if let Some(catalog) = world
        .get_resource::<SceneContentRegistry>()
        .and_then(|registry| {
            world
                .resource::<Assets<SceneCatalogAsset>>()
                .get(&registry.catalog)
        })
    {
        let max_scenes = if world.resource::<OwnedSceneFixture>().allows_copy { 3 } else { 2 };
        if catalog.scenes.len() > max_scenes {
            return Err("验收工程场景数超过本轮夹具范围".into());
        }
        observation.catalog = Some(
            catalog
                .scenes
                .iter()
                .map(|entry| (entry.id.clone(), entry.display_name.clone()))
                .collect(),
        );
    }
    if let Some(session) = world.get_resource::<EditorAuthoringSession>() {
        observation.save_sequence = session.successful_save_sequence;
        observation.save_ticket = world.get_resource::<crate::authoring::DraftSaveTask>()
            .map_or(0, |save| save.ticket);
        observation.revision = session.revision;
        observation.undo_len = session.undo.len();
        observation.redo_len = session.redo.len();
        if let Some(draft) = &session.draft {
            if draft.manifest.subscenes.len() > 1 {
                return Err("验收工程包含非本轮创建的子场景引用".into());
            }
            observation.current = Some(draft.scene_id.clone());
            observation.subscenes = draft
                .manifest
                .subscenes
                .iter()
                .map(|reference| reference.source_scene_id.clone())
                .collect();
            observation.placement_count = draft.placements.placements.len();
        }
    }
    Ok(observation)
}

/// 子场景自有立方体使用原坐标创建入口，使运行截图能验证实际载入的引用内容。
pub fn request_cuboid(world: &mut World, scene: &SceneId) -> Result<(), String> {
    request_cuboid_at(world, scene, Vec3::new(0., 1., 0.))
}

/// 世界中心直接交给正式坐标创建入口，由同一作者事务验证并落印。
pub fn request_cuboid_at(world: &mut World, scene: &SceneId, center: Vec3) -> Result<(), String> {
    require_owned(world)?;
    if !super::preview_ready_for(world, scene.as_str()) {
        return Err("子场景作者视口尚未就绪".into());
    }
    if let Some(reason) = super::saved_play_blocker(world) {
        return Err(reason);
    }
    let revision = world.resource::<EditorAuthoringSession>().revision;
    let mut shapes = world.resource_mut::<BasicShapeState>();
    if shapes.creation_request.is_some() {
        return Err("原坐标创建请求已占用".into());
    }
    shapes.creation_identity = Some((scene.clone(), revision));
    shapes.creation_request = Some(CuboidCreationRequest {
        layer: Default::default(),
        target: feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID,
        position: Some(center),
    });
    Ok(())
}

/// 自有碰撞夹具只返回正式标签的关闭按钮。输入仍经编辑器点击系统处理。
pub fn collision_close_button(world: &mut World) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    Ok(world.query_filtered::<Entity, With<feathrise_editor_preset_workspace::collision::CloseCollisionSettings>>().iter(world).find(|entity| ui_visible(world, *entity)))
}

/// 目录右键菜单必须从真实布局中的根行打开，菜单按钮本身没有常驻入口。
pub fn creation_root(world: &mut World) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    Ok(world
        .query_filtered::<(Entity, &ComputedNode), With<SceneEditorSceneRootRow>>()
        .iter(world)
        .find_map(|(root, layout)| (layout.size().min_element() > 2.).then_some(root)))
}

pub fn creation_menu_button(world: &mut World) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    Ok(action_button(world, EditorAction::NewScene))
}

/// 必须关闭当前副本的真实标签，保留原图以走正式驻留切回流程。
pub fn close_copy_button(world: &mut World, source: &SceneId, copy: &SceneId) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    let docs = world.resource::<SceneDocuments>();
    let scenes = world.resource::<ResidentScenes>();
    if !docs.contains(source) || !docs.contains(copy) || !scenes.active_is(copy) || !scenes.sleeping(source) {
        return Ok(None);
    }
    Ok(world.query::<(Entity, &SceneDocumentButton)>().iter(world).find_map(|(entity, button)| {
        (matches!(button, SceneDocumentButton::Close(id) if id == copy) && ui_visible(world, entity))
            .then_some(entity)
    }))
}

/// 文档已关、原图已暖恢复即可操作目录。这里不能等副本实体退出，否则会绕开待复现的时序。
pub fn source_restored(world: &World, source: &SceneId, copy: &SceneId) -> bool {
    let docs = world.resource::<SceneDocuments>();
    docs.contains(source) && !docs.contains(copy) && docs.sessions.identity(copy).is_none()
        && !docs.parked.contains_key(copy) && world.resource::<ResidentScenes>().restored(source)
        && super::preview_ready_for(world, source.as_str())
}

pub fn delete_copy_button(world: &mut World, copy: &SceneId, confirm: bool) -> Result<Option<Entity>, String> {
    deletion_button(world, copy, if confirm { EditorAction::ConfirmDeleteScenePermanently } else { EditorAction::DeleteScene })
}

fn deletion_button(world: &mut World, copy: &SceneId, action: EditorAction) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    let deletion = world.resource::<SceneDeletionTask>();
    if world.resource::<SceneEditorState>().scene_list_selection_id.as_ref() != Some(copy)
        || deletion.ticket != 0 || world.resource::<SceneDocuments>().contains(copy)
    {
        return Err("直接删除前目标已变化、重新打开或已有本轮删除票据".into());
    }
    if action != EditorAction::DeleteScene {
        let Some(target) = &deletion.confirmation else { return Ok(None) };
        if &target.scene_id != copy { return Err("确认框目标不是本轮副本".into()); }
    }
    Ok(action_button(world, action).filter(|&button| ui_visible(world, button)))
}

pub fn deletion_diagnostic(world: &World, copy: &SceneId) -> String {
    let deletion = world.resource::<SceneDeletionTask>();
    let docs = world.resource::<SceneDocuments>();
    format!("status={} open={} pending={} ticket={} io={} {}",
        world.resource::<SceneEditorState>().status, docs.contains(copy), deletion.pending_start.is_some(),
        deletion.ticket, deletion.task.is_some(), world.resource::<ResidentScenes>().retirement_diagnostic(world, copy))
}

/// 在操作当帧同时记录标签、正式驻留、确认对象和派发状态。关签和退出不是同一件事。
pub fn deletion_progress(world: &World, copy: &SceneId) -> serde_json::Value {
    let task = world.resource::<SceneDeletionTask>();
    let scenes = world.resource::<ResidentScenes>();
    let open = world.resource::<SceneDocuments>().contains(copy);
    let active = world.resource::<EditorAuthoringSession>().draft.as_ref()
        .map(|draft| &draft.scene_id).filter(|id| scenes.active_is(id));
    let resident = scenes.contains(copy);
    // 已切回原图且关闭的副本仍驻留，并非可恢复的后台标签。
    let retiring = !open && resident && !scenes.sleeping(copy) && active.is_some_and(|id| id != copy);
    serde_json::json!({
        "copy_open": open, "resident": resident, "retiring": retiring, "active": active,
        "confirmation": task.confirmation.as_ref().map(|target| &target.scene_id),
        "pending": task.pending_start.is_some(), "ticket": task.ticket, "io": task.task.is_some(),
        "status": world.resource::<SceneEditorState>().status,
        "placement_phase": world.get_resource::<feathrise_scene::ScenePlacementRuntimeStatus>()
            .map(|state| format!("{:?}", state.phase))
    })
}

/// 只扩充本轮副本的真实实体树，子项由 SDK 的 ChildOf 观察器归属和退役。
/// 固定预算下让副本退出跨越目录点击与确认，不暂停后台、不修改任何释放条件。
pub fn prepare_dense_copy(world: &mut World, copy: &SceneId) -> Result<Option<serde_json::Value>, String> {
    use feathrise_scene_core::residency::ResidentSceneEntity;
    require_owned(world)?;
    let fixture = world.resource::<OwnedSceneFixture>();
    if !fixture.allows_copy || !world.resource::<ResidentScenes>().active_is(copy) {
        return Err("稠密样本只能附加到当前验收副本".into());
    }
    let Some(record) = cube_save::draft_record(world, copy) else { return Ok(None) };
    let Some((root, owner)) = world.query::<(Entity, &feathrise_scene::ScenePlacementInstance, &ResidentSceneEntity)>()
        .iter(world).find_map(|(e, instance, owner)| (instance.scene_id() == copy && instance.is_active()
            && instance.id() == record.id).then_some((e, *owner))) else { return Ok(None) };
    let children = &world.resource::<OwnedSceneFixture>().dense_children;
    // 64 个退役批次，每次添加两批，只施加实体生命周期压力，不占用额外 GPU 模型。
    const COUNT: usize = 64 * 256;
    if children.len() < COUNT {
        let added: Vec<_> = (0..512).map(|_| world.spawn(ChildOf(root)).id()).collect();
        world.resource_mut::<OwnedSceneFixture>().dense_children.extend(added);
        return Ok(None);
    }
    if !children.iter().all(|&id| world.get::<ResidentSceneEntity>(id) == Some(&owner)
        && world.get::<ChildOf>(id).is_some_and(|parent| parent.parent() == root)) {
        return Err("副本压力样本未完整归属本轮正式摆放".into());
    }
    Ok(Some(serde_json::json!({"copy": copy, "root": format!("{root:?}"), "children": COUNT})))
}

/// 确认框改主意时只允许点该副本的取消按钮，不能发起第二次删除。
pub fn cancel_delete_button(world: &mut World, copy: &SceneId) -> Result<Option<Entity>, String> {
    deletion_button(world, copy, EditorAction::CancelDeleteScene)
}

pub fn translation_x_input(world: &mut World, scene: &SceneId, placement: &str) -> Result<Option<Entity>, String> {
    use crate::ui::placement_transform::PlacementTransformField;
    require_owned(world)?;
    let session = world.resource::<EditorAuthoringSession>();
    let browser = world.resource::<EditorGltfBrowserState>();
    if world.resource::<SceneEditorState>().selected_scene_id.as_ref() != Some(scene)
        || browser.selected_placement_id.as_deref() != Some(placement)
        || !browser.placement_index_ready(session.placement_structure_revision)
        || !cube_save::draft_record(world, scene).is_some_and(|record| record.id == placement) {
        return Ok(None);
    }
    Ok(world.query_filtered::<(Entity, &PlacementTransformField), Without<feathrise_editor_ui::NumericInputDisabled>>()
        .iter(world).find_map(|(entity, field)| (*field == PlacementTransformField::TranslationX
            && ui_visible(world, entity)).then_some(entity)))
}

/// 重做发生在本帧顶栏绑定之后。记录真实换绑时序，绝不向旧修订投递保存。
pub fn move_save_button(world: &mut World) -> Result<Option<(Entity, bool)>, String> {
    require_owned(world)?;
    Ok(super::save_list_scene::save_button_binding(world).filter(|&(button, _)| ui_visible(world, button)))
}

pub fn history_button(world: &mut World, redo: bool) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    Ok(action_button(world, if redo { EditorAction::Redo } else { EditorAction::Undo })
        .filter(|&button| ui_visible(world, button)
            && crate::ui::asset_preview::documents::validation::bound_to_scene(world, button)))
}

/// 只认当前删除任务对应的业务回执，底栏上一次完成文字不能替代本轮结果。
pub fn deletion_receipt(world: &World, copy: &SceneId, referrer: Option<&SceneId>) -> Result<Option<(u64, String)>, String> {
    require_owned(world)?;
    let deletion = world.resource::<SceneDeletionTask>();
    if deletion.pending_start.as_ref().is_some_and(|plan| {
        &plan.request.scene_id != copy || plan.mode != SceneDeletionMode::Permanent
    }) {
        return Err("等待退出期间删除目标或方式改变".into());
    }
    if deletion.busy() { return Ok(None); }
    let editor = world.resource::<SceneEditorState>();
    let Some(result) = &editor.status_results[EditorStatusOperation::SceneDelete.slot()] else {
        return Ok(None);
    };
    if deletion.ticket != 1 || result.target.id.as_ref() != copy.as_str() {
        return Err(format!("删除回执不属于本轮副本：{}", result.status_text));
    }
    if let Some(parent) = referrer {
        // 打开标签、存在草稿、切换未完成等其他拒绝均不能证明入向引用保护生效。
        if result.kind != EditorStatusKind::Error || !result.status_text.contains("子场景引用")
            || !result.status_text.contains(parent.as_str()) || !result.status_text.contains(copy.as_str())
        {
            return Err(format!("引用保护没有指出本轮父图与副本：{}", result.status_text));
        }
        return Ok(Some((deletion.ticket, result.status_text.to_string())));
    }
    if result.kind != EditorStatusKind::Success || !result.status_text.contains("已直接删除")
        || world.resource::<ResidentScenes>().contains(copy) {
        return Err(format!("副本未完整退出并直接删除：{}", result.status_text));
    }
    // 同一实体号可能已被原图重用，按带世代的原 Entity 核对，不能只看驻留表。
    if world.resource::<OwnedSceneFixture>().dense_children.iter().any(|&id| world.get_entity(id).is_ok()) {
        return Err("副本已从目录移除，但本轮附属实体仍未完全退出".into());
    }
    Ok(Some((deletion.ticket, result.status_text.to_string())))
}

pub fn submit_creation(world: &mut World, name: &str) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    let editor = world.resource::<SceneEditorState>();
    if !editor.new_scene_dialog_open {
        return Ok(None);
    }
    if world.resource::<crate::resources::NewSceneForm>().name == name {
        let action = press_action(world, EditorAction::ConfirmNewScene);
        if action.is_some() {
            world.resource_mut::<OwnedSceneFixture>().name_queued = false;
        }
        return Ok(action);
    }
    if !world.resource::<OwnedSceneFixture>().name_queued {
        let input = world.query_filtered::<(Entity, &ComputedNode), (With<EditableText>, With<NewSceneNameText>)>()
            .iter(world).find_map(|(input, layout)| (layout.size().min_element() > 2.).then_some(input));
        if let Some(input) = input {
            // 先让 Bevy 原文本输入读取一次提交，再由正式按钮校验冻结的名称和创建事务。
            world
                .get_mut::<EditableText>(input)
                .ok_or("正式场景名称输入已移除")?
                .queue_edit(TextEdit::Insert(name.into()));
            world.resource_mut::<OwnedSceneFixture>().name_queued = true;
        }
    }
    Ok(None)
}

/// 通过源身份找到正式目录行，以便在原右键入口发起复制。
pub fn source_row(world: &mut World, scene: &SceneId) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    Ok(world
        .query_filtered::<(Entity, &SceneEditorSceneRow, &ComputedNode), (
            Without<bevy::ui::InteractionDisabled>,
            With<EditorButtonClick>,
        )>()
        .iter(world)
        .find_map(|(entity, row, layout)| {
            (matches!(&row.item, Some(SceneBrowserItem::Scene(id)) if id == scene)
                && layout.size().min_element() > 2.)
                .then_some(entity)
        }))
}

/// 选择原目录行。已打开的源场景标签也显示同名文本，但点击标签会切换当前场景。
pub fn select_source(world: &mut World, scene: &SceneId) -> Result<Option<Entity>, String> {
    let entity = source_row(world, scene)?;
    if let Some(entity) = entity {
        world
            .entity_mut(entity)
            .insert((UiInteraction::None, EditorButtonClick::triggered()));
    }
    Ok(entity)
}

/// 用生产场景树绑定身份核对本轮截图。目录名和其他已打开标签不能替代真实引用行。
pub fn reference_row_visible(world: &mut World, parent: &SceneId, name: &str) -> bool {
    world
        .query::<(&SceneObjectRow, &ComputedNode, Option<&InheritedVisibility>)>()
        .iter(world)
        .any(|(row, layout, visibility)| {
            visibility.is_none_or(|visibility| visibility.get())
                && layout.size().min_element() > 2.
                && row.0.as_ref().is_some_and(|target| {
                    target.scene_id == *parent
                        && target.name == name
                        && matches!(&target.key, SceneObjectKey::Subscene { .. })
                })
        })
}

pub(crate) fn tree_row_glyph(world: &World, row: Entity) -> Option<Entity> {
    world.get::<Children>(row)?.iter()
        .filter_map(|child| world.get::<Children>(child))
        .flat_map(|children| children.iter())
        .find(|&child| world.get::<SceneEditorGltfBrowserRowGlyph>(child).is_some())
}

/// 按真实图标中心比较逻辑像素，验收结果不受窗口 DPI 和界面缩放影响。
pub(crate) fn tree_icon_offset(world: &World, parent: Entity, child: Entity) -> Option<f32> {
    let parent_x = world.get::<UiGlobalTransform>(parent)?.translation.x;
    let child_x = world.get::<UiGlobalTransform>(child)?.translation.x;
    Some((child_x - parent_x) * world.get::<ComputedNode>(child)?.inverse_scale_factor())
}

/// 箭头保留独立图形，图标与箭头共用开合区域，名称用于选中。
pub(crate) fn tree_branch_arrow(world: &World, row: Entity) -> Option<Entity> {
    world.get::<Children>(row)?.iter().find(|&child| {
        world.get::<PlacementTreeExpander>(child).is_some()
            && world.get::<bevy::ui::InteractionDisabled>(child).is_none()
            && ui_visible(world, child)
    })
}

/// 只定位当前自有场景的已布局 GLB 展开箭头，展开仍由宿主发送原窗口鼠标事件。
pub fn main_glb_tree_arrow(world: &mut World, scene: &SceneId) -> Result<Option<Entity>, String> {
    require_owned(world)?;
    Ok(world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, row)| {
        let target = row.0.as_ref()?;
        if target.scene_id != *scene || !matches!(&target.key, SceneObjectKey::MainSceneGlb) || !ui_visible(world, entity) {
            return None;
        }
        tree_branch_arrow(world, entity)
    }))
}

/// 摆放行真正可见后读取同一场景树的文案，以覆盖旧搜索框会出现的条件。
pub fn empty_terrain_placement_tree_labels(
    world: &mut World,
    scene: &SceneId,
    placement: &str,
) -> Result<Option<Vec<String>>, String> {
    require_owned(world)?;
    let session = world.resource::<EditorAuthoringSession>();
    let Some(draft) = session.draft.as_ref().filter(|draft| draft.scene_id == *scene) else {
        return Ok(None);
    };
    if !draft.manifest.terrain.is_empty()
        || draft.manifest.terrains.as_ref().is_some_and(|terrains| !terrains.is_empty())
    {
        return Err("场景显示验收需要无地形的自有场景".into());
    }
    let Some((_, tree)) = visible_placement_row(world, scene, placement) else {
        return Ok(None);
    };
    // 场景配置和主 GLB 根行与树正文共用左栏页，滚动条的包裹节点只属于正文。
    let tab = EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree);
    let page = ui_ancestors(world, tree).find(|&entity| {
        world.get::<SceneEditorSidebarPage>(entity).is_some_and(|page| page.0 == tab)
    }).ok_or("场景树缺少左栏宿主")?;
    Ok(Some(visible_labels_in(world, page)))
}

/// 场景显示控件搬到属性栏后，仍在无地形场景验证同一套原生按钮。
pub fn scene_preview_property_labels(world: &mut World) -> Result<Vec<String>, String> {
    require_owned(world)?;
    let panel = world.query::<(Entity, &Name)>().iter(world).find_map(|(entity, name)| {
        (name.as_str() == "场景预览属性" && ui_visible(world, entity)).then_some(entity)
    });
    Ok(panel.map_or_else(Vec::new, |panel| visible_labels_in(world, panel)))
}

fn visible_labels_in(world: &mut World, root: Entity) -> Vec<String> {
    world.query::<(Entity, &Text)>().iter(world).filter_map(|(entity, text)| {
        (ui_ancestors(world, entity).any(|ancestor| ancestor == root) && ui_visible(world, entity))
            .then(|| text.0.clone())
    }).collect()
}

/// 树上已选中和相机已发布描边可能相差数帧。核对同一场景、整例身份和实际描边来源。
pub(crate) fn outlined_placement(world: &World, scene: &str, placement: &str) -> Option<Entity> {
    let view = world.resource::<crate::viewport::SelectedPlacementViewportState>();
    let camera = world.resource::<SceneEditorViewportState>().camera;
    let outline = world.get::<feathrise_scene::author_view::SelectionOutline>(camera)?;
    let id = &view.resolved_identity.as_ref()?.scene_id;
    if id.as_str() != scene || view.outline_sources.is_empty() || outline.entities() != view.outline_sources {
        return None;
    }
    view.whole_instance_bounds(id, placement)?;
    view.root_entity
}

pub struct PlacementTreeView {
    pub row: Entity,
    pub selected: bool,
    pub center: Vec3,
    pub extent: f32,
}

/// 把本轮立方体的实际布局行与同一场景的离屏相机对应起来，供宿主投递真实鼠标手势。
pub fn placement_tree_view(
    world: &mut World,
    scene: &SceneId,
    placement: &str,
) -> Result<Option<PlacementTreeView>, String> {
    require_owned(world)?;
    let Some((row, _)) = visible_placement_row(world, scene, placement) else {
        return Ok(None);
    };
    Ok(world.get_resource::<SceneEditorViewportState>()
        .filter(|viewport| viewport.framed_scene_id.as_ref() == Some(scene))
        .map(|viewport| PlacementTreeView {
            row,
            selected: world.resource::<EditorGltfBrowserState>().selected_placement_id.as_deref() == Some(placement),
            center: viewport.center,
            extent: viewport.extent,
        }))
}

pub(crate) fn visible_placement_row(world: &mut World, scene: &SceneId, placement: &str) -> Option<(Entity, Entity)> {
    world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, row)| {
        let target = row.0.as_ref()?;
        if target.scene_id != *scene
            || !matches!(&target.key, SceneObjectKey::Placement { id, mesh: None, .. } if id == placement)
            || !ui_visible(world, entity)
        {
            return None;
        }
        let tree = ui_ancestors(world, entity).find(|ancestor| world.get::<InspectorTree>(*ancestor).is_some())?;
        Some((entity, tree))
    })
}

fn ui_ancestors(world: &World, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
    std::iter::successors(Some(entity), move |entity| world.get::<ChildOf>(*entity).map(ChildOf::parent))
}

pub(crate) fn action_button(world: &mut World, action: EditorAction) -> Option<Entity> {
    world
        .query_filtered::<(Entity, &SceneEditorActionButton, &ComputedNode), (
            With<InteractionButton>,
            Without<bevy::ui::InteractionDisabled>,
        )>()
        .iter(world)
        .find_map(|(entity, button, layout)| {
            (button.0 == action && layout.size().min_element() > 2.).then_some(entity)
        })
}

fn press_action(world: &mut World, action: EditorAction) -> Option<Entity> {
    let entity = action_button(world, action)?;
    world
        .entity_mut(entity)
        .insert((UiInteraction::Pressed, EditorButtonClick::triggered()));
    Some(entity)
}

//! 在第二笔撤销后，用原目录、预览按钮和普通标签切换检查未保存的分店图元。
use super::*;
use crate::ui::{asset_preview::gltf_tree, gltf_browser::content::Kind};
use feathrise_editor_animation_model::{
    media::{AssetPreviewAction, AssetPreviewModelTarget as Model, AssetPreviewPrimitiveId},
    request::{GlbTreeAction, GlbTreeSelection},
};

const ROOF: AssetPreviewPrimitiveId = AssetPreviewPrimitiveId { mesh: 0, primitive: 1 };

pub(super) fn tab(world: &mut World, fixture: &mut Fixture, p: &mut Probe, path: &str) -> Result<bool, String> {
    if fixture.click.is_some() { return click_window_button(world, fixture, path, |_| None); }
    let Some(entity) = world.query::<(Entity, &GlbContentDropTarget)>().iter(world)
        .find_map(|(e, tab)| (tab.0 == path).then_some(e)) else { return Ok(false); };
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    if !reveal_workspace_tab(world, fixture, window, entity, &mut p.scroll)? {
        return Ok(false);
    }
    click_window_button(world, fixture, path, |_| Some(entity))
}

/// 不用自动打开资产的辅助操作，只有本次点击或悬停真正切签后才向下推进。
pub(super) fn ready(world: &World, paths: &Paths, path: &str) -> bool {
    let preview = world.resource::<AssetPreviewState>();
    let media = world.resource::<AssetPreviewWorkspace>();
    let author = world.resource::<AnimationEditorState>();
    media.central_active && media.expanded.as_ref().is_some_and(|tab| tab.path == path && preview.selected_tab == Some(tab.id))
        && preview.selected_path.as_deref() == Some(path) && preview.render_visible
        && matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
        && author.author_path() == Some(paths.assets.join(path).as_path()) && !author.busy()
        && author.current().is_some_and(|s| !s.source_changed)
}

pub(super) fn pick(world: &mut World, fixture: &mut Fixture, paths: &Paths, expanding: &mut bool, scene: bool) -> Result<bool, String> {
    use crate::standalone::glb_tree_validation::caption_point;
    // 松开后行表可先于 pointer_click 的末帧刷新。必须收尾原来的箭头，不能算作名称点击。
    if *expanding {
        *expanding = !click_window_button(world, fixture, "ExpandBranch", |_| None)?;
        return Ok(false);
    }
    let file = paths.assets.join(FILE);
    if !ui::open_scene_tree(world)? || !gltf_tree::validation_tree_settled(world, &file) { return Ok(false); }
    let row = if scene {
        // 独立 GLB 的 Scene0 行始终隐藏。点文件根清除子项属性，才会出现恢复完整模型的预览入口。
        gltf_tree::validation_root(world).filter(|&e| ui::ui_visible(world, e))
    } else {
        // 按当前草稿中分店的父行定位。两个节点原先都挂 Mesh0，不能只搜编号。
        let Some(index) = gltf_tree::validation_file_index(world, &file) else { return Ok(false); };
        let Some(raw) = index.morph_row(1, Some(1)) else { return Ok(false); };
        let mesh = index.scene_mesh_row(1).ok_or("分店缺少网格行")?;
        if index.get(raw).is_none_or(|r| r.kind != (Kind::Primitive { mesh: 0 })) {
            return Err("分店没有保留原来的 Mesh0".into());
        }
        let mut slots = world.query::<(Entity, &gltf_tree::Slot)>();
        let mut find = |raw| slots.iter(world).find_map(|(e, slot)|
            (slot.bound.is_some_and(|(_, i, ..)| i == raw) && ui::ui_visible(world, e)).then_some(e));
        if let Some(row) = find(raw) { Some(row) } else {
            let parent = find(mesh).or_else(|| gltf_tree::validation_node_row(world, 1));
            let arrow = parent.and_then(|e| crate::standalone::scene_format_validation::tree_branch_arrow(world, e));
            click_window_button(world, fixture, "ExpandBranch", |_| arrow)?;
            *expanding = fixture.click.is_some();
            return Ok(false);
        }
    };
    let position = fixture.click.map(|(point, _)| point).or_else(|| row.and_then(|e| caption_point(world, e)));
    let Some(point) = position else { return Ok(false); };
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    if !pointer_click(world, &mut fixture.click, window, point, MouseButton::Left) { return Ok(false); }
    let tree = world.resource::<GlbTreeSelection>();
    Ok(tree.path.as_ref() == Some(&file) && selected(tree, scene))
}

fn selected(tree: &GlbTreeSelection, scene: bool) -> bool {
    if scene { return tree.item.is_none() && tree.properties.is_none(); }
    let action = tree.properties.as_ref().and_then(|p| p.action);
    matches!(action, Some(GlbTreeAction::Preview(Model::Primitive(ROOF), _)))
}

pub(super) fn preview(world: &mut World, fixture: &mut Fixture, scene: bool) -> Result<bool, String> {
    if fixture.click.is_some() { return click_property_button(world, fixture, "PreviewSelected", None); }
    if !selected(world.resource::<GlbTreeSelection>(), scene) { return Ok(false); }
    let button = world.query::<(Entity, &AssetPreviewAction)>().iter(world)
        .find_map(|(entity, action)| matches!(action, AssetPreviewAction::PreviewSelected).then_some(entity));
    click_property_button(world, fixture, "PreviewSelected", button)
}

pub(super) fn no_target(world: &mut World) -> Result<(), String> {
    let session = world.resource::<AnimationEditorState>().current().ok_or("客栈会话丢失")?;
    if session.material_target.is_some() || session.cursor != 1 || session.history.len() != 2
        || bridge::composition_button(world, "slot-second").is_some()
    { return Err("主动切换分店后重新打开了客栈槽或改变了历史".into()); }
    Ok(())
}

pub(super) fn restored(world: &mut World, paths: &Paths, local: usize) -> Result<bool, String> {
    if !ready(world, paths, FILE) || world.resource::<AssetPreviewWorkspace>().restore_view { return Ok(false); }
    // 回退到整根会隐藏“预览所选”。必须先确认恢复了分店图元，才能用原按钮返回整根。
    let preview = world.resource::<AssetPreviewState>();
    if !preview.model.as_ref().is_some_and(|m| m.target == Model::Primitive(ROOF)) {
        return Err(format!("切回客栈未恢复分店图元，{}", preview.status));
    }
    unchanged(world, paths, local)
}

pub(super) fn unchanged(world: &mut World, paths: &Paths, local: usize) -> Result<bool, String> {
    if !ready(world, paths, FILE) { return Ok(false); }
    no_target(world)?;
    let Some(model) = world.resource::<AssetPreviewState>().model.as_ref() else { return Ok(false); };
    if model.target != Model::Primitive(ROOF) { return Ok(false); }
    let Some(root) = model.primitive_root.filter(|&e| world.get::<InheritedVisibility>(e).is_some_and(|v| v.get()))
        else { return Ok(false); };
    let Some(mesh) = world.get::<Mesh3d>(root).and_then(|m| world.resource::<Assets<Mesh>>().get(&m.0))
        else { return Ok(false); };
    let Some(mat) = world.get::<MeshMaterial3d<StandardMaterial>>(root)
        .and_then(|m| world.resource::<Assets<StandardMaterial>>().get(&m.0)) else { return Ok(false); };
    let color = if local == 0 { [1.; 4] } else { [0.8, 0.05, 0.04, 1.] };
    if !near_color(mat.base_color.to_linear().to_f32_array(), color) || mat.base_color_texture.is_some()
        || mat.normal_map_texture.is_some() || mat.metallic_roughness_texture.is_some()
        || mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT)
    { return Err("分店单图元误用了客栈的新网格或材质".into()); }
    Ok(true)
}

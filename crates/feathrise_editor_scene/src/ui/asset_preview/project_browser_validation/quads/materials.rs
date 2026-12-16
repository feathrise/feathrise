//! 用同一立方体点选一面换色、全选重新分配，再从材质分组右键清理旧材质。

use super::*;
use crate::authoring::mesh_edit::{MeshSurfaceAction, SWATCHES};
use feathrise_editor_animation_model::data::{AnimationDocument, MaterialSlot};

pub(super) const REPORT_KEY: &str = "standalone_glb_material_cleanup";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super::super) enum Phase {
    ReleaseBase, Panel, Pick, Color, Create, SelectAll, Assign, Assigned, FullTree, IconMenu, Dismiss, Expand,
    ItemMenu, DismissItem, Menu, Clean,
    Applied, Undo, Release(KeyCode), Undone, Redone, Saved, Reopened,
}

fn slot(document: &AnimationDocument, primitive: usize) -> Option<usize> {
    document.slot_material(MaterialSlot { node: 0, primitive }).flatten()
}

fn readback(bytes: &[u8]) -> Result<Value, String> {
    let document = AnimationDocument::from_glb_bytes(Path::new(QUADS), bytes.to_vec())?;
    if document.material_count() != 1 || document.material_slot_count(0) != 1 || slot(&document, 0) != Some(0) {
        return Err("保存后仍有多余的图元、未使用材质或错误的材质引用".into());
    }
    // 同样是单槽也可能误留了原材质，直接核对最终 GLB 中的基础色。
    let file = gltf::binary::Glb::from_slice(bytes).map_err(|e| e.to_string())?;
    let json: Value = serde_json::from_slice(&file.json).map_err(|e| e.to_string())?;
    let [r, g, b, _]: [f32; 4] = serde_json::from_value(
        json["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"].clone()
    ).map_err(|e| e.to_string())?;
    let color = Color::linear_rgb(r, g, b).to_srgba().to_u8_array();
    if color[..3] != SWATCHES[2] { return Err("清理后没有保留重新分配的红色材质".into()); }
    let glb = GlbStructure::from_bytes(bytes)?;
    let part = glb.primitive_geometry(0, 0)?;
    let triangles = part.1.len() / 3;
    let mesh = document.disk_mesh_index(0).ok_or("立方体网格已丢失")?;
    let geometry = glb.mesh_editing_data(mesh, &[part], &AtomicBool::new(false))?;
    if triangles != 12 || geometry.stale || geometry.faces.len() != 6
        || geometry.faces.iter().any(|f| f.primitive != 0 || f.boundary.len() != 4 || f.triangles.len() != 2) {
        return Err("合并材质图元后四边面或三角映射损坏".into());
    }
    Ok(json!({"source_after_sha256":sha256(bytes),"quads":geometry.faces.len(),"triangles":triangles,"rgb":&color[..3],
        "materials":document.material_count(),"primitives":document.material_slot_count(0),"slot":slot(&document, 0)}))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, phase: Phase) -> Result<Option<Step>, String> {
    use Phase::*;
    let source = run.assets.join(QUADS);
    let edit = world.resource::<MeshEditState>();
    let animation = world.resource::<AnimationEditorState>();
    let Some(session) = animation.sessions.get(&source) else { return Ok(None); };
    let doc = &session.document;
    let mesh_ready = edit.input_ready() && !edit.releasing_mouse() && !animation.busy()
        && modeling_document_ready(world.resource::<AssetPreviewState>(), doc);
    let next = match phase {
        ReleaseBase => {
            shortcut(world, window, KeyCode::KeyY, ButtonState::Released);
            Panel
        }
        Panel => {
            if !mesh_ready || edit.modifiers().is_some() || edit.mesh_counts() != Some(QUADRANGLES) { return Ok(None); }
            if doc.material_count() != 1 || slot(doc, 0) != Some(0) { return Err("立方体缺少初始材质".into()); }
            if !surface::button(world, run, window, MeshSurfaceAction::Toggle) { return Ok(None); }
            Pick
        }
        Pick => {
            if !mesh_ready || !edit.surface_open() { return Ok(None); }
            let Some(cursor) = project_point(world, Vec3::ZERO) else { return Ok(None); };
            if !pointer_click(world, &mut run.author.pointer, window, cursor, MouseButton::Left) { return Ok(None); }
            Color
        }
        Color => {
            if !mesh_ready || edit.selected_count() != 1
                || !surface::button(world, run, window, MeshSurfaceAction::Color(2)) { return Ok(None); }
            Create
        }
        Create => {
            if !edit.surface_selected(MeshSurfaceAction::Color(2))
                || !surface::button(world, run, window, MeshSurfaceAction::NewMaterial) { return Ok(None); }
            SelectAll
        }
        SelectAll => {
            if !mesh_ready || doc.material_count() != 2 || doc.material_slot_count(0) != 2 { return Ok(None); }
            if slot(doc, 0) != Some(0) || slot(doc, 1) != Some(1) { return Err("单面换色后图元材质不符".into()); }
            let button = validation_mesh_button(world, Some(MeshEditAction::SelectAll));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Assign
        }
        Assign => {
            if !mesh_ready || edit.selected_count() != 6
                || !surface::button(world, run, window, MeshSurfaceAction::Assign) { return Ok(None); }
            Assigned
        }
        Assigned => {
            if !mesh_ready || doc.material_slot_count(0) != 1 { return Ok(None); }
            if doc.material_count() != 2 || slot(doc, 0) != Some(1) || edit.selected_count() != 6 {
                return Err("全选重新分配后图元、材质或编辑面选区不符".into());
            }
            run.author.mesh_cursor = session.cursor;
            run.steps.insert(REPORT_KEY.into(), json!({
                "source_before_sha256":run.steps[tools::REPORT_KEY]["source_after_sha256"],
                "compact":world.resource::<SceneEditorSidebarState>().scene_tree.compact,
                "tab":run.author.tab,"merged_primitives":doc.material_slot_count(0),"before_cleanup":doc.material_count(),
            }));
            FullTree
        }
        FullTree => {
            if !tree_compact(world, run, window, false) { return Ok(None); }
            IconMenu
        }
        IconMenu | Expand | ItemMenu | Menu => {
            let name = matches!(phase, ItemMenu | Menu);
            if !edit.active() { return Err("打开材质菜单时意外退出了网格编辑".into()); }
            if !mesh_ready { return Ok(None); }
            // 折叠时右击覆盖在展开按钮下方的材质图标，再左击展开、在名称上右击，不只检查行中心的空白。
            let target = if phase == ItemMenu { Kind::Material } else { Kind::Resources(ContentKind::Material) };
            let Some(row) = gltf_tree::validation_row(world, |kind, _| kind == target) else { return Ok(None); };
            let Some(at) = world.query::<&Children>().query(world).iter_descendants(row).find_map(|child| {
                let hit = if name { world.get::<crate::ui::gltf_browser::SceneEditorGltfBrowserRowText>(child).is_some() }
                    else { world.get::<crate::components::SceneEditorGltfBrowserRowGlyph>(child).is_some() };
                if !hit || world.get::<ComputedNode>(child)?.is_empty() { return None; }
                Some(world.get::<UiGlobalTransform>(child)?.translation.as_dvec2())
            }) else { return Ok(None); };
            if run.author.pointer.is_none() && scene_menu_panels_for_validation(world).is_some() { return Ok(None); }
            let button = if phase == Expand { MouseButton::Left } else { MouseButton::Right };
            if !pointer_click(world, &mut run.author.pointer, window, at, button) { return Ok(None); }
            match phase { Expand => ItemMenu, ItemMenu => DismissItem, Menu => Clean, _ => Dismiss }
        }
        Dismiss | DismissItem => {
            if !edit.active() { return Err("材质分组或材质项右键意外退出了网格编辑".into()); }
            if visible_action_for_validation(world, SceneMenuAction::CleanUnusedMaterials).is_none() { return Ok(None); }
            let (field, next) = if phase == Dismiss { ("mesh_icon_menu", Expand) } else { ("item_menu", Menu) };
            run.steps.get_mut(REPORT_KEY).unwrap()[field] = json!(true);
            key(world, window, KeyCode::Escape, Key::Escape, None);
            next
        }
        Clean => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::CleanUnusedMaterials) else { return Ok(None); };
            run.steps.get_mut(REPORT_KEY).unwrap()["expanded_name_menu"] = json!(true);
            if !run.screenshots.contains_key("standalone-glb-clean-menu.png")
                && !capture(world, run, "standalone-glb-clean-menu.png")? { return Ok(None); }
            if !click_entity(world, run, window, Some(button)) { return Ok(None); }
            Applied
        }
        Applied => {
            if !edit.active() { return Err("清理未使用材质意外退出了网格编辑".into()); }
            if !mesh_ready || session.cursor != run.author.mesh_cursor + 1 { return Ok(None); }
            if !edit.surface_open() || edit.selected_count() != 6 { return Err("清理材质后面选区或 UV 面板丢失".into()); }
            run.steps.get_mut(REPORT_KEY).unwrap()["selected_after_cleanup"] = json!(edit.selected_count());
            let button = validation_mesh_button(world, Some(MeshEditAction::Toggle));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Undo
        }
        Undo | Undone | Redone => {
            let undo = phase == Undone;
            if edit.active() || edit.releasing_mouse() || animation.busy()
                || session.cursor != run.author.mesh_cursor + usize::from(!undo) { return Ok(None); }
            if doc.material_count() != 1 + usize::from(undo) || slot(doc, 0) != Some(usize::from(undo))
                || doc.material_slot_count(0) != 1 { return Err("清理、撤销或重做后的材质表和图元引用不一致".into()); }
            let key = if undo { KeyCode::KeyY } else if phase == Undo { KeyCode::KeyZ } else { KeyCode::KeyS };
            shortcut(world, window, key, ButtonState::Pressed);
            Release(key)
        }
        Release(key) => {
            shortcut(world, window, key, ButtonState::Released);
            match key { KeyCode::KeyZ => Undone, KeyCode::KeyY => Redone, _ => Saved }
        }
        Saved => {
            let Some((_, receipt)) = animation.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if animation.busy() || session.dirty() { return Ok(None); }
            if run.author.readback.is_none() {
                run.author.readback = Some(IoTaskPool::get().spawn(async move {
                    readback(&fs::read(source).map_err(|e| e.to_string())?)
                }));
            }
            let Some(result) = run.author.readback.as_mut().and_then(check_ready) else { return Ok(None); };
            run.author.readback = None;
            let report = run.steps.get_mut(REPORT_KEY).unwrap();
            report["disk"] = result?;
            report["save_receipt"] = json!(receipt);
            report["undo_redo"] = json!(true);
            return Ok(Some(Step::Close(false)));
        }
        Reopened => {
            if !mesh_ready || edit.selected_count() != 6 { return Ok(None); }
            if doc.material_count() != 1 || doc.material_slot_count(0) != 1 || slot(doc, 0) != Some(0) {
                return Err("重开后材质或图元残留".into());
            }
            let report = run.steps.get_mut(REPORT_KEY).unwrap();
            report["reopened_tab"] = json!(run.author.tab);
            report["reopened_materials"] = json!(doc.material_count());
            let compact = report["compact"] == true;
            if !tree_compact(world, run, window, compact) { return Ok(None); }
            return Ok(Some(Step::Close(true)));
        }
    };
    Ok(Some(Step::Materials(next)))
}

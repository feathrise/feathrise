//! 在三角转四边面已保存并重开的同一立方体上检查缺失法线，确认修复后测试非破坏性细分。
use super::*;
use crate::authoring::mesh_edit::{MeshIssue, ModifierAction, ShapeEdit};

pub(super) const REPORT_KEY: &str = "standalone_glb_modeling";
pub(super) const SUBDIVIDED: [usize; 3] = [26, 48, 24];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super::super) enum Tool {
    MoreCheck, Check, Locate, Capture, CloseCheck, MoreRepair, Repair, Preview, Repaired,
    Subdivide, Evaluated, Base, Resumed, ReleaseSave, Saved, Reopened, Remove, Removed, ReleaseUndo, Restored,
}

fn verify_modifier(bytes: &[u8]) -> Result<Value, String> {
    let mut glb = GlbStructure::from_bytes(bytes)?;
    let options = glb.mesh_modifiers(0)?.ok_or("GLB 未保存修改器")?;
    if options.subdivisions != 1 || options.mirror_x || options.show_base { return Err("修改器选项不正确".into()); }
    let read = |glb: &GlbStructure| -> Result<_, String> {
        let parts = [glb.primitive_geometry(0, 0)?];
        let groups = glb.mesh_editing_data(0, &parts, &AtomicBool::new(false))?;
        if groups.stale || groups.modifiers_stale || !groups.bad_normals.is_empty()
            || groups.faces.iter().any(|face| face.boundary.len() != 4) {
            return Err("GLB 几何、法线或修改器回读无效".to_owned());
        }
        Ok([groups.faces.len(), parts[0].1.len()/3])
    };
    let displayed = read(&glb)?;
    glb.edit_mesh_modifiers(0, 0, feathrise_editor_animation_model::data::MeshModifierEdit::Remove,
        |_,_,_| Err("移除不应重新求值".into()))?;
    let base = read(&glb)?;
    if displayed != [24,48] || base != [6,12] { return Err(format!("细分与基础面数不符 {displayed:?} / {base:?}")); }
    Ok(json!({"source_after_sha256":sha256(bytes),"level":options.subdivisions,
        "evaluated_quads_triangles":displayed,"base_quads_triangles":base}))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Tool) -> Result<Option<Step>, String> {
    use Tool::*;
    let source = run.assets.join(QUADS);
    let edit = world.resource::<MeshEditState>();
    let animation = world.resource::<AnimationEditorState>();
    let preview = world.resource::<AssetPreviewState>();
    let session = animation.sessions.get(&source);
    if step != Preview && (!edit.input_ready() || edit.releasing_mouse() || animation.busy()
        || session.is_none_or(|s| !modeling_document_ready(preview, &s.document))) { return Ok(None); }
    let next = match step {
        MoreCheck | Repaired => {
            if step == Repaired && session.is_none_or(|s| s.cursor != run.author.mesh_cursor + 1) { return Ok(None); }
            let button = validation_mesh_button(world, None);
            if !click_entity(world, run, window, button) { return Ok(None); }
            if step == MoreCheck { Check } else { Subdivide }
        }
        Check | CloseCheck | Locate | Repair | Subdivide | Evaluated | Base | Remove => {
            let (command, next) = match step {
                Check => (MeshEditAction::Inspect, Locate),
                Locate => {
                    if !edit.inspecting() { return Ok(None); }
                    if edit.issue_count(MeshIssue::Normals) != 8 { return Err("无 NORMAL 的立方体应定位到八个顶点".into()); }
                    (MeshEditAction::SelectIssue(MeshIssue::Normals), Capture)
                }
                CloseCheck => (MeshEditAction::Inspect, MoreRepair),
                Repair => (MeshEditAction::Shape(ShapeEdit::RecalculateNormals), Preview),
                Subdivide => (MeshEditAction::Modifier(ModifierAction::Subdivision(1)), Evaluated),
                Evaluated | Base => {
                    let base = step == Base;
                    if edit.modifiers().is_none_or(|m| m.subdivisions != 1 || m.show_base != base)
                        || edit.mesh_counts() != Some(if base { QUADRANGLES } else { SUBDIVIDED }) { return Ok(None); }
                    (MeshEditAction::Modifier(ModifierAction::ToggleBase), if base { Resumed } else { Base })
                }
                Remove => (MeshEditAction::Modifier(ModifierAction::Remove), Removed),
                _ => unreachable!(),
            };
            let button = validation_mesh_button(world, Some(command));
            if !click_entity(world, run, window, button) { return Ok(None); }
            next
        }
        Capture => {
            if edit.kind != MeshElementKind::Vertex || edit.selected_count() != 8 { return Ok(None); }
            if !capture(world, run, "standalone-glb-mesh-check.png")? { return Ok(None); }
            CloseCheck
        }
        MoreRepair => {
            if edit.inspecting() { return Ok(None); }
            let button = validation_mesh_button(world, None);
            if !click_entity(world, run, window, button) { return Ok(None); }
            Repair
        }
        Preview => {
            let Some(candidate) = edit.native_surface_candidate() else { return Ok(None); };
            if !preview.displayed_gesture_matches(&candidate.document, candidate.node, candidate.entity,
                candidate.world, candidate.ticket) { return Ok(None); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Repaired
        }
        Resumed => {
            if edit.mesh_counts() != Some(SUBDIVIDED) || !edit.evaluated()
                || session.is_none_or(|s| s.cursor != run.author.mesh_cursor + 4) { return Ok(None); }
            shortcut(world, window, KeyCode::KeyS, ButtonState::Pressed);
            ReleaseSave
        }
        ReleaseSave => { shortcut(world, window, KeyCode::KeyS, ButtonState::Released); Saved }
        Saved => {
            let Some((_, receipt)) = animation.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if session.is_none_or(|s| s.dirty()) { return Ok(None); }
            if run.author.readback.is_none() {
                run.author.readback = Some(IoTaskPool::get().spawn(async move {
                    verify_modifier(&fs::read(source).map_err(|e| e.to_string())?)
                }));
            }
            let Some(result) = run.author.readback.as_mut().and_then(check_ready) else { return Ok(None); };
            run.author.readback = None;
            let mut proof = result?;
            proof["save_receipt"] = json!(receipt);
            proof["source_before_sha256"] = run.steps[REPORT]["source_after_sha256"].clone();
            run.steps.insert(REPORT_KEY.into(), proof);
            return Ok(Some(Step::Close(false)));
        }
        Reopened => {
            if edit.modifiers().is_none_or(|m| m.subdivisions != 1 || m.show_base) { return Ok(None); }
            let counts = edit.mesh_counts();
            if counts != Some(SUBDIVIDED) || !capture(world, run, "standalone-glb-modifier.png")? { return Ok(None); }
            let proof = run.steps.get_mut(REPORT_KEY).unwrap();
            proof["counts"] = json!(counts);
            proof["tab"] = json!(run.author.tab);
            Remove
        }
        Removed => {
            if edit.modifiers().is_some() || edit.mesh_counts() != Some(QUADRANGLES) { return Ok(None); }
            shortcut(world, window, KeyCode::KeyZ, ButtonState::Pressed);
            ReleaseUndo
        }
        ReleaseUndo => { shortcut(world, window, KeyCode::KeyZ, ButtonState::Released); Restored }
        Restored => {
            if session.is_none_or(|s| s.dirty()) || !edit.evaluated() || edit.mesh_counts() != Some(SUBDIVIDED) { return Ok(None); }
            run.steps.get_mut(REPORT_KEY).unwrap()["undo_remove"] = json!(true);
            // 用原重做入口恢复基础网格，继续在同一份立方体上分配并清理材质。
            shortcut(world, window, KeyCode::KeyY, ButtonState::Pressed);
            return Ok(Some(Step::Materials(materials::Phase::ReleaseBase)));
        }
    };
    Ok(Some(Step::Model(next)))
}

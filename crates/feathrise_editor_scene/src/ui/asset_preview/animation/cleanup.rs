//! 仅在保存或清理请求到达后，分帧核对同源 GLB 草稿及受资源重排影响的数字引用。
use super::path_key;
use crate::{authoring::EditorAuthoringSession, ui::scene_documents::SceneDocuments};
use bevy::prelude::*;
use feathrise_editor_animation_model::resources::{CleanupImpact, CleanupReferences};
use feathrise_editor_preset_workspace::references::{PlacementCursor, PlacementStep, ReferenceDocuments};
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget};
use std::{path::{Path, PathBuf}, sync::{Arc, Weak}};

#[derive(Default)]
pub(super) struct Check {
    review: Weak<CleanupImpact>,
    source: PathBuf,
    scene: Option<SceneId>,
    revision: u64,
    placement_revision: u64,
    parked: Arc<()>,
    last_source_scene: Option<SceneId>,
    cursor: PlacementCursor,
    material: usize,
    draft: Option<String>,
}

pub(super) fn check(mut request: ResMut<CleanupReferences>, mut scan: Local<Check>,
    session: Option<Res<EditorAuthoringSession>>, docs: Option<Res<SceneDocuments>>,
    animation: Option<Res<super::AnimationEditorState>>, documents: Option<Res<super::DocumentState>>) {
    let Some(review) = request.review.upgrade() else { return; };
    if matches!(request.result, Some(Err(_))) { return; }
    let (Some(session), Some(docs)) = (session.as_deref(), docs.as_deref()) else {
        request.result = Some(Err("场景文档未就绪，请重新检查引用".into()));
        return;
    };
    let scene = session.draft.as_ref().map(|d| &d.scene_id);
    if !scan.review.ptr_eq(&request.review) {
        *scan = Check {
            review: request.review.clone(), source: path_key(Path::new(&review.source)),
            scene: scene.cloned(), revision: session.revision, placement_revision: session.placement_structure_revision,
            parked: docs.revision().clone(), ..default()
        };
    }
    // 即使已经允许点击，也在每次历史发布前核对标量和停放身份，绝不再次遍历已检查的前缀。
    if docs.changing() || session.saving || session.source_glb_busy || scan.revision != session.revision
        || scan.placement_revision != session.placement_structure_revision || scan.scene.as_ref() != scene
        || !Arc::ptr_eq(&scan.parked, docs.revision())
    {
        request.result = Some(Err("场景草稿已变化，请重新检查引用".into()));
        return;
    }
    if request.result.is_some() { return; }
    if let Some(gate) = animation.as_deref().and_then(|state| state.cleanup_gate.as_ref())
        .filter(|gate| gate.source_only && Arc::ptr_eq(&gate.impact, &review))
    {
        use feathrise_editor_preset_workspace::references::CHECKS_PER_FRAME;
        let (Some(documents), Some(draft)) = (documents.as_deref(), gate.version.document.upgrade()) else {
            request.result = Some(Err("场景文档未就绪，请重新检查引用".into()));
            return;
        };
        // 只在投递原件保存时按路径查索引。活动场景也计入预算，停放快照换代由上方复核。
        let last = &mut scan.last_source_scene;
        let parked = std::iter::from_fn(move || {
            *last = docs.next_scene(last.as_ref());
            Some(&docs.parked[last.as_ref()?].session)
        });
        let result = super::super::structure_edits::check_glb_write(&gate.path, &review.source,
            Some(draft.source_path()), std::iter::once(session).chain(parked).take(CHECKS_PER_FRAME), documents);
        if result.is_err() || scan.last_source_scene.is_none() { request.result = Some(result); }
        return;
    }
    let Check { cursor, material, source, draft, .. } = &mut *scan;
    let outcome = cursor.advance(session, docs, true, true, |owner, step| {
        let record = match step {
            PlacementStep::Draft(record) | PlacementStep::History(record) => record,
            // 无摆放的场景也可能持有该文件草稿。每个预算单位只核一个路径，含 Windows 大小写别名。
            PlacementStep::End => {
                *draft = owner.next_glb_draft(draft.as_ref());
                let Some(path) = draft.as_deref() else { return Ok(true); };
                if path_key(Path::new(path)) == *source {
                    return Err("请先完成当前源 GLB 的保存或文件操作".into());
                }
                return Ok(false);
            }
            PlacementStep::NextCommand => return Ok(true),
        };
        if path_key(Path::new(&record.asset_path)) != *source { return Ok(true); }
        match check_target(&review, &record.asset_target, material) {
            Ok(done) => Ok(done),
            Err((kind, index)) => {
                let (scene, _) = owner.scene().ok_or("场景草稿已关闭，请重新检查引用")?;
                let user = &record.id;
                Err(if matches!(step, PlacementStep::History(_)) {
                    format!("场景「{scene}」的历史摆放「{user}」仍引用 {kind}[{index}]，不能清理")
                } else {
                    format!("场景「{scene}」的摆放「{user}」仍引用 {kind}[{index}]，不能清理")
                })
            }
        }
    });
    match outcome {
        Ok(false) => {}
        Ok(true) => request.result = Some(Ok(())),
        Err(error) => request.result = Some(Err(error)),
    }
}

/// 整体 Scene0 不引用数组下标。多图元网格每个预算单位只核一个材质槽。
fn check_target(review: &CleanupImpact, target: &ScenePlacementAssetTarget, slot: &mut usize)
    -> Result<bool, (&'static str, u32)> {
    let (mesh, material, more) = match target {
        ScenePlacementAssetTarget::Primitive { mesh, material, .. } => (*mesh, *material, false),
        ScenePlacementAssetTarget::Mesh { mesh, materials, .. } => {
            let slots = materials.as_slice();
            (*mesh, slots.get(*slot).copied().flatten(), review.first_material.is_some() && *slot + 1 < slots.len())
        }
        _ => return Ok(true),
    };
    if review.first_mesh.is_some_and(|first| mesh as usize >= first) { return Err(("meshes", mesh)); }
    if let Some(index) = material && review.first_material.is_some_and(|first| index as usize >= first) {
        return Err(("materials", index));
    }
    *slot = if more { *slot + 1 } else { 0 };
    Ok(!more)
}

#[cfg(test)]
mod regression;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn affected_mesh_and_material_indices_block_cleanup_even_in_late_slots() {
        let impact = CleanupImpact { source: "models/a.glb".into(), first_mesh: Some(2), first_material: Some(4) };
        let mut slot = 0;
        let check = |target: ScenePlacementAssetTarget, slot: &mut usize| check_target(&impact, &target, slot);
        let primitive = |mesh, material| ScenePlacementAssetTarget::Primitive {
            mesh, primitive: 0, material, collision: false,
        };
        assert_eq!(check(ScenePlacementAssetTarget::Scene0, &mut slot), Ok(true));
        assert_eq!(check(primitive(1, Some(3)), &mut slot), Ok(true));
        assert_eq!(check(primitive(2, None), &mut slot), Err(("meshes", 2)));
        assert_eq!(check(primitive(0, Some(5)), &mut slot), Err(("materials", 5)));
        let mesh = ScenePlacementAssetTarget::Mesh {
            mesh: 1, materials: vec![None, Some(3), Some(4)].into(), collision: false,
        };
        assert_eq!(check(mesh.clone(), &mut slot), Ok(false));
        assert_eq!(check(mesh.clone(), &mut slot), Ok(false));
        assert_eq!(check(mesh, &mut slot), Err(("materials", 4)));
    }
}

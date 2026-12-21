//! 已呈现树行冻结完整实例、精确网格或组。

use crate::ui::gltf_browser::mounted::MountedRow;
use super::*;
use crate::{
    authoring::EditorAuthoringSession,
    ui::scene_context_menu::{SceneObjectKey, SceneObjectRow, SceneObjectTarget},
};

pub(crate) fn bind_scene_menu_rows(
    mut commands: Commands,
    editor: Res<crate::resources::SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    browser: Res<EditorGltfBrowserState>,
    objects: Option<Res<crate::ui::scene_objects::SceneObjectState>>,
    rows: Query<(Entity, &SceneEditorGltfBrowserRow, Option<&SceneObjectRow>), Without<SceneTreeRootRow>>,
) {
    let draft = session.draft.as_ref();
    for (entity, row, previous) in &rows {
        let target = (|| {
            if let Some(main_row) = &row.main_glb {
                let draft = super::systems::main_glb_draft(&editor, &session)?;
                // 菜单只接受可编辑片段的稳定 ID，滚动换绑或改名不会把请求交给相邻片段。
                let (key, name) = match main_row {
                    MainSceneGlbRow::Animation { index, id } => {
                        let (_, name) = draft.motion.clip_at(*index).filter(|(current, _)| *current == id)?;
                        (SceneObjectKey::MainSceneAnimation(id.clone()), name)
                    }
                    MainSceneGlbRow::ReadOnlyAnimation(source) => (SceneObjectKey::MainFileAnimation(*source), draft.motion.foreign_clip_by_source(*source)?),
                    _ => return None,
                };
                return Some(SceneObjectTarget {
                    scene_id: draft.scene_id.clone(),
                    revision: session.revision,
                    key,
                    name: name.into(),
                    hidden: false,
                    locked: false,
                    copyable: matches!(main_row, MainSceneGlbRow::Animation { .. }),
                });
            }
            if browser.signature_build.is_some() || browser.entries_build.is_some() {
                return None;
            }
            let index = row.bound_entry(&browser)?;
            let entry = browser.entries.get(index)?;
            let draft = draft?;
            if let EditorGltfBrowserEntryKind::FileContent(file) = &entry.kind
                && file.instance.is_none() && file.current(&browser)
                && file.file.index.get(file.raw)?.kind == content::Kind::LooseNodes
            {
                return Some(SceneObjectTarget {
                    scene_id: draft.scene_id.clone(), revision: session.revision,
                    key: SceneObjectKey::LooseNodes, name: entry.display_name.clone(),
                    hidden: false, locked: false, copyable: false,
                });
            }
            // 材质属于整份文件，没有网格选区。冻结所挂载的版本和实例，不能从当前选中对象反推文件。
            if let EditorGltfBrowserEntryKind::FileContent(file) = &entry.kind
                && file.file.index.get(file.raw)?.kind.is_material() && file.current(&browser)
            {
                let mut placement = None;
                let mut hidden = false;
                let mut locked = false;
                if let Some(id) = &file.instance {
                    let slot = browser.placement_record_index(id, session.placement_structure_revision)?;
                    let record = draft.placements.placements.get(slot).filter(|r| &r.id == id)?;
                    let metadata = crate::ui::scene_objects::effective_metadata(objects.as_deref(), &session, record);
                    (placement, hidden, locked) = (Some(slot), metadata.hidden, metadata.locked);
                }
                return Some(SceneObjectTarget {
                    scene_id: draft.scene_id.clone(), revision: session.revision,
                    key: SceneObjectKey::GlbMaterials { file: file.clone(), placement },
                    name: entry.display_name.clone(), hidden, locked, copyable: false,
                });
            }
            let clip = match &entry.kind {
                EditorGltfBrowserEntryKind::FileContent(file) => file.instance.as_ref().zip(file.file.index.source_clip(file.raw)),
                _ => None,
            };
            if let Some((placement_id, (clip, source))) = clip {
                let index = browser.placement_record_index(placement_id, session.placement_structure_revision)?;
                let record = draft.placements.placements.get(index).filter(|record| &record.id == placement_id)?;
                let metadata = crate::ui::scene_objects::effective_metadata(objects.as_deref(), &session, record);
                return Some(SceneObjectTarget {
                    scene_id: draft.scene_id.clone(), revision: session.revision,
                    key: SceneObjectKey::SourceGlbAnimation { index, id: record.id.clone(), clip },
                    name: if source.name.trim().is_empty() { format!("动画 {}", source.index + 1) } else { source.name.clone() },
                    hidden: metadata.hidden, locked: metadata.locked, copyable: false,
                });
            }
            if let EditorGltfBrowserEntryKind::Group { name, first_member, expandable, .. } = &entry.kind {
                let Some(first_member) = first_member else {
                    // 空组可作为拖放目标，但没有可供聚焦或操作的摆放。
                    return draft.object_folders.contains(name).then(|| SceneObjectTarget {
                        scene_id: draft.scene_id.clone(), revision: session.revision,
                        key: SceneObjectKey::PlacementFolder { empty: !expandable }, name: name.clone(),
                        hidden: false, locked: false, copyable: false,
                    });
                };
                // 整组只提供读操作。首成员加组名校验当前目录身份，展开与收起均使用同一目标。
                let record = draft.placements.placements.get(*first_member)?;
                let signature = browser.signature.get(*first_member)?;
                if !browser.placement_index_ready(session.placement_structure_revision)
                    || record.id != signature.placement_id || !draft.object_folders.contains_member(name, &record.editor.group)
                {
                    return None;
                }
                return Some(SceneObjectTarget {
                    scene_id: draft.scene_id.clone(),
                    revision: session.revision,
                    key: SceneObjectKey::Group { first_member: *first_member, id: record.id.clone() },
                    name: name.clone(),
                    hidden: false,
                    locked: false,
                    copyable: false,
                });
            }
            let (id, mesh, data) = match &entry.kind {
                EditorGltfBrowserEntryKind::Placement { placement_id, .. } => (placement_id.as_str(), None, None),
                EditorGltfBrowserEntryKind::FileContent(file) if file.instance.is_none() => {
                    (file.main_placement_id(&browser)?, None, None)
                }
                EditorGltfBrowserEntryKind::FileContent(file) => {
                    let mesh = entry
                        .selection
                        .as_ref()
                        .filter(|mesh| mesh.valid || mesh.node_index.is_some())?;
                    (mesh.placement_id.as_str(), Some(mesh), file.author_node().is_none().then_some(file))
                }
                _ => return None,
            };
            let index = browser.placement_record_index(id, session.placement_structure_revision)?;
            let record = draft
                .placements
                .placements
                .get(index)
                .filter(|record| record.id == id)?;
            let metadata = crate::ui::scene_objects::effective_metadata(objects.as_deref(), &session, record);
            Some(SceneObjectTarget {
                scene_id: draft.scene_id.clone(),
                revision: session.revision,
                key: if let Some(file) = data {
                    SceneObjectKey::SourceGlbData { index, id: id.to_owned(), file: file.clone() }
                } else {
                    SceneObjectKey::Placement { index, id: id.to_owned(), mesh: mesh.cloned() }
                },
                name: metadata.name.clone(),
                hidden: metadata.hidden,
                locked: metadata.locked,
                copyable: !record
                    .terrain_patch
                    .as_ref()
                    .is_some_and(|patch| patch.sculpted_volume),
            })
        })();
        if previous.is_none_or(|previous| previous.0 != target) {
            commands.entity(entity).insert(SceneObjectRow(target));
        }
    }
}

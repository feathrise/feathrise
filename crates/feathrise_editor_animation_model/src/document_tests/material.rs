//! 历史与场景引用按草稿换代，必须在已挂载真实会话时校验。

use crate::{
    data::{AnimationDocument, ContentItem, ContentKind, MaterialSlot, tests::material::*},
    resources::Edit,
};
use serde_json::json;
use std::sync::{Arc, atomic::AtomicBool};

#[test]
fn material_import_rename_rejects_a_stale_preview_when_cleanup_reuses_a_same_named_slot() {
    use crate::{
        host::AnimationProjectIdentity,
        resources::{AnimationEditorState, Session, StructureOrigin, TransferFile, TransferWork},
    };

    let cancel = AtomicBool::new(false);
    let source = library();
    let wall = MaterialSlot { primitive: 0, ..ROOF };
    let first = import(&inn(true), &source, TILE, ROOF, false).unwrap();
    let mut session = Session::new(import(&first, &source, TILE, wall, false).unwrap());
    let original = session.document.clone();
    let path = original.source_path().to_owned();
    let work = Arc::new(TransferWork {
        project: AnimationProjectIdentity { asset_root: Default::default(), context: None },
        target: TransferFile::capture(1, &path, &session),
        model: (None, None), live_source: None, cancel: Default::default(),
    });
    let preview = |doc: &AnimationDocument, id| {
        let items = [ContentItem { id, ..TILE }, ContentItem { kind: ContentKind::Texture, id: 0 }];
        let rows = doc.preview_content_renames(&items, |item, old| {
            if item.kind == ContentKind::Material { format!("屋顶{old}") } else { "屋顶底色".into() }
        }, &cancel).unwrap();
        assert_eq!(rows[0].old_name, "青瓦");
        assert!(rows.iter().all(|row| row.conflict.is_none()));
        rows
    };
    assert_eq!(original.slot_material(ROOF), Some(Some(2)));
    let rows = preview(&original, 2);
    let renamed = original.rename_content(&rows, &cancel).unwrap();
    let rename_first = renamed.preview_unused_resources(None, &cancel).unwrap().candidate.unwrap();

    // 未用材质 1 消失后，屋顶 2→1、墙面 3→2。旧编号和原名仍同时命中，必须由文档版本挡住。
    let compact = original.preview_unused_resources(None, &cancel).unwrap().candidate.unwrap();
    assert_eq!(compact.slot_material(ROOF), Some(Some(1)));
    assert_eq!(compact.slot_material(wall), Some(Some(2)));
    assert_eq!(compact.material_name(2), Some(rows[0].old_name.as_str()));
    session.document = compact.clone();
    let mut state = AnimationEditorState::default();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), session);
    assert!(state.can_freeze_transfer(&path));
    let token = work.cancel.clone();
    let error = state.queue_local_document_edit(work, StructureOrigin::BatchRename, 1, move |doc| {
        doc.rename_content(&rows, &token).map(|next| Some(Arc::new(next)))
    }).unwrap_err();
    assert!(error.contains("已变化"), "{error}");
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert!(Arc::ptr_eq(&state.current().unwrap().document, &compact));

    // 重新预览只改屋顶及其基础色纹理。整份结果应与先改名再清理一致，分店与墙面均保留原名。
    let fresh = compact.rename_content(&preview(&compact, 1), &cancel).unwrap();
    let bytes = fresh.encode().unwrap();
    assert_eq!(bytes, rename_first.encode().unwrap());
    let saved = AnimationDocument::from_glb_bytes(&path, bytes).unwrap();
    let mut expected = compact.source_structure().json().clone();
    expected["materials"][1]["name"] = json!("屋顶青瓦");
    expected["textures"][0]["name"] = json!("屋顶底色");
    assert_eq!(saved.source_structure().json(), &expected);
    assert_eq!(saved.source_structure().read_buffers().unwrap(), original.source_structure().read_buffers().unwrap());
    assert_eq!(saved.slot_material(MaterialSlot { node: 1, ..ROOF }), Some(Some(0)));
    assert_eq!(original.material_name(2), Some("青瓦"));
    assert_eq!(source.json()["materials"][0]["name"], "青瓦");
}

#[test]
fn material_import_never_uses_an_old_mesh_index_to_claim_another_instance() {
    use crate::resources::{AnimationDocumentVersion, Session, StructureOrigin};
    let mut session = Session::new(inn(true));
    let before = session.document.clone();
    session.material_target = Some((AnimationDocumentVersion::capture(&session), ROOF));
    assert_eq!(session.projected_material_slot(0, 1), Some(ROOF));
    let after = Arc::new(import(&before, &library(), TILE, ROOF, false).unwrap());
    session.history.push(Edit::Structure { before, after: after.clone(), origin: StructureOrigin::MaterialImport });
    session.cursor = 1;
    session.document = after;
    assert_eq!(session.projected_material_slot(0, 1), None);
    session.material_target = Some((AnimationDocumentVersion::capture(&session), ROOF));
    assert_eq!(session.projected_material_slot(1, 1), Some(ROOF));
    assert_eq!(session.projected_material_slot(0, 1), None, "未保存的分店仍使用原网格");
    assert_eq!(session.projected_material_slot(1, 0), None);
    session.material_target = None;
    assert_eq!(session.projected_material_slot(0, 1), None);
    let peer = MaterialSlot { node: 1, ..ROOF };
    session.material_target = Some((AnimationDocumentVersion::capture(&session), peer));
    assert_eq!(session.projected_material_slot(0, 1), Some(peer));
    assert_eq!(session.projected_material_slot(1, 1), None);
}

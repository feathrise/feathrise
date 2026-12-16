//! 主场景内联表面与独立 GLB 共用的单对象表面事务。只在有实际修改时采用转换结果。

use super::{AnimationDocument, GlbStructure, list};
use feathrise_scene_content::{
    read_scene_author_mesh_node, verify_scene_author_geometry_preserved,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

impl GlbStructure {
    pub(super) fn scene_marker(&self) -> Result<Option<usize>, String> {
        let Some(index) = self.scene_index() else { return Ok(None); };
        for root in self.children(super::GlbParent::Scene(index))? {
            if self.node_extra(root.index, "feathrise_scene_id")?.is_some() { return Ok(Some(root.index)); }
        }
        Ok(None)
    }

    /// 公开 SDK 0.3.0 的 geometry_hash 未导出，rebind_scene_native_geometry_hash 只允许几何变化。
    /// 场景动画和表面共用此处的摘要协议。
    /// 按同一场景格式对各字段和实际写出的 BIN（含零填充）流式摘要，随后由 SDK 重新核对所有保留配方。
    pub fn scene_geometry_hash(json: &Value, binary: &[u8]) -> String {
        let mut hash = Sha256::new();
        for key in ["buffers", "bufferViews", "accessors", "meshes", "materials", "textures", "images"] {
            hash.update(json[key].to_string());
        }
        hash.update(binary);
        hash.update(&[0u8; 3][..(4 - binary.len() % 4) % 4]);
        hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// 临时准备可编辑的标准网格。打开 UV 工具、选色、检查期间这份副本没有进入草稿。
    pub fn prepare_surface(&mut self, node: usize) -> Result<(), String> {
        if self.node_extra(node, "feathrise_builtin")?.is_none() { return Ok(()); }
        let Some(record) = read_scene_author_mesh_node(&self.encode()?, node)? else { return Ok(()); };
        let geometry = record.asset_target.editable_geometry().ok_or("场景内置网格无效")?;
        self.set_author_topology(node, &geometry)?;
        self.set_node_extra(node, "feathrise_builtin", None)?;
        self.set_node_extra(node, "feathrise_builtin_mesh", None)?;
        Ok(())
    }

    /// 仅对已核对过的 GLB 表面操作开放材质、图元和图片的增量变化。
    /// 非目标节点和历史资源限定为只读。共享网格须经写时复制，不能改变其他对象。
    pub fn edit_surface_transaction(&self, node: usize, edit: impl FnOnce(&mut Self) -> Result<bool, String>)
        -> Result<Option<Self>, String> {
        let mut next = self.clone();
        next.prepare_surface(node)?;
        if !edit(&mut next)? { return Ok(None); }
        let Some(marker) = self.scene_marker()? else { return Ok(Some(next)); };
        let has_recipe = list(&self.json, "nodes")?.iter().any(|n| n["extras"]["feathrise_builtin"].is_string());
        let trusted = self.node_extra(marker, "feathrise_geometry_hash")? == Some(&Value::String(Self::scene_geometry_hash(&self.json, &self.binary)));
        let mut baseline = self.clone();
        if self.node_extra(node, "feathrise_builtin")?.is_some() && next.node_extra(node, "feathrise_builtin")?.is_none() {
            baseline.set_node_extra(node, "feathrise_builtin", None)?;
            baseline.set_node_extra(node, "feathrise_builtin_mesh", None)?;
        }
        let mut nodes = baseline.json["nodes"].clone();
        let old_mesh = self.node(node)?.mesh.ok_or("当前节点没有网格")?;
        let mesh = next.node(node)?.mesh.ok_or("候选缺少目标网格")?;
        nodes[node]["mesh"] = json!(mesh);
        let old = list(&self.json, "meshes")?;
        let new = list(&next.json, "meshes")?;
        if nodes != next.json["nodes"]
            || (mesh == old_mesh && self.mesh_is_shared(mesh)?)
            || (mesh != old_mesh && mesh != old.len())
            || new.len() != old.len() + usize::from(mesh != old_mesh)
            || old.iter().enumerate().any(|(i, item)| i != mesh && item != &new[i]) {
            return Err("表面操作改变了无关的网格或摆放".into());
        }
        self.verify_surface_assets(&next, old_mesh)?;
        // 外部改动已使配方失效时，仍检查写入范围，但不以新摘要认领过期配方。
        if trusted || !has_recipe {
            let hash = Self::scene_geometry_hash(&next.json, &next.binary);
            next.set_node_extra(marker, "feathrise_geometry_hash", Some(Value::String(hash)))?;
        }
        verify_scene_author_geometry_preserved(&baseline.encode()?, &next.encode()?)?;
        Ok(Some(next))
    }
}

impl AnimationDocument {
    /// 主场景直接编辑和资产标签均走同一表面事务，后者再把结果合回原动画文档。
    /// 含内置配方的资产预览和确认须走同一转换与校验流程，预览仅消费返回的候选。
    pub fn edit_surface_if_changed(&self, node: usize,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<Self>, String> {
        let Some(next) = self.inspect_structure(|draft| draft.edit_surface_transaction(node, edit))?
            else { return Ok(None); };
        self.rebase_structure(next.encode()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{MeshSurfaceEdit, verify_scene_document_mesh_node_edit_base};
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset, read_scene_placements, write_scene_placements_glb};

    fn authored() -> (AnimationDocument, ScenePlacementsAsset) {
        let placements = ["box", "other"].into_iter().map(|id| json!({
            "id": id, "asset_target": {"kind":"cuboid","size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128],"roughness_milli":500,"collision":true},
            "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]
        })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-uv", "placements":placements
        })).unwrap();
        let mut bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        bytes.extend_from_slice(&4_u32.to_le_bytes());
        bytes.extend_from_slice(b"EXT1abcd");
        let len = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&len.to_le_bytes());
        (AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), bytes).unwrap(), scene)
    }

    #[test]
    fn clean_unused_materials_updates_only_a_trusted_scene_hash() {
        let (doc, scene) = authored();
        let mut glb = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
        let marker = glb.scene_marker().unwrap().unwrap();
        glb.json["materials"].as_array_mut().unwrap().insert(0, json!({"name":"闲置"}));
        for mesh in glb.json["meshes"].as_array_mut().unwrap() {
            let original = mesh["primitives"][0]["material"].as_u64().unwrap();
            mesh["primitives"][0]["material"] = json!(original + 1);
        }
        let mut stale = glb.clone();
        stale.set_node_extra(marker, "feathrise_geometry_hash", Some(json!("过期"))).unwrap();
        assert_eq!(stale.clean_unused_materials().unwrap(), 1);
        assert_eq!(stale.node_extra(marker, "feathrise_geometry_hash").unwrap(), Some(&json!("过期")));
        let hash = GlbStructure::scene_geometry_hash(&glb.json, &glb.binary);
        glb.set_node_extra(marker, "feathrise_geometry_hash", Some(json!(hash))).unwrap();
        assert_eq!(glb.clean_unused_materials().unwrap(), 1);
        let bytes = glb.encode().unwrap();
        assert_eq!(read_scene_placements(&bytes, "scene.glb").unwrap().placements, scene.placements);
        assert!(bytes.ends_with(b"EXT1abcd"));
    }

    #[test]
    fn mesh_modifiers_share_builtin_conversion_and_keep_other_scene_recipes() {
        use crate::data::{MeshModifierEdit, MeshModifiers, PrimitivePositionEdit, PrimitivePositionTransform};
        use bevy::prelude::{Mat3, Vec3};
        let (document, scene) = authored();
        let options = MeshModifiers { subdivisions: 1, ..Default::default() };
        let change = |doc: &AnimationDocument, edit| doc.edit_surface_if_changed(1, |draft| {
            let mesh = draft.node(1)?.mesh.unwrap();
            draft.edit_mesh_modifiers(1, mesh, edit, |draft, mesh, _| {
                // 只验证事务。使用真实位置变形替代场景层的求值器，所有拆分角同时移动。
                let (old, indices) = draft.primitive_geometry(1, 0)?;
                let moved = old.iter().map(|&p| p + Vec3::X).collect::<Vec<_>>();
                let affected = (0..old.len() as u32).collect::<Vec<_>>();
                draft.replace_mesh_positions_transformed(1, mesh, &[PrimitivePositionEdit {
                    primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &moved,
                }], &[PrimitivePositionTransform {
                    primitive: 0, local_linear: Mat3::IDENTITY, affected: &affected, mirrored: &[], weighted: &[],
                }])?;
                Ok(())
            })
        }).unwrap().unwrap();
        let shown = change(&document, MeshModifierEdit::Set(options));
        let restored = change(&shown, MeshModifierEdit::Remove);
        for (doc, settings) in [(&shown, Some(options)), (&restored, None)] {
            let bytes = doc.encode().unwrap();
            let after = read_scene_placements(&bytes, "scene.glb").unwrap();
            assert_eq!(after.placements[1], scene.placements[1]);
            assert_eq!(after.placements[0].id, scene.placements[0].id);
            assert!(doc.scene_author_mesh_node(1).unwrap().is_none());
            let glb = GlbStructure::from_bytes(&bytes).unwrap();
            assert_eq!(glb.mesh_modifiers(1).unwrap(), settings);
            let mesh = glb.node(1).unwrap().mesh.unwrap();
            let parts = [glb.primitive_geometry(1, 0).unwrap()];
            let editing = glb.mesh_editing_data(mesh, &parts, &std::sync::atomic::AtomicBool::new(false)).unwrap();
            assert!(!editing.stale && !editing.modifiers_stale && editing.faces.len() == 6);
        }
    }

    #[test]
    fn scene_surface_first_edit_is_atomic_preserves_shared_recipe_and_polygon() {
        let (document, scene) = authored();
        let choice = [(0, 0), (0, 1)];
        let apply = |edit| document.edit_surface_if_changed(1, |draft| {
            let mesh = draft.node(1)?.mesh.unwrap();
            draft.edit_mesh_surface(1, mesh, &choice, edit)
        });
        assert!(apply(MeshSurfaceEdit::Assign(0)).unwrap().is_none());
        assert!(document.scene_author_mesh_node(1).unwrap().is_some());
        let after = apply(MeshSurfaceEdit::Create { color: [1., 0., 0., 1.], image: None }).unwrap().unwrap();
        verify_scene_document_mesh_node_edit_base(&after, 1).unwrap();
        assert!(verify_scene_document_mesh_node_edit_base(&after, 2).is_err());
        assert!(after.scene_author_mesh_node(1).unwrap().is_none());
        let bytes = after.encode().unwrap();
        assert!(bytes.ends_with(b"EXT1abcd"));
        let reopened = read_scene_placements(&bytes, "scene.glb").unwrap();
        assert_eq!(reopened.placements[1], scene.placements[1]);
        assert_eq!(reopened.placements[0].id, scene.placements[0].id);
        let glb = GlbStructure::from_bytes(&bytes).unwrap();
        assert_ne!(glb.node(1).unwrap().mesh, glb.node(2).unwrap().mesh);
        let mesh = glb.node(1).unwrap().mesh.unwrap();
        assert_eq!(glb.primitive_geometry(1, 1).unwrap().1.len(), 6);
        assert_eq!(glb.primitive_geometry(1, 0).unwrap().1.len(), 30);
        assert_eq!(glb.json["meshes"][mesh]["extras"]["feathriseTopology"]["faces"].as_array().unwrap().len(), 6);
        let unwrapped = after.edit_surface_if_changed(1, |next| next.edit_mesh_surface(1, mesh,
            &[(1, 0), (1, 1)], MeshSurfaceEdit::Unwrap)).unwrap().unwrap();
        let renamed = unwrapped.edit_structure(|next| next.rename_node(1, "新名字")).unwrap();
        let saved = renamed.encode().unwrap();
        assert_eq!(read_scene_placements(&saved, "scene.glb").unwrap().placements[1], scene.placements[1]);
        assert!(GlbStructure::from_bytes(&saved).unwrap().primitive_uv(1, 1).unwrap().is_some());
        assert_eq!(renamed.disk_bytes(), document.disk_bytes());
    }
}

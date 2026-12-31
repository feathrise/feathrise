//! 主场景与独立 GLB 共用的单对象事务及作者配方摘要。只在有实际修改时采用转换结果。

use super::{AnimationDocument, GlbStructure, list};
use feathrise_scene_glb::{
    read_scene_author_mesh_node, verify_scene_author_geometry_preserved,
};
use serde_json::{Value, json};

impl GlbStructure {
    /// 只有带作者根的场景需要走 SDK 的整份配方核验。
    pub fn has_scene_marker(&self) -> Result<bool, String> {
        Ok(self.scene_marker()?.is_some())
    }

    pub(super) fn scene_marker(&self) -> Result<Option<usize>, String> {
        let Some(index) = self.scene_index() else { return Ok(None); };
        let mut marker = None;
        for root in self.children(super::GlbParent::Scene(index))? {
            if self.node_extra(root.index, "feathrise_scene_id")?.is_some()
                && marker.replace(root.index).is_some() { return Err("场景 GLB 包含多个作者根".into()); }
        }
        Ok(marker)
    }

    /// 连续 BIN 和追加的几何块共用 SDK 的场景摘要。只在流末尾补齐，不拼接完整缓冲。
    pub fn scene_geometry_hash(json: &Value, binary: &[u8]) -> String {
        feathrise_scene_glb::scene_geometry_hash(json, [binary])
    }

    pub(super) fn geometry_hash(&self) -> String {
        feathrise_scene_glb::scene_geometry_hash(&self.json, self.binary_parts())
    }

    /// 目录、动作和模型事务均对同一份冻结几何核验场景根摘要。
    pub fn trusted_geometry(&self, marker: usize) -> Result<bool, String> {
        let Some(expected) = self.node_extra(marker, "feathrise_geometry_hash")?.and_then(Value::as_str)
            else { return Ok(false); };
        if expected == self.geometry_hash() { return Ok(true); }
        // 标准 PBR 可单独更改。仅在摘要过期时，按 SDK 同一规则逐角复核所有创建配方。
        feathrise_scene_glb::scene_has_verified_author_geometry(&self.json, &self.complete_binary())
    }

    /// 与 SDK 的原生节点重绑采用同一摘要和单内嵌缓冲约束。外部已改变的配方始终保持失效。
    /// 调用方还须核验追加范围、共享网格和其他节点，文件交接时由 SDK 复读全部保留配方。
    pub(super) fn native_scene_hash(&self, next: &Self, node: usize) -> Result<Option<(usize, Value)>, String> {
        let Some(marker) = self.scene_marker()? else { return Ok(None); };
        if !self.trusted_geometry(marker)? { return Ok(None); }
        let target = &self.json["nodes"][node];
        if target["extras"]["feathrise_builtin"].is_string()
            && target["extras"]["feathrise_builtin_mesh"] == target["mesh"] {
            return Err("此节点使用场景作者网格，请保留作者配方进行编辑".into());
        }
        let buffers = list(&next.json, "buffers")?;
        if buffers.len() != 1 || buffers[0].get("uri").is_some()
            || buffers[0]["byteLength"].as_u64() != Some(next.binary_len().next_multiple_of(4) as u64) {
            return Err("场景原生网格需要与 BIN 一致的内嵌缓冲".into());
        }
        Ok(Some((marker, Value::String(next.geometry_hash()))))
    }

    /// 【功能设计】先验证原生节点的追加式几何变化，再更新关联配方摘要。
    /// 连续手势和画布使用同一份结构，无需为核验主场景而往返编码两份文件。
    pub fn finish_mesh_geometry_change(&self, next: &mut Self, node: usize) -> Result<(), String> {
        self.verify_mesh_geometry_change(next, node)?;
        if let Some((marker, hash)) = self.native_scene_hash(next, node)? {
            next.set_node_extra(marker, "feathrise_geometry_hash", Some(hash))?;
        }
        Ok(())
    }

    /// 临时准备可编辑的标准网格。打开 UV 工具、选色、检查期间这份副本没有进入草稿。
    pub fn prepare_surface(&mut self, node: usize) -> Result<(), String> {
        if self.node_extra(node, "feathrise_builtin")?.is_none() { return Ok(()); }
        let Some(record) = read_scene_author_mesh_node(&self.encode()?, node)? else { return Ok(()); };
        self.expand_author_mesh(node, &record)
    }

    pub(super) fn expand_author_mesh(&mut self, node: usize, record: &feathrise_scene_content::ScenePlacementRecord)
        -> Result<(), String> {
        let geometry = record.asset_target.editable_geometry().ok_or("场景内置网格无效")?;
        self.set_author_topology(node, &geometry)?;
        self.clear_creation_parameters(node)
    }

    /// 与 Blender 写回一致。停用的配方只作为编辑来源留存，禁止同时驱动标准网格。
    fn clear_creation_parameters(&mut self, node: usize) -> Result<(), String> {
        if self.node_extra(node, "feathrise_builtin_source")?.is_some() {
            return Err("目标已有内置网格来源，不能覆盖原配方".into());
        }
        let source = self.node_extra(node, "feathrise_builtin")?.cloned();
        self.set_node_extra(node, "feathrise_builtin_source", source)?;
        self.set_node_extra(node, "feathrise_builtin", None)?;
        self.set_node_extra(node, "feathrise_builtin_mesh", None)
    }

    pub(super) fn conversion_baseline(&self, next: &Self, node: usize) -> Result<Option<Self>, String> {
        if self.node_extra(node, "feathrise_builtin")?.is_none() || next.node_extra(node, "feathrise_builtin")?.is_some() {
            return Ok(None);
        }
        if read_scene_author_mesh_node(&self.encode()?, node)?.is_none() {
            return Err("创建参数已失效，不能确认网格转换".into());
        }
        let mut baseline = self.clone();
        baseline.clear_creation_parameters(node)?;
        Ok(Some(baseline))
    }

    /// 仅对已核对过的 GLB 表面操作开放材质、图元和图片的增量变化。
    /// 非目标节点和历史资源限定为只读。共享网格须经写时复制，不能改变其他对象。
    pub fn edit_surface_transaction(&self, node: usize, edit: impl FnOnce(&mut Self) -> Result<bool, String>)
        -> Result<Option<Self>, String> {
        let mut next = self.clone();
        next.prepare_surface(node)?;
        if !edit(&mut next)? { return Ok(None); }
        self.finish_surface(node, &mut next, |_| Ok(()))?;
        Ok(Some(next))
    }

    /// 先验证当前网格与追加的属性数据，再挂接分离出的同级节点或移除被合并的节点。
    /// 对象级编辑不能借新增节点绕过其他已有网格的写时复制与配方保护。
    pub(super) fn finish_surface(&self, node: usize, next: &mut Self,
        commit_nodes: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<(), String> {
        let Some(marker) = self.scene_marker()? else { return commit_nodes(next); };
        let has_recipe = list(&self.json, "nodes")?.iter().any(|n| n["extras"]["feathrise_builtin"].is_string());
        let converted = self.conversion_baseline(next, node)?;
        let baseline = converted.as_ref().unwrap_or(self);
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
        self.verify_surface_assets(next, old_mesh)?;
        commit_nodes(next)?;
        // 外部改动已使配方失效时，仍检查写入范围，但不以新摘要认领过期配方。
        if !has_recipe || self.trusted_geometry(marker)? {
            let hash = next.geometry_hash();
            next.set_node_extra(marker, "feathrise_geometry_hash", Some(Value::String(hash)))?;
        }
        verify_scene_author_geometry_preserved(&baseline.encode()?, &next.encode()?)?;
        Ok(())
    }
}

impl AnimationDocument {
    /// 主场景直接编辑和资产标签均走同一表面事务，后者再把结果合回原动画文档。
    /// 含内置配方的资产预览和确认须走同一转换与校验流程，预览仅消费返回的候选。
    pub fn edit_surface_if_changed(&self, node: usize,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String>) -> Result<Option<Self>, String> {
        let Some(next) = self.inspect_structure(|draft| draft.edit_surface_transaction(node, edit))?
            else { return Ok(None); };
        self.adopt_structure(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::MeshSurfaceEdit;
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset};
    use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};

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
    fn native_geometry_keeps_other_author_recipes_without_reviving_stale_ones() {
        use crate::data::PrimitivePositionEdit;
        use bevy::prelude::Vec3;
        let (doc, scene) = authored();
        let mut original = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
        let move_node = |before: &GlbStructure, node| {
            let mesh = before.node(node).unwrap().mesh.unwrap();
            let (positions, indices) = before.primitive_geometry(node, 0).unwrap();
            let moved: Vec<_> = positions.iter().map(|&p| p + Vec3::X).collect();
            let mut next = before.clone();
            assert!(next.replace_mesh_positions(node, mesh, &[PrimitivePositionEdit {
                primitive: 0, expected_positions: &positions, expected_indices: &indices, positions: &moved,
            }]).unwrap());
            next
        };
        assert!(original.finish_mesh_geometry_change(&mut move_node(&original, 1), 1).is_err());
        original.set_node_extra(1, "feathrise_builtin", None).unwrap();
        original.set_node_extra(1, "feathrise_builtin_mesh", None).unwrap();
        let mut next = move_node(&original, 1);
        let mut unrelated = next.clone();
        unrelated.rename_node(2, "不应采用").unwrap();
        assert!(original.finish_mesh_geometry_change(&mut unrelated, 1).is_err());
        original.finish_mesh_geometry_change(&mut next, 1).unwrap();
        assert!(next.binary_parts().count() > 1, "实际改点应产生追加几何块");
        assert_eq!(next.geometry_hash(), GlbStructure::scene_geometry_hash(&next.json, &next.complete_binary()));
        let bytes = next.encode().unwrap();
        verify_scene_author_geometry_preserved(&original.encode().unwrap(), &bytes).unwrap();
        assert_eq!(read_scene_placements(&bytes, "scene.glb").unwrap().placements[1], scene.placements[1]);
        assert!(bytes.ends_with(b"EXT1abcd"));

        let marker = original.scene_marker().unwrap().unwrap();
        original.set_node_extra(marker, "feathrise_geometry_hash", Some(json!("过期"))).unwrap();
        let mut stale = move_node(&original, 1);
        original.finish_mesh_geometry_change(&mut stale, 1).unwrap();
        assert_eq!(stale.node_extra(marker, "feathrise_geometry_hash").unwrap(), Some(&json!("过期")));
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
        assert!(after.scene_author_mesh_node(2).unwrap().is_some());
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

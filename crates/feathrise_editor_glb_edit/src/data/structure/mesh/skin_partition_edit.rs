//! 在原 GLB 的私有草稿中展开指定作者网格或整套骨架，重分片并通过回读前不发布。
use super::{AppendBuffer, GlbSkinParts, GlbStructure, active, index_field, json, metadata};
use std::sync::atomic::AtomicBool;

impl GlbStructure {
    /// 拓扑修改只展开当前对象。骨架修改影响共享关节，必须先解除全部物理片的绑定。
    /// 所有旧宽权重仍借自冻结来源，不能从历史 JOINTS_0 反推，也不能拿局部关节号当作者槽。
    pub fn edit_partition_sources(
        &mut self, node: Option<usize>, cancel: &AtomicBool,
        edit: impl FnOnce(&mut Self) -> Result<(), String>,
        rebuild: impl FnOnce(&Self, &GlbSkinParts<'_>, &mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let previous = self.author_skin_parts(cancel)?;
        let selected = |root: usize| node.is_none_or(|n| n == root);
        let first = previous.nodes.keys().copied().find(|&n| selected(n))
            .ok_or("未找到需要更新的作者分片")?;
        let mut writer = metadata::Writer::from_verified(self)?;
        writer.protect_retired_extras(&self.json, previous.nodes.keys().copied().filter(|&n| selected(n)), cancel)?;
        let mut json = self.json.clone();
        for (&root, group) in &previous.nodes {
            active(cancel)?;
            if !selected(root) { continue; }
            writer.restore_node(&mut json, root, group.mesh, group.skin)?;
        }
        let tail = writer.reclaim(&mut json, self.binary_len(), cancel)?;
        let mut output = AppendBuffer::from_structure(self, &json, Some(cancel))?;
        output.bytes.truncate(tail);
        let mut draft = writer.finish(self, json, output, cancel)?;
        if node.is_none() {
            // 只有作者 skin 参与关节与逆绑定编辑。旧窄权重可能缺失或已经过时，禁止用它迁移槽号。
            for &root in previous.nodes.keys() {
                draft.json["nodes"][root].as_object_mut().ok_or("无效作者节点")?.remove("skin");
            }
        }
        if let Some((marker, hash)) = self.native_scene_hash(&draft, first)? {
            draft.set_node_extra(marker, "feathrise_geometry_hash", Some(hash))?;
        }
        edit(&mut draft)?;
        if node.is_none() {
            for (&root, group) in &previous.nodes {
                let obj = &mut draft.json["nodes"][root];
                if index_field(obj, "mesh")? != group.mesh || obj.get("skin").is_some() {
                    return Err("编辑骨架时不能替换分片作者网格或绑定".into());
                }
                obj["skin"] = json!(group.skin);
            }
        }
        active(cancel)?;
        rebuild(self, &previous, &mut draft)?;
        let current = draft.author_skin_parts(cancel)?;
        if !current.nodes.keys().eq(previous.nodes.keys()) {
            return Err("重建后的蒙皮作者集合已变化".into());
        }
        if let Some((marker, hash)) = self.native_scene_hash(&draft, first)? {
            draft.set_node_extra(marker, "feathrise_geometry_hash", Some(hash))?;
        }
        active(cancel)?;
        *self = draft;
        Ok(())
    }
}

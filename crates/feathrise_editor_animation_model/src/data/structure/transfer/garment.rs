//! 单个服装网格的静置副本。使用普通 GLB 迁移的依赖重排和调权的追加式编码。

use super::*;
use std::{path::Path, sync::atomic::AtomicBool};

impl GlbStructure {
    /// 只复制网格及依赖。原骨架、子节点和动作留在来源，服装使用目标身体的关节节点。
    pub fn copy_bound_garment(&mut self, source: &Self, node: usize, scene: usize, skin: usize, inverses: Option<&[Mat4]>,
        rows: &[Vec<u8>], root: &Path, cancel: &AtomicBool) -> Result<(), String>
    {
        let original = object_at(&source.json, "nodes", node)?;
        let mesh_index = index_field(original, "mesh")?;
        let mut mesh = object_at(&source.json, "meshes", mesh_index)?.clone();
        if mesh["extras"].get(mesh::modifiers::KEY).is_some() {
            return Err("请先在服装网格上应用修改器，避免切回未绑定的基础网格".into());
        }
        let primitives = mesh["primitives"].as_array_mut().ok_or("服装网格没有图元")?;
        if rows.is_empty() || rows.len() != primitives.len() { return Err("服装图元与权重不匹配".into()); }
        for (primitive, weights) in primitives.iter_mut().zip(rows) {
            if primitive.get("mode").map(index_value).transpose()?.unwrap_or(4) != 4 {
                return Err("权重编辑只支持三角形蒙皮图元，请先将服装三角化".into());
            }
            let attributes = primitive["attributes"].as_object_mut().ok_or("服装缺少顶点属性")?;
            let position = index_value(attributes.get("POSITION").ok_or("服装缺少顶点位置")?)?;
            let count = index_field(object_at(&source.json, "accessors", position)?, "count")?;
            if count.checked_mul(24) != Some(weights.len()) { return Err("服装顶点与权重数量不符".into()); }
            attributes.retain(|key, _| !key.starts_with("JOINTS_") && !key.starts_with("WEIGHTS_"));
        }
        // 衣物必须与采样身体的关节在同一场景，不能按默认场景或固定槽号选择挂载点。
        let parent = GlbParent::Scene(scene);
        let name = self.new_mesh_name(parent, &source.node(node)?.name)?;
        let mut draft = self.json.clone();
        let mut output = AppendBuffer::from_structure(self, &draft, Some(cancel))?;
        let buffers = source.read_buffers()?;
        let mut copier = Copier {
            source: &source.json, buffers: &buffers, draft: &mut draft, output: &mut output.bytes,
            indices: HashMap::new(), extensions: BTreeSet::new(), external: &source.external, external_root: Some(root),
        };
        copier.check_extensions(original, &[])?;
        copier.check_extensions(&mesh, &[])?;
        copier.copy_mesh(&mut mesh)?;
        copier.publish_extensions()?;
        // 最后一项可能是奇数字节的图片或索引。后续 FLOAT 权重与 MAT4 都要求四字节对齐。
        output.bytes.resize(output.bytes.len().next_multiple_of(4), 0);
        for (primitive, bytes) in rows.iter().enumerate() {
            let (joints, weights) = weights::append_weight_set(&mut draft, &mut output, bytes, bytes.len() / 24, cancel)?;
            let attributes = &mut mesh["primitives"][primitive]["attributes"];
            attributes["JOINTS_0"] = json!(joints);
            attributes["WEIGHTS_0"] = json!(weights);
        }
        let body_skin = object_at(&self.json, "skins", skin)?;
        let skin = if let Some(inverses) = inverses {
            if inverses.len() != list(body_skin, "joints")?.len() { return Err("目标骨架已变化".into()); }
            let mut binding = json!({"joints": body_skin["joints"]});
            if let Some(skeleton) = body_skin.get("skeleton") { binding["skeleton"] = skeleton.clone(); }
            binding["inverseBindMatrices"] = weights::append_inverses(&mut draft, &mut output, None, inverses.iter().copied(), cancel)?;
            let index = list(&draft, "skins")?.len();
            push(&mut draft, "skins", binding);
            index
        } else { skin };
        let mut copy = json!({"name":name, "mesh": list(&draft, "meshes")?.len(), "skin":skin});
        if let Some(values) = original.get("weights") { copy["weights"] = values.clone(); }
        let inserted = list(&draft, "nodes")?.len();
        push(&mut draft, "meshes", mesh);
        push(&mut draft, "nodes", copy);
        attach(&mut draft, parent, inserted);
        weights::active(cancel)?;
        self.adopt_output(draft, output)
    }
}

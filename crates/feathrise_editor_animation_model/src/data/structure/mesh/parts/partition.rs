//! 分离与布尔裁剪共用图元重排。整块迁移复用访问器，部分迁移沿用逐面材质的角复制。
use super::*;
use super::super::surface::assignment::append_triangles;

struct Part {
    primitive: Value,
    faces: Vec<EditFace>,
    seams: Vec<usize>,
}

impl Part {
    fn new(primitive: Value) -> Self {
        Self { primitive, faces: Vec::new(), seams: Vec::new() }
    }
}

impl GlbStructure {
    fn mesh_parts(&self, node: usize) -> Result<Vec<Part>, String> {
        let index = self.node(node)?.mesh.ok_or("目标网格不存在")?;
        let mut parts: Vec<_> = list(&self.json["meshes"][index], "primitives")?
            .iter().cloned().map(Part::new).collect();
        for face in self.checked_faces(index)? { parts[face.primitive].faces.push(face); }
        for (p, c) in self.uv_seams(node)? { parts[p].seams.push(c); }
        Ok(parts)
    }

    fn publish_parts(&mut self, node: usize, parts: Vec<Part>, cancel: Option<&AtomicBool>)
        -> Result<(), String> {
        let index = self.node(node)?.mesh.ok_or("目标网格不存在")?;
        let mut mesh = self.json["meshes"][index].clone();
        let mut faces = Vec::new();
        let mut seams = Vec::new();
        let mut primitives = Vec::with_capacity(parts.len());
        for (p, mut part) in parts.into_iter().enumerate() {
            check_cancel(cancel)?;
            for face in &mut part.faces { face.primitive = p; }
            primitives.push(part.primitive);
            faces.extend(part.faces);
            seams.extend(part.seams.into_iter().map(|c| (p, c)));
        }
        mesh["primitives"] = Value::Array(primitives);
        let shared = self.mesh_is_shared(index)?;
        publish_node_mesh(&mut self.json, node, index, mesh, shared)?;
        self.set_edit_faces_checked(node, &faces, cancel)?;
        self.replace_uv_seams(node, &seams)?;
        Ok(())
    }

    /// 布尔运算完全消去的图元不能保留空索引。压缩槽位时一并重排面和缝的来源。
    pub fn retain_mesh_primitives(&mut self, node: usize, kept: &[usize]) -> Result<(), String> {
        let parts = self.mesh_parts(node)?;
        if kept.is_empty() { return Err("运算结果没有可保留的面".into()); }
        if kept.windows(2).any(|w| w[0] >= w[1]) || kept.last().is_some_and(|&p| p >= parts.len()) {
            return Err("保留图元的编号无效或顺序已变化".into());
        }
        if kept.len() == parts.len() { return Ok(()); }
        let mut next = self.clone();
        let parts = parts.into_iter().enumerate()
            .filter_map(|(p, part)| kept.binary_search(&p).is_ok().then_some(part)).collect();
        next.publish_parts(node, parts, None)?;
        *self = next;
        Ok(())
    }

    /// 保留原位置和父级。仅复制形状和碰撞属性，不克隆原摆放的 ID、组件或子树。
    fn append_sibling(&mut self, node: usize, parent: GlbParent, parts: Vec<Part>, cancel: &AtomicBool)
        -> Result<(), String> {
        let name = self.new_mesh_name(parent, &format!("{} 分离", self.node(node)?.name))?;
        let mesh = list(&self.json, "meshes")?.len();
        let nodes = list(&self.json, "nodes")?;
        let index = nodes.len();
        let mut sibling = json!({"name":name,"mesh":mesh});
        for field in ["translation", "rotation", "scale", "matrix"] {
            if let Some(value) = nodes[node].get(field) { sibling[field] = value.clone(); }
        }
        for field in ["feathrise_collision", "feathrise_mesh_properties"] {
            if let Some(value) = nodes[node]["extras"].get(field) { sibling["extras"][field] = value.clone(); }
        }
        if self.has_scene_marker()? {
            let ids: HashSet<_> = nodes.iter().filter_map(|n| n["extras"]["feathrise_id"].as_str()).collect();
            let id = (index..).map(|i| format!("mesh-part-{i}")).find(|id| !ids.contains(id.as_str()))
                .ok_or("无法为新对象分配标识")?;
            sibling["extras"]["feathrise_id"] = json!(id);
        }
        push(&mut self.json, "meshes", json!({"name":name}));
        push(&mut self.json, "nodes", sibling);
        attach(&mut self.json, parent, index);
        self.publish_parts(index, parts, Some(cancel))
    }

    /// 按完整编辑面分离。输入地址与 UV、分材质相同，部分多边面和全选都不能产生空壳。
    pub fn separate_mesh_faces(&self, node: usize, triangles: &[(usize, usize)], cancel: &AtomicBool)
        -> Result<Self, String> {
        check_cancel(Some(cancel))?;
        if triangles.is_empty() { return Err("请先选择要分离的面".into()); }
        self.check_part_node(node)?;
        check_static_ancestors(&self.json, [node]).map_err(|_| "网格含有变换动画，无法安全分离")?;
        let tree = Hierarchy::read(&self.json)?;
        let parent = tree.parent(node)?;
        tree.lineage(parent)?;
        let mut next = self.clone();
        next.prepare_surface(node)?;
        let parts = next.mesh_parts(node)?;
        let mut chosen = vec![HashSet::new(); parts.len()];
        for (i, &(p, t)) in triangles.iter().enumerate() {
            if i % 4096 == 0 { check_cancel(Some(cancel))?; }
            chosen.get_mut(p).ok_or("所选图元已变化")?.insert(t);
        }
        let mut pending = None;
        let mut kept = Vec::new();
        let mut separated = Vec::new();
        for (p, (part, selected)) in parts.into_iter().zip(chosen).enumerate() {
            check_cancel(Some(cancel))?;
            if selected.is_empty() { kept.push(part); continue; }
            let (_, corners) = next.primitive_geometry_cancellable(node, p, cancel)?;
            let count = corners.len() / 3;
            if selected.iter().any(|&t| t >= count) { return Err("所选三角面已变化".into()); }
            if selected.len() == count { separated.push(part); continue; }
            for face in &part.faces {
                let first = selected.contains(&face.triangles[0]);
                if face.triangles.iter().any(|t| selected.contains(t) != first) {
                    return Err("请完整选择要分离的多边面".into());
                }
            }
            // 只有跨图元内部切分时才需要重新编码属性，整图元迁移只改引用。
            let (draft, output) = match pending.as_mut() {
                Some(data) => data,
                None => pending.insert((next.json.clone(), AppendBuffer::from_structure(&next, &next.json, Some(cancel))?)),
            };
            // 两侧独立压缩角表，分离后即使共享原网格，任意一侧也没有另一侧的孤立顶点。
            for (picked, destination) in [(false, &mut kept), (true, &mut separated)] {
                let mut remap = vec![None; count];
                let mut indices = Vec::new();
                let mut vertex_count = 0;
                let vertices = append_triangles(&corners, &mut indices, &mut vertex_count, cancel, |t, new| {
                    if selected.contains(&t) != picked { return false; }
                    remap[t] = Some(new);
                    true
                })?;
                let mut piece = Part::new(part.primitive.clone());
                next.copy_parts(draft, &mut output.bytes, &mut piece.primitive,
                    &[(&part.primitive, &vertices)], &indices, |_, _| false, cancel)?;
                let corner = |c: usize| remap[c / 3].map(|t| 3 * t + c % 3);
                piece.seams.extend(part.seams.iter().filter_map(|&c| corner(c)));
                for face in &part.faces {
                    if remap[face.triangles[0]].is_none() { continue; }
                    piece.faces.push(EditFace {
                        primitive: p,
                        triangles: face.triangles.iter().map(|&t| remap[t].expect("完整多边面")).collect(),
                        boundary: face.boundary.iter().map(|&c| corner(c).expect("完整多边面")).collect(),
                    });
                }
                destination.push(piece);
            }
        }
        if kept.is_empty() { return Err("请给原对象至少保留一个面".into()); }
        if let Some((draft, output)) = pending { next.adopt_output(draft, output)?; }
        next.publish_parts(node, kept, Some(cancel))?;
        self.finish_surface(node, &mut next,
            |glb| glb.append_sibling(node, parent, separated, cancel))?;
        check_cancel(Some(cancel))?;
        Ok(next)
    }
}

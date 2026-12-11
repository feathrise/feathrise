//! 绘制和 GLB 输出共用关节调色板；作者节点、图元及顶点身份始终保留。

use bevy::mesh::Indices;
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, sync::atomic::{AtomicBool, Ordering}};

/// 由调用方明确声明拓扑和重启值，不把不支持的 GLB 模式静默当作三角形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topology { Points, Lines, LineStrip, LineLoop, Triangles, TriangleStrip, TriangleFan }

pub struct PrimitiveInput<'a> {
    pub source: usize,
    pub topology: Topology,
    pub vertex_count: usize,
    pub indices: Option<&'a Indices>,
    pub restart: Option<u32>,
    /// JOINTS_0、JOINTS_1 等所有实际槽按原顺序摊平。
    pub slots_per_vertex: usize,
}

pub struct PaletteDraw {
    pub source_primitive: usize,
    /// 条带、闭环和扇形均展开为同向点、线或三角形列表。
    pub topology: Topology,
    pub slots_per_vertex: usize,
    pub vertices: Vec<u32>,
    pub indices: Vec<u32>,
    pub primitives: Vec<usize>,
    /// 局部槽到原作者关节，未改写源 skin。
    pub joints: Vec<usize>,
    /// 按局部顶点和其全部影响槽依次排列。
    pub local_joints: Vec<u16>,
}

pub struct PaletteProjection { pub draws: Vec<PaletteDraw> }

/// 保留所有作者关节；只有实际非零影响无法直接编码时才重排，超出一组时交给公共分片。
pub enum AuthorOrder {
    Original,
    Reordered { order: Vec<usize>, slot: Vec<usize> },
    Split,
}

/// 后台扫描全部作者影响。`Split` 是后续自动分组的计划，不是模型或关节的数量上限。
pub fn author_order(
    joint_count: usize, rows: usize, slots: usize, cancel: &AtomicBool,
    influence: impl Fn(usize, usize) -> Option<(usize, f32)>,
) -> Result<AuthorOrder, String> {
    if joint_count == 0 || slots == 0 { return Err("蒙皮缺少关节或影响槽".into()); }
    let mut high = false;
    for row in 0..rows {
        if row % 4096 == 0 { active(cancel)?; }
        for slot in 0..slots {
            if slot % 256 == 0 { active(cancel)?; }
            let (joint, weight) = influence(row, slot).ok_or("顶点缺少关节影响槽")?;
            if !weight.is_finite() || weight < 0.0 || weight > 0.0 && joint >= joint_count {
                return Err("顶点关节或权重无效".into());
            }
            high |= weight > 0.0 && joint > u16::MAX as usize;
        }
    }
    if !high { return Ok(AuthorOrder::Original); }
    let mut used = Vec::new();
    used.try_reserve_exact(joint_count).map_err(|_| "无法为关节映射分配空间")?;
    while used.len() < joint_count {
        active(cancel)?;
        used.resize(used.len().saturating_add(4096).min(joint_count), false);
    }
    let mut count = 0;
    for row in 0..rows {
        if row % 4096 == 0 { active(cancel)?; }
        for slot in 0..slots {
            if slot % 256 == 0 { active(cancel)?; }
            let (joint, weight) = influence(row, slot).ok_or("顶点缺少关节影响槽")?;
            if !weight.is_finite() || weight < 0.0 || weight > 0.0 && joint >= joint_count {
                return Err("顶点关节或权重在分组期间变化".into());
            }
            if weight > 0.0 && !used[joint] {
                used[joint] = true;
                count += 1;
            }
        }
    }
    if count > u16::MAX as usize + 1 { return Ok(AuthorOrder::Split); }
    let mut order = Vec::new();
    order.try_reserve_exact(joint_count).map_err(|_| "无法为关节顺序分配空间")?;
    for wanted in [true, false] {
        for (joint, &used) in used.iter().enumerate() {
            if joint % 4096 == 0 { active(cancel)?; }
            if used == wanted { order.push(joint); }
        }
    }
    let mut slot = Vec::new();
    slot.try_reserve_exact(joint_count).map_err(|_| "无法为反向关节映射分配空间")?;
    while slot.len() < joint_count {
        active(cancel)?;
        slot.resize(slot.len().saturating_add(4096).min(joint_count), 0);
    }
    for (index, &joint) in order.iter().enumerate() {
        if index % 4096 == 0 { active(cancel)?; }
        slot[joint] = index;
    }
    Ok(AuthorOrder::Reordered { order, slot })
}

fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("关节分组已取消".into()) } else { Ok(()) }
}

struct Builder<'a, F> {
    input: &'a PrimitiveInput<'a>,
    output_topology: Topology,
    joint_count: usize,
    limit: usize,
    cancel: &'a AtomicBool,
    influence: &'a F,
    needed: BTreeSet<usize>,
    joints: HashMap<usize, u16>,
    vertices: HashMap<u32, u32>,
    draw: PaletteDraw,
    draws: &'a mut Vec<PaletteDraw>,
    ordinal: usize,
    preferred: Option<&'a [usize]>,
    next_boundary: usize,
    preference_fits: bool,
}

impl<'a, F: Fn(usize, usize, usize) -> Option<(usize, f32)>> Builder<'a, F> {
    fn empty(&self) -> PaletteDraw {
        PaletteDraw { source_primitive: self.input.source, topology: self.output_topology,
            slots_per_vertex: self.input.slots_per_vertex, vertices: Vec::new(), indices: Vec::new(),
            primitives: Vec::new(), joints: Vec::new(), local_joints: Vec::new() }
    }

    fn finish_draw(&mut self) {
        if self.draw.indices.is_empty() { return; }
        // 着色器仍会读取零权重槽；即使全部为零也要提供有效的第零槽。
        if self.draw.joints.is_empty() { self.draw.joints.push(0); }
        let empty = self.empty();
        self.draws.push(std::mem::replace(&mut self.draw, empty));
        self.joints.clear();
        self.vertices.clear();
    }

    fn primitive(&mut self, vertices: &[u32]) -> Result<(), String> {
        active(self.cancel)?;
        if self.preferred.and_then(|ends| ends.get(self.next_boundary)) == Some(&self.ordinal) {
            self.finish_draw();
            self.next_boundary += 1;
        }
        self.needed.clear();
        for &vertex in vertices {
            let vertex = vertex as usize;
            if vertex >= self.input.vertex_count { return Err("图元索引超出源顶点".into()); }
            for slot in 0..self.input.slots_per_vertex {
                if slot % 256 == 0 { active(self.cancel)?; }
                let (joint, weight) = (self.influence)(self.input.source, vertex, slot)
                    .ok_or("顶点缺少实际关节影响槽")?;
                if !weight.is_finite() || weight < 0.0 { return Err("顶点权重无效".into()); }
                if weight > 0.0 {
                    if joint >= self.joint_count { return Err("顶点关节索引超出蒙皮".into()); }
                    self.needed.insert(joint);
                }
            }
        }
        if self.needed.len() > self.limit { return Err("单个基本元的实际影响超过单组关节槽".into()); }
        let mut extra = 0;
        for (index, joint) in self.needed.iter().enumerate() {
            if index % 256 == 0 { active(self.cancel)?; }
            extra += usize::from(!self.joints.contains_key(joint));
        }
        if self.draw.joints.len().saturating_add(extra) > self.limit {
            self.preference_fits = false;
            self.finish_draw();
        }
        for (index, &joint) in self.needed.iter().enumerate() {
            if index % 256 == 0 { active(self.cancel)?; }
            if !self.joints.contains_key(&joint) {
                let local = u16::try_from(self.draw.joints.len()).map_err(|_| "局部关节槽超出 u16 位宽")?;
                self.draw.joints.push(joint);
                self.joints.insert(joint, local);
            }
        }
        for &source in vertices {
            let local = if let Some(&local) = self.vertices.get(&source) { local } else {
                let local = u32::try_from(self.draw.vertices.len()).map_err(|_| "绘制分组顶点索引溢出")?;
                self.draw.local_joints.try_reserve(self.input.slots_per_vertex)
                    .map_err(|_| "无法为局部关节槽分配空间")?;
                for slot in 0..self.input.slots_per_vertex {
                    if slot % 256 == 0 { active(self.cancel)?; }
                    let (joint, weight) = (self.influence)(self.input.source, source as usize, slot)
                        .ok_or("顶点缺少实际关节影响槽")?;
                    if !weight.is_finite() || weight < 0.0 { return Err("顶点权重在分组期间变化".into()); }
                    let mapped = if weight > 0.0 {
                        *self.joints.get(&joint).ok_or("顶点关节影响在分组期间变化")?
                    } else { 0 };
                    self.draw.local_joints.push(mapped);
                }
                self.draw.vertices.push(source);
                self.vertices.insert(source, local);
                local
            };
            self.draw.indices.push(local);
        }
        self.draw.primitives.push(self.ordinal);
        self.ordinal += 1;
        Ok(())
    }
}

/// 只能对冻结输入在后台执行；多个源 primitive 各自保留材质及拓扑边界。
pub fn partition(
    inputs: &[PrimitiveInput<'_>], joint_count: usize, limit: usize, cancel: &AtomicBool,
    influence: impl Fn(usize, usize, usize) -> Option<(usize, f32)>,
) -> Result<PaletteProjection, String> {
    Ok(partition_impl(inputs, joint_count, limit, cancel, None, &influence)?
        .expect("未指定旧分片边界时始终返回公共分组结果"))
}

/// 旧基本元边界仍可容纳全部实际影响时保留它们，避免普通调权无谓更换派生资源身份。
pub fn partition_preserving(
    inputs: &[PrimitiveInput<'_>], joint_count: usize, limit: usize, cancel: &AtomicBool,
    ends: &BTreeMap<usize, Vec<usize>>,
    influence: impl Fn(usize, usize, usize) -> Option<(usize, f32)>,
) -> Result<Option<PaletteProjection>, String> {
    partition_impl(inputs, joint_count, limit, cancel, Some(ends), &influence)
}

fn partition_impl(
    inputs: &[PrimitiveInput<'_>], joint_count: usize, limit: usize, cancel: &AtomicBool,
    preferred: Option<&BTreeMap<usize, Vec<usize>>>,
    influence: &impl Fn(usize, usize, usize) -> Option<(usize, f32)>,
) -> Result<Option<PaletteProjection>, String> {
    if joint_count == 0 || !(1..=u16::MAX as usize + 1).contains(&limit) {
        return Err("关节数量或单组槽位无效".into());
    }
    let mut draws = Vec::new();
    let mut seen = HashSet::new();
    if preferred.is_some_and(|ends| ends.len() != inputs.len()) { return Ok(None); }
    for input in inputs {
        active(cancel)?;
        if !seen.insert(input.source) || input.slots_per_vertex == 0 {
            return Err("源图元重复或缺少关节影响槽".into());
        }
        let ends = match preferred {
            Some(all) => {
                let Some(ends) = all.get(&input.source) else { return Ok(None); };
                if ends.is_empty() || ends[0] == 0 { return Ok(None); }
                for (index, pair) in ends.windows(2).enumerate() {
                    if index % 4096 == 0 { active(cancel)?; }
                    if pair[0] >= pair[1] { return Ok(None); }
                }
                Some(ends.as_slice())
            }
            None => None,
        };
        let (values, default_restart): (Box<dyn Iterator<Item = u32> + '_>, Option<u32>) = match input.indices {
            Some(Indices::U16(values)) => (Box::new(values.iter().copied().map(u32::from)), Some(u16::MAX.into())),
            Some(Indices::U32(values)) => (Box::new(values.iter().copied()), Some(u32::MAX)),
            None => (Box::new(0..u32::try_from(input.vertex_count).map_err(|_| "源顶点索引溢出")?), None),
        };
        if input.restart.is_some() && input.restart != default_restart {
            return Err("拓扑重启值与索引格式不匹配".into());
        }
        let output_topology = match input.topology {
            Topology::Points => Topology::Points,
            Topology::Lines | Topology::LineStrip | Topology::LineLoop => Topology::Lines,
            _ => Topology::Triangles,
        };
        let empty = PaletteDraw { source_primitive: input.source, topology: output_topology,
            slots_per_vertex: input.slots_per_vertex, vertices: Vec::new(), indices: Vec::new(),
            primitives: Vec::new(), joints: Vec::new(), local_joints: Vec::new() };
        let mut builder = Builder { input, output_topology, joint_count, limit, cancel, influence,
            needed: BTreeSet::new(), joints: HashMap::new(), vertices: HashMap::new(),
            draw: empty, draws: &mut draws, ordinal: 0, preferred: ends, next_boundary: 0, preference_fits: true };
        match input.topology {
            Topology::Points => {
                if input.restart.is_some() { return Err("列表拓扑不支持重启索引".into()); }
                for (i, vertex) in values.enumerate() { if i % 4096 == 0 { active(cancel)?; } builder.primitive(&[vertex])?; }
            }
            Topology::Lines | Topology::Triangles => {
                if input.restart.is_some() { return Err("列表拓扑不支持重启索引".into()); }
                let width = if input.topology == Topology::Lines { 2 } else { 3 };
                let mut primitive = [0; 3];
                let mut count = 0;
                for (i, vertex) in values.enumerate() {
                    if i % 4096 == 0 { active(cancel)?; }
                    primitive[count] = vertex;
                    count += 1;
                    if count == width { builder.primitive(&primitive[..width])?; count = 0; }
                }
                // 列表装配与 Bevy 保持一致，尾部不能构成完整基本元的索引不参与绘制。
            }
            Topology::LineStrip | Topology::LineLoop => {
                let (mut first, mut previous, mut count) = (None, None, 0usize);
                for (i, vertex) in values.enumerate() {
                    if i % 4096 == 0 { active(cancel)?; }
                    if Some(vertex) == input.restart {
                        if input.topology == Topology::LineLoop && count >= 2 {
                            builder.primitive(&[previous.unwrap(), first.unwrap()])?;
                        }
                        (first, previous, count) = (None, None, 0);
                        continue;
                    }
                    if first.is_none() { first = Some(vertex); }
                    if let Some(previous) = previous { builder.primitive(&[previous, vertex])?; }
                    previous = Some(vertex);
                    count += 1;
                }
                if input.topology == Topology::LineLoop && count >= 2 {
                    builder.primitive(&[previous.unwrap(), first.unwrap()])?;
                }
            }
            Topology::TriangleStrip | Topology::TriangleFan => {
                let (mut first, mut previous, mut count) = (0, [0; 2], 0usize);
                for (i, vertex) in values.enumerate() {
                    if i % 4096 == 0 { active(cancel)?; }
                    if Some(vertex) == input.restart { count = 0; continue; }
                    if count == 0 { first = vertex; }
                    if count >= 2 {
                        let triangle = if input.topology == Topology::TriangleFan { [first, previous[1], vertex] }
                            else if count % 2 == 0 { [previous[0], previous[1], vertex] }
                            else { [previous[1], previous[0], vertex] };
                        builder.primitive(&triangle)?;
                    }
                    previous = [previous[1], vertex];
                    count += 1;
                }
            }
        }
        builder.finish_draw();
        if let Some(ends) = ends && (!builder.preference_fits
            || builder.next_boundary + 1 != ends.len() || ends.last() != Some(&builder.ordinal)) {
            return Ok(None);
        }
    }
    Ok(Some(PaletteProjection { draws }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_boundaries_are_kept_when_they_fit_and_fall_back_when_they_do_not() {
        let cancel = AtomicBool::new(false);
        let indices = Indices::U32(vec![0, 1, 2, 2, 3, 0, 4, 5, 6]);
        let inputs = [input(7, Topology::Triangles, 7, Some(&indices), 1)];
        let boundaries = BTreeMap::from([(7, vec![2, 3])]);
        let fit = partition_preserving(&inputs, 7, 4, &cancel, &boundaries,
            |_, vertex, _| Some((vertex % 2, 1.0))).unwrap().unwrap();
        assert_eq!(fit.draws.len(), 2);
        assert_eq!(fit.draws[0].primitives, [0, 1]);
        assert_eq!(fit.draws[1].primitives, [2]);
        assert_eq!(source_indices(&fit.draws[0]), [0, 1, 2, 2, 3, 0]);

        let cannot_fit = |_: usize, vertex: usize, _: usize| Some((vertex, 1.0));
        assert!(partition_preserving(&inputs, 7, 3, &cancel, &boundaries, cannot_fit).unwrap().is_none());
        let fallback = partition(&inputs, 7, 3, &cancel, cannot_fit).unwrap();
        assert_eq!(fallback.draws.len(), 3);
        assert_eq!(fallback.draws.iter().flat_map(source_indices).collect::<Vec<_>>(),
            [0, 1, 2, 2, 3, 0, 4, 5, 6]);
    }

    #[test]
    fn author_order_preserves_all_nodes_and_requests_automatic_split_only_when_needed() {
        let cancel = AtomicBool::new(false);
        assert!(matches!(author_order(70_001, 2, 1, &cancel, |row, _| Some((row, 1.0))).unwrap(), AuthorOrder::Original));
        let AuthorOrder::Reordered { order, slot } = author_order(70_001, 2, 1, &cancel,
            |row, _| Some((if row == 0 { 0 } else { 70_000 }, 1.0))).unwrap()
            else { panic!("高编号实际影响需要重排") };
        assert_eq!(&order[..3], &[0, 70_000, 1]);
        assert_eq!(order.len(), 70_001);
        assert_eq!((slot[0], slot[70_000], slot[1]), (0, 1, 2));
        assert!(matches!(author_order(65_537, 65_537, 1, &cancel,
            |row, _| Some((row, 1.0))).unwrap(), AuthorOrder::Split));
        cancel.store(true, Ordering::Release);
        assert!(author_order(70_001, 2, 1, &cancel, |_, _| Some((0, 1.0))).is_err());
    }

    fn input(source: usize, topology: Topology, vertex_count: usize, indices: Option<&Indices>, slots: usize)
        -> PrimitiveInput<'_> {
        PrimitiveInput { source, topology, vertex_count, indices, restart: None, slots_per_vertex: slots }
    }

    fn source_indices(draw: &PaletteDraw) -> Vec<u32> {
        draw.indices.iter().map(|&index| draw.vertices[index as usize]).collect()
    }

    #[test]
    fn partitions_multiple_primitives_and_all_influence_groups_with_wide_joints() {
        let first = input(7, Topology::Triangles, 258, None, 8);
        let second = input(19, Topology::Points, 1, None, 8);
        let cancel = AtomicBool::new(false);
        let result = partition(&[first, second], 70_001, 256, &cancel, |source, vertex, slot| {
            Some(if slot == 0 { (vertex, 0.75) }
                else if slot == 4 { (if source == 19 { 70_000 } else { vertex }, 0.25) }
                else { (usize::MAX, 0.0) })
        }).unwrap();
        assert!(result.draws.len() >= 3);
        assert!(result.draws.iter().all(|draw| draw.joints.len() <= 256 && draw.slots_per_vertex == 8));
        assert!(result.draws.iter().any(|draw| draw.source_primitive == 19 && draw.joints.contains(&70_000)));
        for draw in &result.draws {
            assert_eq!(draw.local_joints.len(), draw.vertices.len() * 8);
            for (local, &vertex) in draw.vertices.iter().enumerate() {
                for slot in [0, 4] {
                    let expected = if draw.source_primitive == 19 && slot == 4 { 70_000 } else { vertex as usize };
                    assert_eq!(draw.joints[usize::from(draw.local_joints[local * 8 + slot])], expected);
                }
                assert!(draw.local_joints[local * 8..local * 8 + 8].iter()
                    .all(|&slot| usize::from(slot) < draw.joints.len()));
            }
        }
        let source: Vec<_> = result.draws.iter().filter(|draw| draw.source_primitive == 7)
            .flat_map(source_indices).collect();
        assert_eq!(source, (0..258).collect::<Vec<_>>());
    }

    #[test]
    fn strip_fan_and_loop_keep_winding_and_source_indices() {
        let indices = Indices::U16(vec![0, 1, 2, 3, u16::MAX, 4, 5, 6]);
        let mut strip = input(2, Topology::TriangleStrip, 7, Some(&indices), 4);
        strip.restart = Some(u16::MAX.into());
        let result = partition(&[strip], 7, 256, &AtomicBool::new(false),
            |_, vertex, slot| Some((vertex, if slot == 0 { 1.0 } else { 0.0 }))).unwrap();
        assert_eq!(source_indices(&result.draws[0]), [0, 1, 2, 2, 1, 3, 4, 5, 6]);
        assert_eq!(result.draws[0].primitives, [0, 1, 2]);
        let fan = input(3, Topology::TriangleFan, 4, None, 4);
        let lines = input(4, Topology::LineLoop, 3, None, 4);
        let result = partition(&[fan, lines], 4, 256, &AtomicBool::new(false),
            |_, vertex, slot| Some((vertex, if slot == 0 { 1.0 } else { 0.0 }))).unwrap();
        assert_eq!(source_indices(&result.draws[0]), [0, 1, 2, 0, 2, 3]);
        assert_eq!(source_indices(&result.draws[1]), [0, 1, 1, 2, 2, 0]);
    }

    #[test]
    fn shared_source_vertex_and_zero_weight_slots_survive_a_split() {
        let mut indices: Vec<u16> = (0..255).collect();
        indices.extend([254, 255, 256]);
        let indices = Indices::U16(indices);
        let primitive = input(11, Topology::Triangles, 257, Some(&indices), 4);
        let result = partition(&[primitive], 70_001, 256, &AtomicBool::new(false),
            |_, vertex, slot| Some((if vertex == 256 { 70_000 } else { vertex }, if slot == 0 { 1.0 } else { 0.0 }))).unwrap();
        assert_eq!(result.draws.len(), 2);
        assert!(result.draws.iter().all(|draw| draw.vertices.contains(&254)));
        assert_eq!(result.draws[1].primitives, [85]);
        let draw = &result.draws[1];
        let local = draw.vertices.iter().position(|&vertex| vertex == 256).unwrap();
        assert_eq!(draw.joints[usize::from(draw.local_joints[local * 4])], 70_000);
        let point = input(0, Topology::Points, 1, None, 4);
        let empty = partition(&[point], 1, 256, &AtomicBool::new(false),
            |_, _, _| Some((usize::MAX, 0.0))).unwrap();
        assert_eq!(empty.draws[0].joints, [0]);
        assert_eq!(empty.draws[0].local_joints, [0; 4]);
    }

    #[test]
    fn rejects_overflow_and_cancels_inside_many_influence_slots() {
        let triangle = input(0, Topology::Triangles, 3, None, 1);
        assert!(partition(&[triangle], 3, 2, &AtomicBool::new(false),
            |_, vertex, _| Some((vertex, 1.0))).is_err());
        let point = input(0, Topology::Points, 1, None, 1024);
        let cancel = AtomicBool::new(false);
        assert!(partition(&[point], 1024, 1024, &cancel, |_, _, slot| {
            if slot == 256 { cancel.store(true, Ordering::Release); }
            Some((slot, 1.0))
        }).is_err());
    }

    #[test]
    fn list_topologies_ignore_incomplete_tail_without_inventing_primitives() {
        let triangles = input(0, Topology::Triangles, 5, None, 4);
        let lines = input(1, Topology::Lines, 3, None, 4);
        let result = partition(&[triangles, lines], 5, 256, &AtomicBool::new(false),
            |_, vertex, slot| Some((vertex, if slot == 0 { 1.0 } else { 0.0 }))).unwrap();
        assert_eq!(source_indices(&result.draws[0]), [0, 1, 2]);
        assert_eq!(source_indices(&result.draws[1]), [0, 1]);
        assert_eq!(result.draws[0].primitives, [0]);
        assert_eq!(result.draws[1].primitives, [0]);
    }
}

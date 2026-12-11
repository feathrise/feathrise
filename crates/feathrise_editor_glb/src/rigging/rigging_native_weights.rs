//! 人形蒙皮权重。使用同部件焊接后的表面距离传播骨段影响，输出按原顶点顺序排列。

use super::{
    Geometry, Joint, VertexSkin, filled, joint_children, push_reserved, reserved,
    validate_joint_parents, vertex_end,
};
use bevy::math::{IVec3, Vec3};
use std::{
    cmp::{Ordering as Rank, Reverse},
    collections::{BinaryHeap, HashMap},
    sync::atomic::{AtomicBool, Ordering},
};

const INFLUENCES: usize = 4;
const NO_VERTEX: u32 = u32::MAX;
const NO_JOINT: usize = usize::MAX;
const EDGE_SORT_BATCH: usize = 4096;

pub(super) fn solve(
    geometry: &Geometry,
    joints: &[Joint],
    cancel: &AtomicBool,
) -> Result<(Vec<VertexSkin>, Vec<String>), String> {
    check_cancel(cancel)?;
    let (minimum, height) = validate(geometry, joints, cancel)?;
    let epsilon = height * 0.00001;
    let welded = weld(geometry, minimum, epsilon, cancel)?;
    let graph = Graph::new(&welded, &geometry.triangles, cancel)?;
    let bones = Bones::new(joints, height, cancel)?;
    let labels = surface_labels(&welded.points, &graph, &bones, cancel)?;
    drop(graph);

    let mut fallback = reserved(welded.points.len(), "无法分配蒙皮表面覆盖缓冲")?;
    let mut unique_skins = reserved(welded.points.len(), "无法分配蒙皮权重计算缓冲")?;
    for (index, (&point, labels)) in welded.points.iter().zip(labels).enumerate() {
        checkpoint(index, cancel)?;
        let unseeded = labels[0].joint == NO_JOINT;
        fallback.push(unseeded);
        let skin = if unseeded {
            // 孤岛或过远的附件没有表面种子。回退有明确覆盖统计，仍保持左右约束。
            bones.fallback(point, cancel)
        } else {
            bones.skin(point, &labels)
        }?;
        unique_skins.push(skin);
    }

    let mut unseeded = 0;
    let mut result = reserved(geometry.vertices.len(), "无法分配原顶点的蒙皮权重")?;
    for (index, welded) in welded.remap.into_iter().enumerate() {
        checkpoint(index, cancel)?;
        let welded = welded as usize;
        unseeded += usize::from(fallback[welded]);
        let skin = &unique_skins[welded];
        result.push(VertexSkin {
            joints: skin.joints,
            weights: skin.weights,
        });
    }
    let warnings = (unseeded > 0)
        .then(|| format!("{unseeded} 个顶点缺少可达的表面种子，已使用骨段距离计算权重"))
        .into_iter()
        .collect();
    Ok((result, warnings))
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        return Err("绑骨任务已取消".into());
    }
    Ok(())
}

fn checkpoint(index: usize, cancel: &AtomicBool) -> Result<(), String> {
    if index % 1024 == 0 {
        check_cancel(cancel)?;
    }
    Ok(())
}

fn validate(
    geometry: &Geometry,
    joints: &[Joint],
    cancel: &AtomicBool,
) -> Result<(Vec3, f32), String> {
    if geometry.vertices.is_empty() || joints.is_empty() {
        return Err("原生蒙皮需要顶点和非空骨架".into());
    }
    vertex_end(0, geometry.vertices.len())?;
    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = Vec3::splat(f32::NEG_INFINITY);
    for (index, &point) in geometry.vertices.iter().enumerate() {
        checkpoint(index, cancel)?;
        if !point.is_finite() {
            return Err("模型包含无效的顶点坐标".into());
        }
        minimum = minimum.min(point);
        maximum = maximum.max(point);
    }
    let size = maximum - minimum;
    let height = size.y;
    if !size.is_finite() || !(1e-6..=1e8).contains(&height) || size.max_element() > height * 100.0 {
        return Err("模型范围无法用于人形权重计算，请检查站立姿态和单位".into());
    }
    for (index, joint) in joints.iter().enumerate() {
        checkpoint(index, cancel)?;
        let relative = joint.position - minimum;
        if !relative.is_finite()
            || relative.abs().max_element() > height * 100.0
            || !joint.rotation.is_finite()
        {
            return Err("骨架包含无效的绑定姿态".into());
        }
    }
    validate_joint_parents(joints, cancel)?;
    Ok((minimum, height))
}

struct Welded {
    points: Vec<Vec3>,
    remap: Vec<u32>,
    parts: Vec<usize>,
}

fn weld(
    geometry: &Geometry,
    minimum: Vec3,
    epsilon: f32,
    cancel: &AtomicBool,
) -> Result<Welded, String> {
    let len = geometry.vertices.len();
    let mut points: Vec<Vec3> = reserved(len, "无法分配网格焊接顶点")?;
    let mut remap = reserved(len, "无法分配网格焊接索引")?;
    let mut parts = reserved(len, "无法分配焊接顶点部件索引")?;
    let mut next = reserved(len, "无法分配网格焊接邻接索引")?;
    for (part_index, part) in geometry.parts.iter().enumerate() {
        if part.start != remap.len() || part.start >= part.end || part.end > len {
            return Err("网格部件的顶点范围无效".into());
        }
        // UV 与材质切缝产生的位置副本应得到相同结果。部件之间保持隔离，
        // 避免贴身衣物、重叠配饰或相邻但独立的网格形成虚假的表面捷径。
        let mut bins = HashMap::<IVec3, u32>::new();
        bins.try_reserve(part.len().min(32768)).map_err(|_| "无法分配网格焊接空间索引")?;
        for index in part.clone() {
            checkpoint(index, cancel)?;
            let point = geometry.vertices[index];
            let grid = (point - minimum) / (epsilon * 2.0);
            let base = grid.floor();
            let cell = base.as_ivec3();
            let fraction = grid - base;
            let near = IVec3::new(
                if fraction.x < 0.5 { -1 } else { 1 },
                if fraction.y < 0.5 { -1 } else { 1 },
                if fraction.z < 0.5 { -1 } else { 1 },
            );
            // 格边为焊接容差的两倍，每轴只需查当前格与相邻的一格。
            let mut matched = NO_VERTEX;
            for x in [0, near.x] {
                for y in [0, near.y] {
                    for z in [0, near.z] {
                        let key = cell + IVec3::new(x, y, z);
                        let mut cursor = bins.get(&key).copied().unwrap_or(NO_VERTEX);
                        while cursor != NO_VERTEX {
                            if (points[cursor as usize] - point).abs().max_element() <= epsilon {
                                matched = matched.min(cursor);
                            }
                            cursor = next[cursor as usize];
                        }
                    }
                }
            }
            if matched == NO_VERTEX {
                bins.try_reserve(1).map_err(|_| "无法扩容网格焊接空间索引")?;
                // 原顶点数量已经过 u32 哨兵边界检查，焊接后的下标只会更小。
                matched = points.len() as u32;
                points.push(point);
                parts.push(part_index);
                next.push(bins.insert(cell, matched).unwrap_or(NO_VERTEX));
            }
            remap.push(matched);
        }
    }
    if remap.len() != len {
        return Err("网格部件没有覆盖全部顶点".into());
    }
    Ok(Welded {
        points,
        remap,
        parts,
    })
}

#[derive(Clone, Copy, Default)]
struct Edge {
    to: u32,
    length: f32,
}

struct Graph {
    offsets: Vec<usize>,
    edges: Vec<Edge>,
}

fn sorted_edge_keys(mut keys: Vec<u64>, mut active: impl FnMut() -> Result<(), String>) -> Result<Vec<u64>, String> {
    active()?;
    // 按固定工作批量排序，再流式归并去重。大网格在每轮排序和归并中都可取消。
    for run in keys.chunks_mut(EDGE_SORT_BATCH) {
        active()?;
        run.sort_unstable();
    }
    if keys.len() <= EDGE_SORT_BATCH {
        keys.dedup();
        return Ok(keys);
    }
    let mut runs = BinaryHeap::new();
    runs.try_reserve_exact(keys.len().div_ceil(EDGE_SORT_BATCH))
        .map_err(|_| "无法分配网格边归并队列")?;
    for index in (0..keys.len()).step_by(EDGE_SORT_BATCH) {
        active()?;
        runs.push(Reverse((keys[index], index)));
    }
    let mut ordered = Vec::new();
    while let Some(Reverse((key, index))) = runs.pop() {
        active()?;
        if ordered.last() != Some(&key) {
            ordered.try_reserve(1).map_err(|_| "无法分配去重后的网格边")?;
            ordered.push(key);
        }
        let end = (index + (EDGE_SORT_BATCH - index % EDGE_SORT_BATCH)).min(keys.len());
        let mut next = index + 1;
        while next < end && keys[next] == key {
            next += 1;
        }
        if next < end {
            runs.push(Reverse((keys[next], next)));
        }
    }
    Ok(ordered)
}

impl Graph {
    fn new(welded: &Welded, triangles: &[[u32; 3]], cancel: &AtomicBool) -> Result<Self, String> {
        // 每个三角形贡献至多三条候选边，去重后每条边在 CSR 中占两个方向。
        let candidates = triangles.len().checked_mul(3).ok_or("蒙皮候选边数量溢出")?;
        let mut keys = reserved(candidates, "无法分配蒙皮候选边")?;
        for (index, &[a, b, c]) in triangles.iter().enumerate() {
            checkpoint(index, cancel)?;
            let map = |vertex: u32| welded.remap.get(vertex as usize).copied();
            let (Some(a), Some(b), Some(c)) = (map(a), map(b), map(c)) else {
                return Err("蒙皮三角形的顶点索引越界".into());
            };
            let part = welded.parts[a as usize];
            if welded.parts[b as usize] != part || welded.parts[c as usize] != part {
                return Err("蒙皮三角形跨越两个网格部件".into());
            }
            if a == b || b == c || c == a {
                continue;
            }
            for (start, end) in [(a, b), (b, c), (c, a)] {
                let low = u64::from(start.min(end));
                let high = u64::from(start.max(end));
                keys.push((low << 32) | high);
            }
        }
        let keys = sorted_edge_keys(keys, || check_cancel(cancel))?;
        let offset_count = welded.points.len().checked_add(1).ok_or("蒙皮邻接偏移数量溢出")?;
        let edge_count = keys.len().checked_mul(2).ok_or("蒙皮邻接边数量溢出")?;
        let mut offsets = filled(offset_count, 0_usize, "无法分配蒙皮邻接偏移", cancel)?;
        for (index, &key) in keys.iter().enumerate() {
            checkpoint(index, cancel)?;
            let (a, b) = edge_indices(key);
            offsets[a + 1] += 1;
            offsets[b + 1] += 1;
        }
        for index in 1..offsets.len() {
            checkpoint(index, cancel)?;
            // 累加结果至多等于已校验的定向边数量。
            offsets[index] += offsets[index - 1];
        }
        let mut edges = filled(edge_count, Edge::default(), "无法分配蒙皮邻接边", cancel)?;
        // 邻接偏移暂作填充游标，随后移回每行开头，避免大网格再分配一张等长索引表。
        for (index, key) in keys.into_iter().enumerate() {
            checkpoint(index, cancel)?;
            let (a, b) = edge_indices(key);
            let length = welded.points[a].distance(welded.points[b]);
            edges[offsets[a]] = Edge {
                to: b as u32,
                length,
            };
            edges[offsets[b]] = Edge {
                to: a as u32,
                length,
            };
            offsets[a] += 1;
            offsets[b] += 1;
        }
        for index in (1..offsets.len()).rev() {
            checkpoint(index, cancel)?;
            offsets[index] = offsets[index - 1];
        }
        offsets[0] = 0;
        Ok(Self { offsets, edges })
    }

    fn neighbors(&self, vertex: usize) -> &[Edge] {
        &self.edges[self.offsets[vertex]..self.offsets[vertex + 1]]
    }
}

fn edge_indices(key: u64) -> (usize, usize) {
    ((key >> 32) as usize, key as u32 as usize)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Center,
    Left,
    Right,
}

impl Side {
    fn matches(self, other: Self) -> bool {
        self == Self::Center || other == Self::Center || self == other
    }
}

struct Midplane {
    center: Vec3,
    left: Vec3,
    tolerance: f32,
}

impl Midplane {
    fn new(joints: &[Joint], height: f32, cancel: &AtomicBool) -> Result<Option<Self>, String> {
        let mut positions = [None; 5];
        for (index, joint) in joints.iter().enumerate() {
            checkpoint(index, cancel)?;
            let slot = match bone_name(&joint.name) {
                "LeftUpLeg" => 0,
                "RightUpLeg" => 1,
                "LeftArm" => 2,
                "RightArm" => 3,
                "Hips" => 4,
                _ => continue,
            };
            positions[slot].get_or_insert(joint.position);
            if positions.iter().all(Option::is_some) {
                break;
            }
        }
        let [left_leg, right_leg, left_arm, right_arm, center] = positions;
        let hips = left_leg.zip(right_leg);
        let Some((left, right)) = left_arm.zip(right_arm).or(hips) else {
            return Ok(None);
        };
        // glTF 为 Y-up。肩高的微小偏差不能令左右分界在脚边倾斜。
        let lateral = left - right;
        let Some(left_axis) = Vec3::new(lateral.x, 0.0, lateral.z).try_normalize() else {
            return Ok(None);
        };
        let half_width = hips.map_or(lateral.dot(left_axis), |(a, b)| {
            (a - b).dot(left_axis).abs()
        }) * 0.18;
        Ok(Some(Self {
            center: center.unwrap_or((left + right) * 0.5),
            left: left_axis,
            tolerance: half_width.clamp(height * 0.0075, height * 0.025),
        }))
    }

    fn across(&self, point: Vec3) -> f32 {
        (point - self.center).dot(self.left) / self.tolerance
    }

    fn side(&self, point: Vec3) -> Side {
        let across = self.across(point);
        if across >= 1.0 {
            Side::Left
        } else if across <= -1.0 {
            Side::Right
        } else {
            Side::Center
        }
    }
}

fn bone_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

struct Segment {
    joint: usize,
    start: Vec3,
    axis: Vec3,
    length: f32,
    support: f32,
    blend: f32,
    side: Side,
    finger: bool,
}

impl Segment {
    fn sample(&self, point: Vec3) -> (f32, f32) {
        let delta = point - self.start;
        let along = delta.dot(self.axis).clamp(0.0, self.length);
        let distance = (delta - self.axis * along).length_squared();
        let t = along / self.length.max(f32::MIN_POSITIVE);
        (distance, t)
    }
}

struct Bones {
    segments: Vec<Segment>,
    by_joint: Vec<Option<usize>>,
    midplane: Option<Midplane>,
    widest_blend: f32,
    rigid: usize,
}

impl Bones {
    fn new(joints: &[Joint], height: f32, cancel: &AtomicBool) -> Result<Self, String> {
        let mut segments = Vec::new();
        let mut by_joint = filled(joints.len(), None, "无法分配骨段关节索引", cancel)?;
        // 预先整理子节点，避免每根骨骼都重新扫描整套骨架。
        let children = joint_children(joints, cancel)?;
        let mut rigid = None;
        let mut widest_blend = height * 0.025;
        for (index, joint) in joints.iter().enumerate() {
            checkpoint(index, cancel)?;
            if joint.parent.is_none() {
                rigid.get_or_insert(index);
            }
            let name = bone_name(&joint.name);
            let preferred = match name {
                "Hips" => Some("Spine"),
                "Spine2" => Some("Neck"),
                "LeftHand" => Some("LeftHandMiddle1"),
                "RightHand" => Some("RightHandMiddle1"),
                _ => None,
            };
            let mut end = None;
            let mut farthest = f32::NEG_INFINITY;
            // 保留首个首选子关节，同距离的普通子关节沿用最后一个。
            for (offset, &child) in children[index].iter().enumerate() {
                checkpoint(offset, cancel)?;
                let child = &joints[child];
                if preferred.is_some_and(|name| bone_name(&child.name) == name) {
                    end = Some(child.position);
                    break;
                }
                let distance = child.position.distance_squared(joint.position);
                if distance.total_cmp(&farthest) != Rank::Less {
                    farthest = distance;
                    end = Some(child.position);
                }
            }
            // 最末端的标记骨只定义长度；头、掌、脚趾根缺少标记时才由父骨外推。
            if end.is_none()
                && matches!(
                    name,
                    "Head" | "LeftHand" | "RightHand" | "LeftToeBase" | "RightToeBase"
                )
                && let Some(parent) = joint.parent
            {
                end = Some(joint.position + (joint.position - joints[parent].position) * 0.55);
            }
            let Some(end) = end else {
                continue;
            };
            let axis = end - joint.position;
            let length = axis.length();
            if !length.is_finite() || length < height * 0.0001 {
                continue;
            }
            let finger =
                name.contains("Hand") && name.as_bytes().last().is_some_and(u8::is_ascii_digit);
            let torso = matches!(
                name,
                "Hips" | "Spine" | "Spine1" | "Spine2" | "Neck" | "Head"
            );
            let (support, blend) = if finger {
                // 指骨只能由贴近该段的网格提供种子，避免连指或饰物被远处细骨抢占。
                (
                    (length * 0.75).max(height * 0.008),
                    (length * 0.55).max(height * 0.008),
                )
            } else if torso {
                (
                    height * 0.18,
                    (length * 0.6).clamp(height * 0.04, height * 0.075),
                )
            } else {
                (
                    (length * 0.65).max(height * 0.035),
                    (length * 0.5).clamp(height * 0.022, height * 0.075),
                )
            };
            let side = if name.starts_with("Left") {
                Side::Left
            } else if name.starts_with("Right") {
                Side::Right
            } else {
                Side::Center
            };
            by_joint[index] = Some(segments.len());
            widest_blend = widest_blend.max(blend);
            push_reserved(
                &mut segments,
                Segment {
                    joint: index,
                    start: joint.position,
                    axis: axis / length,
                    length,
                    support,
                    blend,
                    side,
                    finger,
                },
                "无法分配蒙皮骨段",
            )?;
        }
        Ok(Self {
            segments,
            by_joint,
            midplane: Midplane::new(joints, height, cancel)?,
            widest_blend,
            rigid: rigid.unwrap_or(0),
        })
    }

    fn side(&self, point: Vec3) -> Side {
        self.midplane
            .as_ref()
            .map_or(Side::Center, |plane| plane.side(point))
    }

    fn segment(&self, joint: usize) -> &Segment {
        &self.segments[self.by_joint[joint].expect("权重标签必有骨段")]
    }

    fn seed(&self, point: Vec3, side: Side, cancel: &AtomicBool) -> Result<Option<usize>, String> {
        let mut nearest = None;
        for (index, segment) in self.segments.iter().enumerate() {
            checkpoint(index, cancel)?;
            if !segment.side.matches(side) {
                continue;
            }
            let (distance, t) = segment.sample(point);
            if segment.finger && distance > segment.support * segment.support {
                continue;
            }
            if nearest.is_none_or(|(_, closest, _)| distance < closest) {
                nearest = Some((segment, distance, t));
            }
        }
        let Some((segment, distance, t)) = nearest else {
            return Ok(None);
        };
        // 只锚定骨段中部，关节两侧留空给沿表面的混合过渡。
        Ok(((0.18..=0.82).contains(&t) && distance <= segment.support * segment.support)
            .then_some(segment.joint))
    }

    fn fallback(&self, point: Vec3, cancel: &AtomicBool) -> Result<VertexSkin, String> {
        let side = self.side(point);
        let mut labels = [Label::EMPTY; INFLUENCES];
        for (index, segment) in self.segments.iter().enumerate() {
            checkpoint(index, cancel)?;
            if !segment.side.matches(side) {
                continue;
            }
            let (distance, _) = segment.sample(point);
            if !segment.finger || distance <= segment.support * segment.support {
                insert_label(
                    &mut labels,
                    Label {
                        joint: segment.joint,
                        distance: distance.sqrt(),
                    },
                );
            }
        }
        self.skin(point, &labels)
    }

    fn skin(&self, point: Vec3, labels: &[Label; INFLUENCES]) -> Result<VertexSkin, String> {
        let nearest = labels[0];
        if nearest.joint == NO_JOINT {
            return Ok(VertexSkin {
                joints: [self.rigid, 0, 0, 0],
                weights: [1.0, 0.0, 0.0, 0.0],
            });
        }
        let base_width = self.segment(nearest.joint).blend;
        let across = self
            .midplane
            .as_ref()
            .map_or(0.0, |plane| plane.across(point));
        let mut values = [(0, 0.0_f32); INFLUENCES];
        for (slot, &label) in values.iter_mut().zip(labels) {
            if label.joint == NO_JOINT {
                break;
            }
            let bone = self.segment(label.joint);
            let width = base_width.max(bone.blend);
            let ramp = (1.0 - (label.distance - nearest.distance) / width).max(0.0);
            // 中缝允许两侧共同影响，但反侧权重在阻断前已降为零，避免衣摆出现硬边。
            let side = match bone.side {
                Side::Center => 1.0,
                Side::Left => (1.0 + across).clamp(0.0, 1.0),
                Side::Right => (1.0 - across).clamp(0.0, 1.0),
            };
            *slot = (label.joint, ramp * ramp * side);
        }
        values.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let total = values.iter().map(|value| value.1).sum::<f32>();
        let mut skin = VertexSkin {
            joints: [0; INFLUENCES],
            weights: [0.0; INFLUENCES],
        };
        for (index, (joint, weight)) in values.into_iter().enumerate() {
            if weight > 0.0 {
                skin.joints[index] = joint;
                skin.weights[index] = weight / total;
            }
        }
        Ok(skin)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Label {
    joint: usize,
    distance: f32,
}

impl Label {
    const EMPTY: Self = Self {
        joint: NO_JOINT,
        distance: f32::INFINITY,
    };

    fn rank(self, other: Self) -> Rank {
        self.distance
            .total_cmp(&other.distance)
            .then_with(|| self.joint.cmp(&other.joint))
    }
}

fn insert_label(labels: &mut [Label; INFLUENCES], candidate: Label) -> bool {
    let mut slot = labels
        .iter()
        .position(|label| label.joint == candidate.joint)
        .unwrap_or(INFLUENCES - 1);
    if candidate.rank(labels[slot]) != Rank::Less {
        return false;
    }
    labels[slot] = candidate;
    while slot > 0 && candidate.rank(labels[slot - 1]) == Rank::Less {
        labels.swap(slot, slot - 1);
        slot -= 1;
    }
    true
}

#[derive(Clone, Copy, PartialEq)]
struct Frontier {
    vertex: u32,
    label: Label,
}

impl Eq for Frontier {}

impl Ord for Frontier {
    fn cmp(&self, other: &Self) -> Rank {
        other
            .label
            .rank(self.label)
            .then_with(|| other.vertex.cmp(&self.vertex))
    }
}

impl PartialOrd for Frontier {
    fn partial_cmp(&self, other: &Self) -> Option<Rank> {
        Some(self.cmp(other))
    }
}

fn push_frontier(pending: &mut BinaryHeap<Frontier>, entry: Frontier) -> Result<(), String> {
    pending.try_reserve(1).map_err(|_| "无法扩容蒙皮传播队列")?;
    pending.push(entry);
    Ok(())
}

fn surface_labels(
    points: &[Vec3],
    graph: &Graph,
    bones: &Bones,
    cancel: &AtomicBool,
) -> Result<Vec<[Label; INFLUENCES]>, String> {
    let mut sides = reserved(points.len(), "无法分配蒙皮顶点侧向标记")?;
    let mut labels = reserved(points.len(), "无法分配蒙皮传播标签")?;
    // 每点至多四个当前标签。队列按实际入队增长，达到存活标签数的两倍时清除过期项。
    let limit = points.len().checked_mul(INFLUENCES * 2).ok_or("蒙皮传播队列容量溢出")?;
    let mut pending = BinaryHeap::new();
    for (index, &point) in points.iter().enumerate() {
        checkpoint(index, cancel)?;
        let side = bones.side(point);
        sides.push(side);
        labels.push([Label::EMPTY; INFLUENCES]);
        if !graph.neighbors(index).is_empty()
            && let Some(joint) = bones.seed(point, side, cancel)?
        {
            let label = Label {
                joint,
                distance: 0.0,
            };
            labels[index][0] = label;
            push_frontier(&mut pending, Frontier {
                vertex: index as u32,
                label,
            })?;
        }
    }
    let mut steps = 0_usize;
    while let Some(Frontier { vertex, label }) = pending.pop() {
        checkpoint(steps, cancel)?;
        steps = steps.wrapping_add(1);
        if !labels[vertex as usize].contains(&label) {
            continue;
        }
        let side = bones.segment(label.joint).side;
        for edge in graph.neighbors(vertex as usize) {
            checkpoint(steps, cancel)?;
            steps = steps.wrapping_add(1);
            let to = edge.to as usize;
            let distance = label.distance + edge.length;
            if !side.matches(sides[to]) || distance > labels[to][0].distance + bones.widest_blend {
                continue;
            }
            let next = Label {
                joint: label.joint,
                distance,
            };
            if insert_label(&mut labels[to], next) {
                if pending.len() == limit {
                    for (index, entry) in std::mem::take(&mut pending).into_iter().enumerate() {
                        checkpoint(index, cancel)?;
                        if labels[entry.vertex as usize].contains(&entry.label) {
                            push_frontier(&mut pending, entry)?;
                        }
                    }
                }
                push_frontier(&mut pending, Frontier {
                    vertex: edge.to,
                    label: next,
                })?;
            }
        }
    }
    Ok(labels)
}

#[cfg(test)]
#[path = "rigging_native_weights_tests.rs"]
mod tests;

//! 场景可见的蒙皮资料、不可变编辑请求和后台工作入口。

use crate::GlbTask;
use bevy::prelude::*;
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_core::view_projection::ViewProjection;
use std::{collections::HashMap, sync::{Arc, Weak, atomic::{AtomicBool, Ordering}}};

const WIDTH: usize = 4;

/// 视口热力材质与右栏图例共用线性 RGB 色标，依次对应 0、25%、50%、75%、100%。
pub const HEAT_COLORS: [Vec3; 5] = [
    Vec3::new(0.025, 0.050, 0.120),
    Vec3::new(0.015, 0.29, 0.9),
    Vec3::new(0.025, 0.78, 0.33),
    Vec3::new(1.0, 0.67, 0.025),
    Vec3::new(1.0, 0.05, 0.015),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Point,
    Bone,
    Set,
    Add,
    Subtract,
    Smooth,
}

impl Tool {
    pub fn paint(self) -> bool {
        matches!(self, Self::Add | Self::Subtract | Self::Smooth)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VertexWeights {
    /// 作者关节身份不受 GLB 写出或 GPU 局部槽位的位宽限制。
    pub joints: [usize; WIDTH],
    pub weights: [f32; WIDTH],
}

impl VertexWeights {
    pub fn weight(self, joint: usize) -> f32 {
        self.joints
            .into_iter()
            .zip(self.weights)
            .find_map(|(index, weight)| (index == joint && weight > 0.0).then_some(weight))
            .unwrap_or(0.0)
    }
}

#[derive(Clone, Copy)]
pub struct MirrorPlane {
    pub center: Vec3,
    pub axis: Vec3,
}

impl MirrorPlane {
    pub fn reflect(self, point: Vec3) -> Vec3 {
        point - self.axis * (2.0 * (point - self.center).dot(self.axis))
    }
}

pub struct Joint {
    pub node: usize,
    pub name: String,
    /// 同一套蒙皮内最近的父关节，普通节点只参与中间变换。
    pub parent: Option<usize>,
    pub opposite: Option<usize>,
    pub rest: Vec3,
}

pub struct Skin {
    pub index: usize,
    pub joints: Vec<Joint>,
    /// 与作者文档一同冻结，动作帧必须核对同序逆绑定，不能仅凭关节数认领画面。
    pub inverse_bindposes: Vec<Mat4>,
    pub mirror: Option<MirrorPlane>,
}

/// 已冻结 GLB 中的图元身份和原始权重。视口和后台引用同一份数据。
pub struct SurfaceInfo {
    /// 源 GLB 节点身份；同一 Mesh 可由多个节点及不同 skin 引用。
    pub node: usize,
    pub mesh: usize,
    pub primitive: usize,
    pub name: String,
    pub skin: Arc<Skin>,
    pub original: Arc<[VertexWeights]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Geometry {
    Skin(usize),
    Rigid(usize),
}

/// 仅保存已验证的姿态和蒙皮弱身份；完整矩阵数组由原调权后台任务生成。
pub struct FrozenSkinPose {
    pub pose: Weak<feathrise_editor_animation_model::preview::Pose>,
    pub skin: Weak<Skin>,
    pub root_world: Mat4,
    pub embedded: bool,
}

pub enum PoseSample {
    Skin {
        surface: usize,
        /// 分批采集的向量按所有权转交后台，避免完成帧同步复制整套大骨架。
        matrices: Arc<Vec<Mat4>>,
        weights: Arc<[VertexWeights]>,
    },
    /// 形态权重与这个可见图元的关节矩阵、顶点权重及投影来自同一显示帧。
    SkinMorph {
        surface: usize,
        matrices: Arc<Vec<Mat4>>,
        weights: Arc<[VertexWeights]>,
        morph_weights: Arc<[f32]>,
    },
    FrozenSkin {
        surface: usize,
        pose: Arc<FrozenSkinPose>,
        weights: Arc<[VertexWeights]>,
        /// 与该图元的冻结姿态同次绘制的形态权重。有位置形态的图元缺少此样本时不可拾取。
        morph_weights: Option<Arc<[f32]>>,
    },
    Rigid(usize, Mat4),
    /// 形态权重与对应的刚性实例一起冻结；同一 Mesh 的其他实例可有不同权重。
    RigidMorph { surface: usize, world: Mat4, weights: Arc<[f32]> },
}

#[derive(Clone)]
pub struct Brush {
    pub tool: Tool,
    pub joint: usize,
    pub radius: f32,
    pub strength: f32,
    pub visible_only: bool,
    pub mirror: bool,
    pub restrict_selection: bool,
    pub locks: Arc<Vec<bool>>,
}

#[derive(Clone, Copy)]
pub struct Selection {
    pub view: ViewProjection,
    pub cursor: Vec2,
    pub extend: bool,
    pub visible: bool,
}

/// 跨模型时在后台读取两份冻结作者文档的骨骼映射，几何与实际权重仍使用修权草稿。
pub struct ExternalTransfer {
    pub body: Arc<dyn WeightDocument>,
    pub source: Arc<AnimationDocument>,
    pub target: Arc<AnimationDocument>,
}

pub enum Operation {
    Refresh,
    Select(Selection, Option<Vec<PoseSample>>),
    Paint {
        view: ViewProjection,
        dabs: Vec<Vec2>,
        brush: Brush,
        /// 姿态数据与屏幕投影来自同一显示帧；缺省时沿用静置图元。
        pose: Option<Vec<PoseSample>>,
    },
    Set {
        joint: usize,
        amount: f32,
        locks: Arc<Vec<bool>>,
    },
    /// 本文件实时读取身体草稿，跨文件只读取点「设为来源」时冻结的身体快照。
    Transfer {
        source: usize, external: Option<ExternalTransfer>, weights: Arc<[VertexWeights]>,
        locks: Arc<Vec<bool>>, selection_only: bool, strength: f32,
    },
    /// 检查只选点，清理只移除可释放的微小影响，二者沿用相同阈值和锁表。
    Clean { threshold: f32, locks: Arc<Vec<bool>>, selection_only: bool, inspect: bool },
    History(Arc<[VertexWeights]>),
}

pub struct Prepared {
    pub surface: usize,
    pub joint: usize,
    pub weights: Arc<[VertexWeights]>,
    pub selection: Arc<[u32]>,
    /// 本次点选实际命中的原始顶点；与保留或增选后的选区分开记录。
    pub picked_vertex: Option<u32>,
    pub shaded: Option<Mesh>,
    pub heat: Mesh,
    pub peer_heat: Vec<(usize, Mesh)>,
    pub changed: usize,
}

pub struct EditRequest {
    pub surface: usize,
    pub before: Arc<[VertexWeights]>,
    pub selection: Arc<[u32]>,
    pub joint: usize,
    pub operation: Operation,
    /// 与当前图元共用蒙皮、需要刷新热力图的其他图元。它们仅显示权重，不采用当前选区。
    pub heat_peers: Vec<(usize, Arc<[VertexWeights]>)>,
}

/// 冻结文档与空间索引由后台实现持有。场景拥有草稿、历史和唯一任务槽。
pub trait WeightDocument: Send + Sync {
    fn surface_count(&self) -> usize;
    fn surface(&self, index: usize) -> &SurfaceInfo;
    /// 作者关联过期后，本次编辑以实际的标准节点为准。
    fn source_fallback_reason(&self) -> Option<&str> { None }
    /// 原始图元位置和三角形索引，用于后台确认保存后的权重仍落在同一几何上。
    fn source_geometry(&self, _surface: usize) -> Option<(&[[f32; 3]], &[u32])> { None }
    fn rigid_count(&self) -> usize;
    fn rigid_primitive(&self, index: usize) -> (usize, usize);
    /// 只检查会改变拾取几何的 POSITION 目标，法线和切线目标不需要位置样本。
    fn has_position_morph(&self, _geometry: Geometry) -> bool { false }
    /// 预先计算的文档标记，避免每笔扫描整个模型。
    fn has_position_morphs(&self) -> bool { false }
    fn rest_matrices(&self, _surface: usize) -> Option<Arc<Vec<Mat4>>> { None }
    fn rest_positions(&self, surface: usize) -> &[Vec3];
    fn rest_visible(&self, ray: Ray3d, point: Vec3, bias: f32) -> bool;
    fn prepare(&self, request: EditRequest, cancel: &AtomicBool) -> Result<Prepared, String>;
    /// 把已复制的服装网格加入目标角色草稿。写盘和历史仍由原模型作者会话处理。
    fn bind_garment(&self, _body: usize, _target: &mut feathrise_editor_animation_model::data::GlbStructure,
        _garment: &feathrise_editor_animation_model::data::GlbStructure, _node: usize,
        _root: &std::path::Path, _cancel: &AtomicBool) -> Result<(), String>
    { Err("当前蒙皮来源不支持绑定服装".into()) }
    /// 在后台生成完整 GLB 字节，交由宿主统一核对来源并纳入原有撤销与保存事务。
    fn encode_bytes(&self, draft: &[Arc<[VertexWeights]>], cancel: &AtomicBool) -> Result<Arc<Vec<u8>>, String>;
}

impl dyn WeightDocument {
    pub fn surfaces(&self) -> impl ExactSizeIterator<Item = &SurfaceInfo> {
        (0..self.surface_count()).map(|index| self.surface(index))
    }

    /// 保存后的网格索引和关节槽可重排，但每个源节点、图元、顶点和实际影响必须等价。
    /// 此方法只在后台使用，不以摘要或图元数量冒充作者数据校验。
    pub fn verify_source_geometry_and_weights(&self, saved: &dyn WeightDocument, cancel: &AtomicBool) -> Result<(), String> {
        check_active(cancel)?;
        if let Some(reason) = saved.source_fallback_reason() {
            return Err(format!("保存结果的作者关联未通过核验：{reason}"));
        }
        if self.surface_count() != saved.surface_count() { return Err("保存后的权重图元数量已变化".into()); }
        let mut maps = HashMap::<(usize, usize), Vec<usize>>::new();
        for index in 0..self.surface_count() {
            check_active(cancel)?;
            let before = self.surface(index);
            let after = saved.surface(index);
            if (before.node, before.primitive) != (after.node, after.primitive) {
                return Err("保存后的权重源节点或图元已变化".into());
            }
            let (positions, indices) = self.source_geometry(index).ok_or("来源缺少原始图元几何")?;
            let (saved_positions, saved_indices) = saved.source_geometry(index).ok_or("保存版本缺少原始图元几何")?;
            if positions.len() != saved_positions.len() || indices.len() != saved_indices.len()
                || before.original.len() != positions.len() || after.original.len() != saved_positions.len()
            { return Err("保存后的顶点或拓扑数量已变化".into()); }
            for (left, right) in positions.chunks(4096).zip(saved_positions.chunks(4096)) {
                check_active(cancel)?;
                if left != right { return Err("保存后的原始顶点位置已变化".into()); }
            }
            for (left, right) in indices.chunks(4096).zip(saved_indices.chunks(4096)) {
                check_active(cancel)?;
                if left != right { return Err("保存后的三角形拓扑已变化".into()); }
            }
            let key = (Arc::as_ptr(&before.skin) as usize, Arc::as_ptr(&after.skin) as usize);
            if !maps.contains_key(&key) { maps.insert(key, matching_joint_slots(&before.skin, &after.skin, cancel)?); }
            let slots = &maps[&key];
            for (block, (left, right)) in before.original.chunks(4096).zip(after.original.chunks(4096)).enumerate() {
                check_active(cancel)?;
                for (offset, (old, new)) in left.iter().zip(right).enumerate() {
                    if !same_influences(*old, *new, slots, after.skin.joints.len()) {
                        return Err(format!("保存后的第 {} 个顶点权重已变化", block * 4096 + offset));
                    }
                }
            }
        }
        check_active(cancel)
    }
}

fn check_active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("权重来源核验已取消".into()) } else { Ok(()) }
}

/// 以源节点而非局部槽位建立双射，同时校验父关节与逆绑定矩阵。
fn matching_joint_slots(before: &Skin, after: &Skin, cancel: &AtomicBool) -> Result<Vec<usize>, String> {
    if before.joints.len() != after.joints.len()
        || before.inverse_bindposes.len() != before.joints.len()
        || after.inverse_bindposes.len() != after.joints.len()
    { return Err("保存后的蒙皮关节或逆绑定数量已变化".into()); }
    let mut by_node = HashMap::new();
    by_node.try_reserve(after.joints.len()).map_err(|_| "无法核验关节节点")?;
    for (index, joint) in after.joints.iter().enumerate() {
        if index % 256 == 0 { check_active(cancel)?; }
        if by_node.insert(joint.node, index).is_some() { return Err("保存后的蒙皮含重复关节节点".into()); }
    }
    let parent_node = |skin: &Skin, index: Option<usize>| -> Result<Option<usize>, String> {
        index.map(|index| skin.joints.get(index).map(|joint| joint.node).ok_or_else(|| "蒙皮父关节索引无效".into())).transpose()
    };
    let mut slots = Vec::new();
    slots.try_reserve_exact(before.joints.len()).map_err(|_| "无法核验关节映射")?;
    for (index, joint) in before.joints.iter().enumerate() {
        if index % 256 == 0 { check_active(cancel)?; }
        let target = by_node.remove(&joint.node).ok_or("保存后的蒙皮关节节点已变化")?;
        if before.inverse_bindposes[index] != after.inverse_bindposes[target]
            || parent_node(before, joint.parent)? != parent_node(after, after.joints[target].parent)?
        { return Err("保存后的蒙皮父关节或逆绑定已变化".into()); }
        slots.push(target);
    }
    Ok(slots)
}

fn same_influences(before: VertexWeights, after: VertexWeights, slots: &[usize], after_count: usize) -> bool {
    let valid = |weight: &f32| weight.is_finite() && *weight >= 0.0;
    if !before.weights.iter().all(valid) || !after.weights.iter().all(valid)
        || before.weights.iter().filter(|&&weight| weight > 0.0).count()
            != after.weights.iter().filter(|&&weight| weight > 0.0).count()
    { return false; }
    for index in 0..WIDTH {
        if before.weights[index] > 0.0 && (before.joints[index] >= slots.len()
            || (0..index).any(|old| before.weights[old] > 0.0 && before.joints[old] == before.joints[index]))
            || after.weights[index] > 0.0 && (after.joints[index] >= after_count
                || (0..index).any(|old| after.weights[old] > 0.0 && after.joints[old] == after.joints[index]))
        { return false; }
    }
    before.joints.into_iter().zip(before.weights).filter(|(_, weight)| *weight > 0.0).all(|(joint, weight)| {
        slots.get(joint).is_some_and(|&target| target < after_count && after.joints.into_iter().zip(after.weights)
            .any(|(other, value)| other == target && value == weight))
    })
}

type LoadStructure = fn(Arc<feathrise_editor_animation_model::data::GlbStructure>, usize, Arc<AtomicBool>) -> GlbTask<Arc<dyn WeightDocument>>;

#[derive(Resource, Clone, Copy)]
pub struct WeightOperations {
    /// 按实际场景索引打开含同版本外链的结构；独立模型使用 Scene0。
    pub load_structure: LoadStructure,
}

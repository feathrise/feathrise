//! 编辑器原生绑骨。单个工作槽协调文件 IO 和纯 CPU 计算，复用既有候选发布流程。

use bevy::{
    prelude::{Quat, Vec3},
    tasks::AsyncComputeTaskPool,
};
use feathrise_editor_glb_model::rigging::RigSelection;
use serde_json::Value;
use std::{
    collections::HashSet,
    ops::Range,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

use super::{Bound, Detected, Landmarks, files};
use files::read_snapshot;

#[path = "rigging_native_glb.rs"]
mod glb;
pub(super) use glb::bind_manual;
#[path = "rigging_native_skeleton.rs"]
mod skeleton;
#[path = "rigging_native_weights.rs"]
mod weights;

/// 按 Scene0 网格实例和 primitive 顺序连续展开。顶点与三角形在同一场景坐标中计算。
pub(super) struct Geometry {
    pub vertices: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    pub parts: Vec<Range<usize>>,
}

fn vertex_end(start: usize, count: usize) -> Result<usize, String> {
    // u32::MAX 用作焊接图的空索引，展开后最大有效下标为 u32::MAX - 1。
    start
        .checked_add(count)
        .filter(|&end| u32::try_from(end).is_ok())
        .ok_or_else(|| "展开后的网格顶点索引超出原生绑骨的表示范围".into())
}

fn reserved<T>(count: usize, message: &'static str) -> Result<Vec<T>, String> {
    let mut values = Vec::new();
    values.try_reserve_exact(count).map_err(|_| message)?;
    Ok(values)
}

fn filled<T: Clone>(
    count: usize,
    value: T,
    message: &'static str,
    cancel: &AtomicBool,
) -> Result<Vec<T>, String> {
    files::active(cancel)?;
    let mut values = reserved(count, message)?;
    while values.len() < count {
        files::active(cancel)?;
        let batch = (count - values.len()).min(4096);
        values.resize(values.len() + batch, value.clone());
    }
    Ok(values)
}

fn push_reserved<T>(values: &mut Vec<T>, value: T, message: &'static str) -> Result<(), String> {
    values.try_reserve(1).map_err(|_| message)?;
    values.push(value);
    Ok(())
}

fn append_indices(
    values: &mut Vec<usize>,
    indices: &[usize],
    cancel: &AtomicBool,
) -> Result<(), String> {
    values.try_reserve(indices.len()).map_err(|_| "无法分配节点遍历索引")?;
    for batch in indices.chunks(4096) {
        files::active(cancel)?;
        values.extend_from_slice(batch);
    }
    Ok(())
}

fn copy_joint_name(name: &str) -> Result<String, String> {
    let mut copied = String::new();
    copied.try_reserve_exact(name.len()).map_err(|_| "无法分配骨架关节名称")?;
    copied.push_str(name);
    Ok(copied)
}

fn joint_children(joints: &[Joint], cancel: &AtomicBool) -> Result<Vec<Vec<usize>>, String> {
    let mut children = filled(joints.len(), Vec::new(), "无法分配骨架子关节表", cancel)?;
    for (child, joint) in joints.iter().enumerate() {
        files::active(cancel)?;
        if let Some(parent) = joint.parent {
            let siblings = children.get_mut(parent).ok_or("骨架父级索引越界")?;
            push_reserved(siblings, child, "无法分配骨架子关节索引")?;
        }
    }
    Ok(children)
}

fn validate_joint_parents(joints: &[Joint], cancel: &AtomicBool) -> Result<(), String> {
    let mut state = filled(joints.len(), 0_u8, "无法分配骨架父链状态", cancel)?;
    for start in 0..joints.len() {
        files::active(cancel)?;
        let mut current = Some(start);
        while let Some(index) = current {
            files::active(cancel)?;
            let mark = state.get_mut(index).ok_or("骨架父级索引越界")?;
            match *mark {
                1 => return Err("骨架父级形成循环".into()),
                2 => break,
                _ => *mark = 1,
            }
            current = joints[index].parent;
        }
        // 父链已通过验证，重新走到上次完成处即可结算，无需为深链另存路径。
        current = Some(start);
        while let Some(index) = current.filter(|&index| state[index] == 1) {
            files::active(cancel)?;
            state[index] = 2;
            current = joints[index].parent;
        }
    }
    Ok(())
}

/// 关节索引与参考 skin 的 joint 列表一致，局部变换在导出时由拟合后的场景变换求出。
#[derive(Clone)]
pub(super) struct Joint {
    pub name: String,
    pub parent: Option<usize>,
    pub position: Vec3,
    pub rotation: Quat,
}

pub(super) use feathrise_editor_glb_model::weights::VertexWeights as VertexSkin;

pub(super) async fn inspect(source: &Path, cancel: Arc<AtomicBool>) -> Result<Detected, String> {
    let bytes = Arc::new(read_snapshot(source, &cancel)?);
    inspect_bytes(bytes, None, cancel).await
}

pub(super) async fn inspect_bytes(
    bytes: Arc<Vec<u8>>,
    selection: Option<RigSelection>,
    cancel: Arc<AtomicBool>,
) -> Result<Detected, String> {
    AsyncComputeTaskPool::get()
        .spawn(async move {
            let model = glb::decode_selection(bytes, selection.as_ref(), &cancel)?;
            let (landmarks, warnings) = skeleton::estimate(&model.geometry, &cancel)?;
            Ok(Detected {
                landmarks,
                warnings,
            })
        })
        .await
}

pub(super) async fn bind(
    source: &Path,
    reference: Value,
    landmarks: &Landmarks,
    output: &Path,
    cancel: Arc<AtomicBool>,
) -> Result<Bound, String> {
    let bytes = Arc::new(read_snapshot(source, &cancel)?);
    let (glb, receipt) = bind_bytes(bytes, None, reference, landmarks, Arc::clone(&cancel)).await?;
    files::active(&cancel)?;
    glb.write(output, &cancel)?;
    Ok(receipt)
}

pub(super) async fn finish_blender_skin(
    staged: &Path,
    output: &Path,
    cancel: Arc<AtomicBool>,
) -> Result<(), String> {
    let staged = staged.to_owned();
    let output = output.to_owned();
    AsyncComputeTaskPool::get()
        .spawn(async move { glb::finish_blender_skin(&staged, &output, &cancel) })
        .await
}

pub(super) async fn bind_draft(
    bytes: Arc<Vec<u8>>,
    selection: RigSelection,
    reference: Value,
    expected: HashSet<String>,
    landmarks: &Landmarks,
    cancel: Arc<AtomicBool>,
) -> Result<(Vec<u8>, Bound), String> {
    let (glb, receipt) = bind_bytes(bytes, Some(selection.clone()), reference, landmarks, Arc::clone(&cancel)).await?;
    let bytes = AsyncComputeTaskPool::get().spawn(async move {
        let bytes = glb.into_bytes(&cancel)?;
        glb::verify_selection(&bytes, &selection, &expected, &cancel)?;
        Ok::<_, String>(bytes)
    }).await?;
    Ok((bytes, receipt))
}

async fn bind_bytes(
    bytes: Arc<Vec<u8>>,
    selection: Option<RigSelection>,
    reference: Value,
    landmarks: &Landmarks,
    cancel: Arc<AtomicBool>,
) -> Result<(glb::GlbOutput, Bound), String> {
    let landmarks = landmarks.clone();
    let computing = Arc::clone(&cancel);
    // 等待计算时归还 IO 线程，整个候选仍占据原工作槽。取消或过期的工作无法发布。
    AsyncComputeTaskPool::get()
        .spawn(async move {
            let model = glb::decode_selection(bytes, selection.as_ref(), &computing)?;
            let reference = glb::reference(&reference, &computing)?;
            let joints = skeleton::fit(&model.geometry, &reference, &landmarks, &computing)?;
            let (weights, warnings) = weights::solve(&model.geometry, &joints, &computing)?;
            let receipt = Bound {
                warnings,
                joints: joints.len(),
                vertices: weights.len(),
            };
            let glb = glb::encode(model, &joints, &weights, &computing)?;
            Ok::<_, String>((glb, receipt))
        })
        .await
}

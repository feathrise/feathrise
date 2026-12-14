//! 人形绑骨后台的检查、生成、再验证与发布。调用方只在单个 IO 工作槽运行这些入口。

use crate::files;
use feathrise_editor_glb_model::{
    GlbTask,
    rigging::{
        AnimationAsset, BlenderLocator, DraftRigCandidate, Inspection, Landmarks, PreparedRig,
        PublishedRig, RigBackend, RigReference, RigSelection, RigSource, RiggingOperations,
    },
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

#[path = "rigging_blender.rs"]
mod blender;
#[path = "rigging_humanoid.rs"]
mod humanoid;
#[path = "rigging_native.rs"]
mod native;
#[cfg(test)]
#[path = "rigging_backend_tests.rs"]
mod tests;

const LANDMARKS: [&str; 17] = [
    "head",
    "neck",
    "hips",
    "left_shoulder",
    "left_elbow",
    "left_wrist",
    "left_hip",
    "left_knee",
    "left_ankle",
    "left_toe",
    "right_shoulder",
    "right_elbow",
    "right_wrist",
    "right_hip",
    "right_knee",
    "right_ankle",
    "right_toe",
];

struct RigInput {
    root: PathBuf,
    source: files::FrozenAsset,
    backend: RigBackend,
}

struct DraftRigInput {
    root: PathBuf,
    source: Arc<Vec<u8>>,
    selection: RigSelection,
}

impl RigSource for DraftRigInput {
    fn bind(
        self: Arc<Self>,
        reference: RigReference,
        landmarks: Landmarks,
        _locate_blender: BlenderLocator,
        cancel: Arc<AtomicBool>,
    ) -> GlbTask<PreparedRig> {
        Box::pin(async move { bind_draft(self, reference, &landmarks, cancel).await })
    }
}

impl RigSource for RigInput {
    fn bind(
        self: Arc<Self>,
        reference: RigReference,
        landmarks: Landmarks,
        locate_blender: BlenderLocator,
        cancel: Arc<AtomicBool>,
    ) -> GlbTask<PreparedRig> {
        Box::pin(async move { bind(self, reference, &landmarks, locate_blender, cancel).await })
    }
}

#[derive(Serialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum Request<'a> {
    Inspect {
        input: &'a Path,
        report: &'a Path,
    },
    Bind {
        input: &'a Path,
        reference: &'a Path,
        report: &'a Path,
        landmarks: &'a Landmarks,
        output_blend: &'a Path,
        export_plugin: &'a Path,
    },
}

#[derive(Deserialize)]
struct Detected {
    landmarks: Landmarks,
    warnings: Vec<String>,
}

#[derive(Deserialize)]
struct Bound {
    warnings: Vec<String>,
    joints: usize,
    vertices: usize,
}

#[derive(Deserialize)]
struct BlenderBound {
    #[serde(flatten)]
    bound: Bound,
    staged_weights: bool,
}

pub(super) fn operations() -> RiggingOperations {
    RiggingOperations {
        bind_manual: native::bind_manual,
        catalog,
        inspect: |root, path, backend, locate_blender, cancel| {
            Box::pin(async move { inspect(&root, &path, backend, locate_blender, cancel).await })
        },
        inspect_draft: |root, source, selection, backend, _locate_blender, cancel| {
            Box::pin(async move { inspect_draft(&root, source, selection, backend, cancel).await })
        },
    }
}

async fn inspect_draft(
    asset_root: &Path,
    source: Arc<Vec<u8>>,
    selection: RigSelection,
    backend: RigBackend,
    cancel: Arc<AtomicBool>,
) -> Result<Inspection, String> {
    if backend != RigBackend::Native {
        return Err("场景选区绑骨暂不支持 Blender 后端，请使用原生后端".into());
    }
    let root = files::checked_root(asset_root)?;
    let mut detected = native::inspect_bytes(
        Arc::clone(&source),
        Some(selection.clone()),
        Arc::clone(&cancel),
    ).await?;
    check_landmarks(&detected.landmarks)?;
    let animations = reference_catalog(&root, backend, &mut detected.warnings, &cancel)?;
    Ok(Inspection {
        input: Arc::new(DraftRigInput { root, source, selection }),
        landmarks: detected.landmarks,
        animations,
        warnings: detected.warnings,
    })
}

struct Reference {
    document: serde_json::Value,
    joints: HashSet<String>,
    frozen: Option<files::FrozenAsset>,
}

/// 文件和选区共用同一个输入边界。只有真正选了工程文件才读盘并冻结它。
fn prepare_reference(
    root: &Path,
    snapshot: &Path,
    source: RigReference,
    backend: RigBackend,
    cancel: &AtomicBool,
) -> Result<Reference, String> {
    files::active(cancel)?;
    let (document, frozen) = match source {
        RigReference::Humanoid if backend == RigBackend::Native => (humanoid::reference(), None),
        RigReference::Humanoid => return Err("使用 Blender 绑骨时请选择工程中的参考动作".into()),
        RigReference::File(path) => {
            let frozen = files::snapshot(root, &path, snapshot, cancel)?;
            (files::glb_json(snapshot)?, Some(frozen))
        }
    };
    let (_, joints) = files::mixamo_skin(&document)
        .ok_or_else(|| "所选 GLB 缺少可用的 Mixamo 人形参考骨架".to_owned())?;
    Ok(Reference { document, joints, frozen })
}

async fn bind_draft(
    input: Arc<DraftRigInput>,
    reference: RigReference,
    landmarks: &Landmarks,
    cancel: Arc<AtomicBool>,
) -> Result<PreparedRig, String> {
    check_landmarks(landmarks)?;
    let stage = files::Stage::new(&input.root)?;
    let reference = prepare_reference(
        &input.root, &stage.path("reference.glb"), reference, RigBackend::Native, &cancel,
    )?;
    let expected_joints = reference.joints.len();
    let (bytes, bound) = native::bind_draft(
        Arc::clone(&input.source),
        input.selection.clone(),
        reference.document,
        reference.joints,
        landmarks,
        Arc::clone(&cancel),
    ).await?;
    if bound.joints != expected_joints || bound.vertices == 0 {
        return Err("蒙皮回执的关节或顶点数量不匹配".into());
    }
    let Bound { warnings, joints, vertices } = bound;
    Ok(PreparedRig::new_draft(joints, vertices, move |cancel| {
        // 参考动作在计算期间可能变化，采用候选前仍由后台工作槽核对原始快照。
        files::active(cancel)?;
        if let Some(frozen) = &reference.frozen {
            files::check_frozen(&input.root, frozen, cancel)?;
        }
        Ok(DraftRigCandidate::new(
            Arc::clone(&input.source),
            input.selection.clone(),
            Arc::new(bytes),
            warnings,
        ))
    }))
}

fn catalog(root: &Path, cancel: &AtomicBool) -> Result<Vec<AnimationAsset>, String> {
    files::catalog(&files::checked_root(root)?, cancel)
}

fn reference_catalog(
    root: &Path,
    backend: RigBackend,
    warnings: &mut Vec<String>,
    cancel: &AtomicBool,
) -> Result<Vec<AnimationAsset>, String> {
    match files::catalog(root, cancel) {
        // 原生人形不依赖工程动作。索引读取失败仍可校正和生成，但取消必须照常生效。
        Err(error) if backend == RigBackend::Native => {
            files::active(cancel)?;
            warnings.insert(0, format!("无法读取参考动作，仍可用内置标准人形。{error}"));
            Ok(Vec::new())
        }
        result => result,
    }
}

async fn inspect(
    asset_root: &Path,
    model_path: &str,
    backend: RigBackend,
    locate_blender: BlenderLocator,
    cancel: Arc<AtomicBool>,
) -> Result<Inspection, String> {
    let root = files::checked_root(asset_root)?;
    let stage = files::Stage::new(&root)?;
    let input = stage.path("model.glb");
    let source = files::snapshot(&root, model_path, &input, &cancel)?;
    let mut detected = match backend {
        RigBackend::Native => native::inspect(&input, Arc::clone(&cancel)).await?,
        RigBackend::Blender => {
            files::check_input_model(&input)?;
            let report = stage.path("report.json");
            blender::execute(
                &stage,
                &Request::Inspect {
                    input: &input,
                    report: &report,
                },
                &report,
                false,
                locate_blender,
                &cancel,
            )?
        }
    };
    check_landmarks(&detected.landmarks)?;
    let animations = reference_catalog(&root, backend, &mut detected.warnings, &cancel)?;
    Ok(Inspection {
        input: Arc::new(RigInput {
            root,
            source,
            backend,
        }),
        landmarks: detected.landmarks,
        animations,
        warnings: detected.warnings,
    })
}

async fn bind(
    input: Arc<RigInput>,
    reference: RigReference,
    landmarks: &Landmarks,
    locate_blender: BlenderLocator,
    cancel: Arc<AtomicBool>,
) -> Result<PreparedRig, String> {
    check_landmarks(landmarks)?;
    let stage = files::Stage::new(&input.root)?;
    let model_path = stage.path("model.glb");
    let reference_snapshot = stage.path("reference.glb");
    let ordinary_glb = stage.path("rigged.glb");
    let mut output_name = "rigged.glb";
    // 关节点校正期间源资产可能被 Blender 重导出。只对当时查看的精确原件套用关节点。
    let source = files::snapshot(&input.root, &input.source.relative, &model_path, &cancel)?;
    if source != input.source {
        return Err("模型已在外部更新，请重新检查关节点后再绑骨".into());
    }
    let reference = prepare_reference(
        &input.root, &reference_snapshot, reference, input.backend, &cancel,
    )?;
    // 检测时冻结后端，关节点始终交还产生它们的同一套拟合流程。
    let bound = match input.backend {
        RigBackend::Native => {
            native::bind(&model_path, reference.document, landmarks, &ordinary_glb, Arc::clone(&cancel)).await?
        }
        RigBackend::Blender => {
            let export_plugin = blender::export_plugin(&stage)?;
            let report = stage.path("report.json");
            let output_blend = stage.path("rigged.blend");
            let export: BlenderBound = blender::execute(
                &stage,
                &Request::Bind {
                    input: &model_path,
                    reference: &reference_snapshot,
                    report: &report,
                    landmarks,
                    output_blend: &output_blend,
                    export_plugin: &export_plugin,
                },
                &report,
                true,
                locate_blender,
                &cancel,
            )?;
            if export.staged_weights {
                output_name = "verified-rigged.glb";
                native::finish_blender_skin(&ordinary_glb, &stage.path(output_name), Arc::clone(&cancel)).await?;
            }
            export.bound
        }
    };
    // 核对后台回执，再独立验证暂存 GLB 的实际骨架和蒙皮结构。
    if bound.joints != reference.joints.len() || bound.vertices == 0 {
        return Err("蒙皮回执的关节或顶点数量不匹配".into());
    }
    files::active(&cancel)?;
    files::check_output_model(&stage.path(output_name), &reference.joints, &cancel)?;
    files::active(&cancel)?;
    let Bound {
        warnings,
        joints,
        vertices,
    } = bound;
    Ok(PreparedRig::new(joints, vertices, move |cancel| {
        let root = &input.root;
        let source = &input.source;
        // 采用完整候选后再次核对模型及可选参考文件的精确字节，再无覆盖地落盘。
        files::check_frozen(root, source, cancel)?;
        if let Some(frozen) = &reference.frozen {
            files::check_frozen(root, frozen, cancel)?;
        }
        let path = files::publish(&stage.path(output_name), root, source, cancel)?;
        Ok(PublishedRig { path, warnings })
    }))
}

fn check_landmarks(landmarks: &Landmarks) -> Result<(), String> {
    if landmarks.len() != LANDMARKS.len()
        || LANDMARKS.iter().any(|key| {
            landmarks
                .get(*key)
                .is_none_or(|point| point.iter().any(|value| !value.is_finite()))
        })
    {
        return Err("人形关节点缺失或坐标无效，请重新检查模型".into());
    }
    Ok(())
}

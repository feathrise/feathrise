//! 人形绑骨的任务入口、检测回执与待发布结果。

pub mod types;
pub mod resources;
pub mod manual;

use crate::GlbTask;
use bevy::prelude::Resource;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

pub type Landmarks = BTreeMap<String, [f32; 3]>;
/// 选区使用冻结 GLB 的场景与网格节点索引，不依赖运行时实体编号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RigSelection {
    pub scene: usize,
    pub nodes: Vec<usize>,
}

// 来源由宿主在每次后台任务开始时提供，模型库只在 Blender 后端调用。
pub type BlenderLocator = Box<dyn FnOnce() -> Result<PathBuf, String> + Send>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RigBackend {
    #[default]
    Native,
    Blender,
}

/// 内置静置骨架没有工程文件身份，不能用空路径或虚构的 GLB 名代替。
pub enum RigReference {
    Humanoid,
    File(String),
}

/// 检测时冻结源文件及所用后端，生成时把校正点交还同一个来源。
pub trait RigSource: Send + Sync {
    fn bind(
        self: Arc<Self>,
        reference: RigReference,
        landmarks: Landmarks,
        locate_blender: BlenderLocator,
        cancel: Arc<AtomicBool>,
    ) -> GlbTask<PreparedRig>;
}

pub struct AnimationAsset {
    pub path: String,
    pub clips: Vec<String>, // 顺序与 glTF animations 数组一致，包含未命名动作的真实序号。
    pub can_reference: bool,
}

pub struct Inspection {
    pub input: Arc<dyn RigSource>,
    pub landmarks: Landmarks,
    pub animations: Vec<AnimationAsset>,
    pub warnings: Vec<String>,
}

pub struct PublishedRig {
    pub path: String,
    pub warnings: Vec<String>,
}

type Publish = Box<dyn FnOnce(&AtomicBool) -> Result<PublishedRig, String> + Send + Sync>;
type FinishDraft = Box<dyn FnOnce(&AtomicBool) -> Result<DraftRigCandidate, String> + Send + Sync>;

/// 草稿候选只认产生它的源快照和选区；实例、场景修订与投影仍由宿主核对。
pub struct DraftRigCandidate {
    source: Arc<Vec<u8>>,
    selection: RigSelection,
    bytes: Arc<Vec<u8>>,
    warnings: Vec<String>,
}

impl DraftRigCandidate {
    pub fn new(
        source: Arc<Vec<u8>>,
        selection: RigSelection,
        bytes: Arc<Vec<u8>>,
        warnings: Vec<String>,
    ) -> Self {
        Self { source, selection, bytes, warnings }
    }

    pub fn into_matching(
        self,
        source: &Arc<Vec<u8>>,
        selection: &RigSelection,
    ) -> Result<(Arc<Vec<u8>>, Vec<String>), String> {
        if !Arc::ptr_eq(&self.source, source) || &self.selection != selection {
            return Err("绑骨期间模型草稿或选区已变更，请重新检查".into());
        }
        Ok((self.bytes, self.warnings))
    }
}

enum RigOutput {
    File(Publish),
    Draft(FinishDraft),
}

/// 暂存结果携带一次发布权。会话校验通过后，场景才把它交给原 IO 工作槽。
pub struct PreparedRig {
    pub joints: usize,
    pub vertices: usize,
    output: RigOutput,
}

impl PreparedRig {
    pub fn new(
        joints: usize,
        vertices: usize,
        publish: impl FnOnce(&AtomicBool) -> Result<PublishedRig, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            joints,
            vertices,
            output: RigOutput::File(Box::new(publish)),
        }
    }

    pub fn new_draft(
        joints: usize,
        vertices: usize,
        finish: impl FnOnce(&AtomicBool) -> Result<DraftRigCandidate, String> + Send + Sync + 'static,
    ) -> Self {
        Self { joints, vertices, output: RigOutput::Draft(Box::new(finish)) }
    }

    pub fn publish(self, cancel: &AtomicBool) -> Result<PublishedRig, String> {
        match self.output {
            RigOutput::File(publish) => publish(cancel),
            RigOutput::Draft(_) => Err("场景草稿绑骨结果不能另存为独立模型".into()),
        }
    }

    pub fn into_draft(self, cancel: &AtomicBool) -> Result<DraftRigCandidate, String> {
        match self.output {
            RigOutput::Draft(finish) => finish(cancel),
            RigOutput::File(_) => Err("独立模型绑骨结果不是场景草稿".into()),
        }
    }
}

type Inspect =
    fn(PathBuf, String, RigBackend, BlenderLocator, Arc<AtomicBool>) -> GlbTask<Inspection>;
type InspectDraft = fn(
    PathBuf,
    Arc<Vec<u8>>,
    RigSelection,
    RigBackend,
    BlenderLocator,
    Arc<AtomicBool>,
) -> GlbTask<Inspection>;

#[derive(Resource, Clone, Copy)]
pub struct RiggingOperations {
    /// 手工骨架由工作台结构事务在后台直接绑定到当前草稿，保留节点与动作地址。
    pub bind_manual: fn(&mut feathrise_editor_animation_model::data::GlbStructure) -> Result<(), String>,
    pub catalog: fn(&Path, &AtomicBool) -> Result<Vec<AnimationAsset>, String>,
    pub inspect: Inspect,
    pub inspect_draft: InspectDraft,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_candidate_only_accepts_the_frozen_source_and_selection() {
        let source = Arc::new(vec![1, 2, 3]);
        let selection = RigSelection { scene: 0, nodes: vec![1] };
        let candidate = || DraftRigCandidate::new(
            Arc::clone(&source), selection.clone(), Arc::new(vec![4]), vec!["warning".into()],
        );
        assert!(candidate().into_matching(&Arc::new(vec![1, 2, 3]), &selection).is_err());
        assert!(candidate().into_matching(&source, &RigSelection { scene: 0, nodes: vec![2] }).is_err());
        let (bytes, warnings) = candidate().into_matching(&source, &selection).unwrap();
        assert_eq!(bytes.as_slice(), &[4]);
        assert_eq!(warnings, ["warning"]);
    }
}

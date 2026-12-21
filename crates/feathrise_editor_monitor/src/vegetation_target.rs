//! 诊断页只决定观察目标：工程分类显式绑定，普通工程按当前作者层提供通用入口。

use feathrise_fps_display::{LodControlContent, LodControlPresetBindings};
use feathrise_scene_content::{SceneVegetationKind, SceneVegetationLayer};
use feathrise_editor_monitor_model::VegetationSource;

pub(super) fn target_layer<'a>(
    source: VegetationSource<'a>,
    bindings: Option<&LodControlPresetBindings>,
    content: LodControlContent,
    kind: SceneVegetationKind,
) -> Option<&'a SceneVegetationLayer> {
    if let Some(profile) = bindings.and_then(|bindings| bindings.profile(content)) {
        return source.asset?.layers.iter().find(|layer| {
            layer.kind == kind && layer.runtime_profile.as_deref() == Some(profile)
        });
    }
    // 只复用两种后端的首个既有页面，避免同一自定义层同时受多个分类掩码争抢。
    if !matches!((content, kind),
        (LodControlContent::OrdinaryGrass, SceneVegetationKind::Blade)
        | (LodControlContent::Trees, SceneVegetationKind::Mesh)) {
        return None;
    }
    let selected = source.selected?;
    if bindings.is_some_and(|bindings| bindings.iter().any(|(_, profile)| {
        selected.output.runtime_profile.as_deref() == Some(profile)
    })) {
        return None; // 显式分类拥有该层时，通用回退不得再用另一份掩码争抢。
    }
    (selected.output.kind == kind).then_some(selected.output)
}

//! GLB、时间轴与权重共用一条文件历史。只读取操作自带的编号和来源，不按当前选区反查。

use super::{EditorLocale, label};
use feathrise_editor_animation_model::resources::{Edit, StructureOrigin};

pub(super) fn describe(edit: &Edit, locale: EditorLocale) -> String {
    let tr = |zh, en| label(locale, zh, en);
    let clip = tr("片段", "Clip");
    let node = tr("节点", "Node");
    match edit {
        Edit::Structure { origin, .. } => match origin {
            StructureOrigin::General => tr("修改模型结构", "Edit model structure"),
            StructureOrigin::Weights => tr("修改蒙皮权重", "Edit skin weights"),
            StructureOrigin::ObjectImport => tr("导入模型内容", "Import model content"),
            StructureOrigin::MaterialImport => tr("导入材质或纹理", "Import material or texture"),
            StructureOrigin::BatchRename => tr("批量重命名", "Batch rename"),
            StructureOrigin::ClipCopies => tr("批量复制动画", "Duplicate clips"),
            StructureOrigin::Cleanup(_) => tr("清理未引用资源", "Remove unused resources"),
        }.into(),
        Edit::MaterialSlot(change) => {
            let slot = change.slot();
            format!("{} · {node} {} / {} {}", tr("修改材质槽", "Edit material slot"), slot.node,
                tr("图元", "Primitive"), slot.primitive)
        }
        Edit::JointLimit { node: id, .. } =>
            format!("{} · {node} {id}", tr("修改关节限制", "Edit joint limits")),
        Edit::MeshGeometry { node: id, .. } =>
            format!("{} · {node} {id}", tr("编辑网格", "Edit mesh")),
        Edit::AppendClip(value) => format!("{} · {}", tr("新建动画", "Create clip"), value.name),
        Edit::AppendClips { clips, replacements, generated, .. } => {
            let action = if *generated { tr("生成动画", "Generate clips") }
                else { tr("导入动画", "Import clips") };
            format!("{action} × {}", clips.len() + replacements.len())
        }
        Edit::RenameClip { before, after, .. } =>
            format!("{} · {before} → {after}", tr("重命名动画", "Rename clip")),
        Edit::ClipSlot { snapshot, insert_forward, .. } => {
            let action = if *insert_forward { tr("复制动画", "Duplicate clip") }
                else { tr("删除动画", "Delete clip") };
            format!("{action} · {}", snapshot.clip.name)
        }
        Edit::Event { clip: id, index, .. } =>
            format!("{} · {clip} {id} / {}", tr("编辑动画事件", "Edit clip event"), index),
        Edit::Channels { clip: id, .. } =>
            format!("{} · {clip} {id}", tr("编辑动画曲线", "Edit animation curves")),
        Edit::Key { clip: id, channel, .. } | Edit::Interpolation { clip: id, channel, .. } => {
            let action = if matches!(edit, Edit::Key { .. }) { tr("编辑关键帧", "Edit keyframe") }
                else { tr("修改插值", "Change interpolation") };
            format!("{action} · {clip} {id} / {} {channel}", tr("通道", "Channel"))
        }
    }
}

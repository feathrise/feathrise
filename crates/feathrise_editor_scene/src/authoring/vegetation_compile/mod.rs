//! 地形植被画布的单任务调度、迟到拒收与同修订原子采用。编译与贡献查询由地表插件提供。

mod resources;
#[cfg(test)]
mod tests;

use bevy::prelude::*; // AsyncComputeTaskPool、ECS资源和日志。
use bevy::tasks::AsyncComputeTaskPool; // 整图多层编译不得阻塞帧主线程。
use bevy::tasks::futures::check_ready; // Update只非阻塞探测任务完成值。

pub(crate) use feathrise_editor_surface_model::vegetation::{CompiledDensityImage, CompiledDensityStats};
use feathrise_editor_surface_model::vegetation::VegetationCompiler;
pub(crate) use resources::{VegetationCompileSource, VegetationCompileState, density_canvas_is_active};

use super::resources::{EditorAuthoringSession, VegetationBrushStroke}; // 当前草稿、笔划和作者/编译修订身份。
use crate::resources::SceneEditorState; // 失败、完成和等待状态回显。

/// 作者修订变化时启动最多一个完整编译任务；在途旧任务结束前只合并最新期望身份。
pub(crate) fn start_vegetation_compile(
    session: Res<EditorAuthoringSession>,
    editor: Res<SceneEditorState>,
    compiler: Option<Res<VegetationCompiler>>,
    mut state: ResMut<VegetationCompileState>,
) {
    let Some(draft) = session.draft.as_ref() else {
        state.invalidate(); // 没有草稿时旧任务结果不得获得采用资格。
        return;
    };
    if draft.vegetation.is_none() {
        state.invalidate(); // 当前场景没有通用植被作者文件。
        return;
    }
    state.desired_scene_id = Some(draft.scene_id.clone()); // 每帧只写轻量稳定身份。
    state.desired_revision = session.vegetation_revision; // 合并笔划期间连续修订到最新值。
    let Some(source) = VegetationCompileSource::capture(&session) else { state.invalidate(); return; };
    state.desired_source = Some(source.clone()); // 连续刷印也按单飞槽编译，不为每帧新建任务。
    if session.vegetation_compiled_revision == session.vegetation_revision
        || state.task.is_some()
        || (state.failed_scene_id.as_ref() == Some(&draft.scene_id)
            && state.failed_revision == Some(session.vegetation_revision))
    {
        return; // 当前已编译、任务在途或同修订已确定失败都不重复启动。
    }
    let vegetation = draft
        .vegetation
        .as_ref()
        .expect("上方已确认植被存在")
        .clone(); // 描述符很小，可作为任务不可变快照。
    let densities = draft.vegetation_author_densities.clone(); // BTreeMap只克隆键与Arc，不复制R8像素。
    // 保存或切换画布后会重建预览与冲突诊断。无作者修改时在后台比对已保存的 R8，
    // 相同输出复用原句柄。作者操作仍完整派生，覆盖路径或分辨率变化但像素相同的情况。
    let baseline = (!editor.dirty && !session.has_scene_data_changes()).then(|| draft.vegetation_densities.clone());
    let revision = session.vegetation_revision; // 任务输入修订。
    let world_min = draft.terrain_manifest().world_min;
    let world_max = draft.terrain_manifest().world_max;
    let compiler = compiler.as_deref().copied();
    state.task = Some(AsyncComputeTaskPool::get().spawn(async move {
        // 只有实际请求编译的场景需要插件。缺失时按本修订失败处理，让保存和关闭能收到回执。
        let Some(compiler) = compiler else { return (source, revision, Err("缺少地形植被编译插件".into())); };
        let mut result = (compiler.compile)(&vegetation, &densities, world_min, world_max);
        if let (Ok(compiled), Some(previous)) = (&mut result, baseline) {
            for (id, output) in &mut compiled.outputs {
                if let Some(old) = previous.get(id) && old == output {
                    *output = old.clone();
                }
            }
        }
        (source, revision, result) // 场景/网格/结构共同冻结，像素新修订不会饿死完整预览。
    }));
}

/// 同一作者来源的完整结果可连续预览；保存仍等待编译修订追上最后一枚刷印。
pub(crate) fn poll_vegetation_compile(
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut state: ResMut<VegetationCompileState>,
    stroke: Option<Res<VegetationBrushStroke>>,
) {
    let Some(task) = state.task.as_mut() else {
        return; // 稳定帧没有任务时常数成本退出。
    };
    let Some((source, revision, result)) = check_ready(task) else {
        return; // 非阻塞轮询，未完成不等待线程。
    };
    state.task = None; // CPU密集任务已经真正结束，下一帧才允许启动新修订。
    let current = session
        .draft
        .as_ref()
        .is_some_and(|draft| draft.scene_id == source.scene_id)
        && state.desired_scene_id.as_ref() == Some(&source.scene_id)
        && state.desired_source.as_ref() == Some(&source)
        && VegetationCompileSource::capture(&session).as_ref() == Some(&source)
        && (revision == session.vegetation_revision || (revision < session.vegetation_revision
            && stroke.as_ref().is_some_and(|stroke| stroke.active))); // 仅连续刷印可采用中间结果；松笔后撤销等操作仍拒收迟到输出。
    if !current {
        return; // 迟到完整结果无任何草稿、ECS或文件副作用。
    }
    match result {
        Ok(compiled) => {
            let Some(draft) = session.draft.as_mut() else {
                return; // 上方身份判断后的防御性借用门。
            };
            for (id, output) in &compiled.outputs {
                if draft.vegetation_densities.get(id).is_none_or(|old| !std::sync::Arc::ptr_eq(old, output)) {
                    draft.vegetation_dirty_layers.insert(id.clone());
                }
            }
            draft.vegetation_densities = compiled.outputs; // 一次替换所有正式层，绝不发布半组结果。
            draft.vegetation_nonzero_layers = compiled.nonzero_output_ids; // 后台完成的非零身份与R8同次采用，预览无需在主线程重扫像素。
            draft.vegetation_density_stats = compiled.output_stats; // F4只读取同修订常数统计，不在显示帧重新遍历R8。
            draft.vegetation_conflicts = compiled.conflicts; // 冲突预览与正式输出保持同修订。
            session.vegetation_compiled_revision = revision; // 实际模型与Blade Image只观察完成修订。
            session.vegetation_compiled_structure_revision = source.structure_revision;
            state.failed_scene_id = None; // 新修订成功解除旧错误门。
            state.failed_revision = None; // 后续作者变化可继续编译。
            editor.status = format!(
                "植被作者图层修订{revision}已编译为正式运行时层；四级LOD、风场与贴地继续复用现有系统"
            ); // 明确说明没有为作者层新建低配运行时。
        }
        Err(error) => {
            state.failed_scene_id = Some(source.scene_id.clone()); // 同一坏修订不再每帧重试。
            state.failed_revision = Some(revision); // 新笔划或参数变化自然解除门。
            editor.status = format!("植被作者图层编译失败：{error}"); // 保留上一完整正式输出和画面。
            error!("{}", editor.status); // 每个失败修订只记录一次日志。
        }
    }
}

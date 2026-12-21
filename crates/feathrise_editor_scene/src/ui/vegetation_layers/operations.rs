//! 植被作者图层结构与参数的原子变换。

use feathrise_scene_content::VegetationPresetRegistry;
use feathrise_editor_scene_model::vegetation::layers::{LayerEdit, NewLayerCanvas, VegetationLayerWrites, validate_density_table};
use crate::authoring::{EditorAuthoringSession, EditorCommand, EditorSceneDraft, VegetationAuthoringChange}; // 每次结构操作以完整描述和Arc表的一条命令撤销。
use crate::resources::SceneEditorState; // 修改后进入统一脏状态与后台编译修订。
use crate::types::EditorAction; // 静态BSN按钮到结构变换的稳定枚举。

/// 一次按钮操作完成后的选中层与用户可见说明。
pub(super) struct VegetationMutationOutcome {
    pub(super) selected: Option<usize>, // 删除最后一层时为None。
    pub(super) status: String,          // 只有真正采用或明确无操作后才返回。
}

/// 只认已经采用的当前网格画布；空作者列表合法，尚未读取的文件不能用默认值替代。
pub(crate) fn vegetation_canvas_unavailable(
    editor: &SceneEditorState,
    draft: &EditorSceneDraft,
) -> Option<&'static str> {
    if let Some(reason) = crate::authoring::layer_categories::edit_error(draft, true) {
        return Some(reason);
    }
    if draft.terrain_documents.loading {
        return Some("正在载入网格作者画布；完成后可新建植被作者层。");
    }
    if let Some(active) = draft.terrain_documents.active.as_ref() {
        if editor.terrain_canvas_target.as_ref() != Some(&active.definition.id) {
            return Some("请先在场景树选择一个网格，再新建植被作者层。");
        } // 切换选择而旧画布尚未停放时，也不能把新层写到旧网格。
    } else if editor.terrain_canvas_target.is_some() {
        return Some("正在切换地形作者画布；完成后可新建植被作者层。");
    }
    let Some(vegetation) = draft.vegetation.as_ref() else {
        return Some("当前网格植被作者数据尚未就绪；请查看底栏详情。");
    };
    if vegetation.authoring.is_none() {
        return Some("当前网格植被作者图层尚未载入；请查看底栏详情。");
    }
    None // 有效文件的layers为空时仍允许第一次后台建层，不依赖已有正式输出。
}

/// 判断动作是否必须由持有可变草稿的作者图层系统消费。
pub(super) fn is_vegetation_authoring_action(action: EditorAction) -> bool {
    matches!(
        action,
        EditorAction::VegetationAddLayer
            | EditorAction::VegetationConfirmPresetChange
            | EditorAction::VegetationDuplicateLayer
            | EditorAction::VegetationDeleteSelected
            | EditorAction::VegetationMoveUp
            | EditorAction::VegetationMoveDown
            | EditorAction::VegetationToggleEnabled
            | EditorAction::VegetationToggleLocked
            | EditorAction::VegetationNewGroup
            | EditorAction::VegetationNextGroup
            | EditorAction::VegetationCycleGroupMode
            | EditorAction::VegetationCycleMergeMode
    )
}

/// 在局部副本上完成一次结构变换，完整校验成功后才原子替换当前草稿。
pub(super) fn apply_vegetation_authoring_action(
    action: EditorAction,
    editor: &mut SceneEditorState,
    session: &mut EditorAuthoringSession,
    preset_registry: Option<&VegetationPresetRegistry>,
    canvas: Option<NewLayerCanvas>,
    writes: Option<&VegetationLayerWrites>,
) -> Result<VegetationMutationOutcome, String> {
    if session.saving || session.vegetation_cross_busy {
        return Err("保存期间不能修改植被作者图层".to_owned());
    }
    let replacement = if action == EditorAction::VegetationConfirmPresetChange {
        let request = editor.vegetation_preset_change.as_ref()
            .filter(|request| request.matches(editor, session))
            .ok_or("原植被图层已变化，请重新开始更换")?;
        let draft = session.draft.as_ref().ok_or("场景作者数据尚未就绪")?;
        let selected = crate::authoring::selected_vegetation_layer(draft, editor.selected_vegetation_layer)
            .ok_or("选择的作者图层不存在")?;
        request.validate_layer(draft, selected.author.locked)?;
        Some(request.candidate(preset_registry).ok_or("请在当前植被预设库中选择新预设")?)
    } else {
        None
    };
    let (folder, before_outputs, before, before_densities) = {
        let draft = session
            .draft
            .as_ref()
            .ok_or_else(|| "场景作者数据尚未就绪".to_owned())?;
        if let Some(message) = vegetation_canvas_unavailable(editor, draft) {
            return Err(message.to_owned());
        }
        let vegetation = draft
            .vegetation
            .as_ref()
            .ok_or_else(|| "当前场景没有正式植被层".to_owned())?;
        let authoring = vegetation
            .authoring
            .as_ref()
            .ok_or_else(|| "当前场景尚未建立植被作者图层".to_owned())?;
        (
            draft.terrain_folder().to_owned(),                      // 新层作者源继续留在本场景私有目录。
            vegetation.layers.clone(),                 // 首次使用新预设时与作者结构同次扩展。
            authoring.clone(),                         // 小型JSON描述完整复制便于失败不污染草稿。
            draft.vegetation_author_densities.clone(), // 只复制Arc句柄，不复制R8整图。
        )
    };
    let mut after_outputs = before_outputs.clone(); // 失败前只修改局部副本，正式输出不会半插入。
    let mut after = before.clone();
    let mut after_densities = before_densities.clone();
    let selected = (!after.layers.is_empty())
        .then(|| editor.selected_vegetation_layer.min(after.layers.len() - 1));
    // 地表填充冻结二级菜单预设。普通新建使用植被工具预设，其他操作不新增目录引用。
    let preset = editor.vegetation_selected_preset_id.as_deref();
    if let Some(preset_id) = canvas.as_ref().and_then(|source| source.preset(preset)) {
        crate::ui::preset_reference_check::check_vegetation_reference(
            session.vegetation_preset_delete.as_deref(), preset_id, preset_registry,
        )?;
    }
    if replacement.is_some_and(|preset| session.vegetation_preset_delete.as_ref() == Some(&preset.id)) {
        return Err("植被预设正在删除，不能新增引用".into());
    }
    let writes = writes.ok_or("缺少植被图层编辑插件")?;
    let mutation = (writes.apply)(LayerEdit {
        action, selected, preset, registry: preset_registry, replacement, canvas, folder: &folder,
        outputs: &mut after_outputs, authoring: &mut after, densities: &mut after_densities,
    })?;
    let outcome = VegetationMutationOutcome { selected: mutation.selected, status: mutation.status };
    if !mutation.changed { return Ok(outcome); } // 边界按钮不制造空历史。
    after.validate(&after_outputs)?;
    validate_density_table(&after, &after_densities)?;
    // R8 画布已由后台完整准备。描述与密度表一起校验并一次安装，中间没有可换代的等待状态。
    let change = VegetationAuthoringChange {
        before_outputs, after_outputs, before, after, before_densities, after_densities,
    };
    let draft = session
        .draft
        .as_mut()
        .ok_or_else(|| "场景作者数据在图层操作期间失效".to_owned())?;
    let vegetation = draft
        .vegetation
        .as_mut()
        .ok_or_else(|| "植被作者数据在图层操作期间失效".to_owned())?;
    vegetation.layers = change.after_outputs.clone();
    vegetation.authoring = Some(change.after.clone());
    draft.vegetation_author_densities = change.after_densities.clone();
    if draft.terrain_documents.active.is_none() {
        crate::authoring::terrain_documents::root_vegetation::mark_registration(draft);
    }
    session.undo.push(EditorCommand::VegetationAuthoringChanged(Box::new(change)));
    session.redo.clear(); // 新分支使旧重做历史失效。
    session.mark_vegetation_authoring_changed(editor); // single-flight后台重新编译全部正式输出。
    editor.selected_vegetation_layer = outcome.selected.unwrap_or(0);
    Ok(outcome)
}

/// 纯解析当前新建层目标像素数；调用方据此在后台分配，不在输入帧制造整图工作。
pub(super) fn vegetation_blank_layer_pixel_count(
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    preset_registry: Option<&VegetationPresetRegistry>,
    writes: &VegetationLayerWrites,
) -> Result<usize, String> {
    if session.saving {
        return Err("保存期间不能修改植被作者图层".to_owned());
    }
    let draft = session
        .draft
        .as_ref()
        .ok_or_else(|| "场景作者数据尚未就绪".to_owned())?;
    if let Some(message) = vegetation_canvas_unavailable(editor, draft) {
        return Err(message.to_owned());
    }
    let vegetation = draft
        .vegetation
        .as_ref()
        .ok_or_else(|| "当前场景没有正式植被层".to_owned())?;
    let authoring = vegetation
        .authoring
        .as_ref()
        .ok_or_else(|| "当前场景尚未建立植被作者图层".to_owned())?;
    let selected = (!authoring.layers.is_empty()).then(|| {
        editor.selected_vegetation_layer.min(authoring.layers.len() - 1)
    });
    (writes.blank_size)(selected, editor.vegetation_selected_preset_id.as_deref(),
        &draft.terrain_folder(), &vegetation.layers, authoring, preset_registry)
}

#[cfg(test)]
#[path = "operations_tests.rs"]
mod tests;

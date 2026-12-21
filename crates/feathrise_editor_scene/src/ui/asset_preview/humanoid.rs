//! 资产树的人形创建入口，和网格编辑共用场景会话权限及源文件写入事务。
use super::{AnimationEditorState, DocumentState, structure_edits};
use bevy::{prelude::*, ui::RelativeCursorPosition};
use crate::{
    SceneEditorSystemSet, authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneMenuDispatch},
};
use feathrise_editor_scene_model::rigging::{RigStage, HumanoidHost, HumanoidPanel as Panel, HumanoidStatus, HumanoidSubmit};
use feathrise_editor_ui::{EditorScrollArea, colors};
#[cfg(feature = "validation")]
pub(super) use feathrise_editor_rigging::validation::{Action, Field};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, (
        sample.after(SceneMenuDispatch).before(RigStage::Humanoid),
        submit.after(RigStage::Humanoid),
    ).in_set(SceneEditorSystemSet::Input));
}

/// 放在文件根行下，和树共用侧栏，矮窗口可滚动表单，仍能从视口检查模型。
pub(in crate::ui) fn panel() -> impl Scene {
    bsn! {
        Panel RelativeCursorPosition::default() ScrollPosition::default() EditorScrollArea
        Node { display: Display::None, width: percent(100), min_width: px(0),
            max_height: percent(80), flex_direction: FlexDirection::Column, row_gap: px(4),
            padding: UiRect::all(px(5)), overflow: Overflow::scroll_y() }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
    }
}

fn sample(menu: Option<Res<SceneContextMenuState>>, editor: Res<SceneEditorState>, mut host: ResMut<HumanoidHost>) {
    host.enabled = editor.open && !editor.close_requested && !editor.scene_transition_in_progress;
    host.open = menu.as_ref().and_then(|menu| menu.asset_ready.as_ref())
        .filter(|(_, action)| matches!(action, SceneMenuAction::NewHumanoid | SceneMenuAction::NewMotions))
        .cloned();
}

fn submit(
    mut requests: MessageReader<HumanoidSubmit>,
    session: Res<EditorAuthoringSession>,
    documents: Res<DocumentState>,
    mut editor: ResMut<SceneEditorState>,
    mut animation: ResMut<AnimationEditorState>,
    mut host: ResMut<HumanoidHost>,
    mut status: Query<&mut Text, With<HumanoidStatus>>,
) {
    let Some(request) = requests.read().last() else { return; };
    let result = match request {
        HumanoidSubmit::Status(reason) => { editor.status.clone_from(reason); return; }
        HumanoidSubmit::Shape { binding, source, spec } => {
            let spec = *spec;
            structure_edits::queue_from_if_changed(&mut animation, binding, &session, &documents, source, move |doc| {
                let parent = doc.ensure_scene_zero()?;
                doc.append_humanoid(parent, spec)?;
                Ok(true)
            })
        }
        HumanoidSubmit::Motions { binding, request } => {
            structure_edits::checked_source(binding, &session, &documents).and_then(|path| {
                if animation.active.as_deref() != Some(path.as_path()) {
                    return Err("请返回当前 GLB 再生成动作".into());
                }
                animation.queue_new_clip(Some(*request))
            })
        }
    };
    host.waiting = result.is_ok();
    if let Err(reason) = result && let Ok(mut line) = status.single_mut() {
        line.0 = reason;
    }
}

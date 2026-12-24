//! XYZ 草稿只跟随绑定的画布、网格和参数页。拖动及键入只更新面板，应用时才冻结一笔几何变换。
use super::*;
use crate::authoring::mesh_edit::MeshEditInput;
use feathrise_editor_mesh_model::{geometry::WorldMesh, precision::{Action, Mode, Pivot}};
use feathrise_editor_ui::{EditorUiSystemSet, NumericFieldSync, NumericInputCommitted, NumericInputCommitOutcome,
    NumericInputDisabled, NumericInputValue, NumericRefresh, NumericValue};
use std::sync::{Arc, Weak};

pub(in crate::viewport::modes) fn install(app: &mut App) {
    app.add_systems(Update, read.after(EditorUiSystemSet::NumericInput).before(MeshEditInput))
        .add_systems(Update, sync.in_set(crate::SceneEditorSystemSet::Presentation));
}

pub(super) fn selected(state: &MeshEditState, action: Action) -> bool {
    match action {
        Action::Toggle => state.precision.open,
        Action::Mode(mode) => state.precision.mode == mode,
        Action::Pivot(pivot) => state.precision.pivot == pivot,
        _ => false,
    }
}

pub(super) fn caption(state: &MeshEditState, locale: EditorLocale) -> Option<String> {
    let center = state.world_mesh.as_deref().and_then(|mesh| state.cached_origin(mesh));
    let point = match state.precision.pivot {
        Pivot::Selection => center?,
        Pivot::Object => state.object_origin()?,
        Pivot::World => Vec3::ZERO,
        Pivot::Custom => state.precision.coordinates,
    };
    Some(format!("{} · X {}   Y {}   Z {} m", locale.editor_label("枢轴"), point.x, point.y, point.z))
}

#[derive(Component)]
struct Binding(Weak<WorldMesh>, Mode);

impl Binding {
    fn matches(&self, mesh: &Arc<WorldMesh>, mode: Mode) -> bool {
        self.0.as_ptr() == Arc::as_ptr(mesh) && self.1 == mode
    }
}

fn enabled(editor: &SceneEditorState, state: &MeshEditState, host: &super::super::ui::WorkbenchHost) -> bool {
    editor.open && !editor.close_requested && !editor.new_scene_dialog_open && editor.pending_scene_transition.is_none()
        && host.active().is_some() && state.viewport_host() == host.active()
        && action_available(state, MeshEditAction::Precision(Action::Reset))
}

fn read(mut commits: MessageReader<NumericInputCommitted>, mut state: ResMut<MeshEditState>,
    mut editor: ResMut<SceneEditorState>, host: super::super::ui::WorkbenchHost,
    fields: Query<(&PrecisionAxis, &Binding), Without<NumericInputDisabled>>,
    owners: Query<(Option<&ChildOf>, Option<&ViewportHost>, Option<&ViewportCanvas>)>) {
    for event in commits.read() {
        if event.outcome != NumericInputCommitOutcome::Accepted || !(event.edited || event.changed) { continue; }
        let NumericValue::F32(value) = event.value else { continue; };
        let Ok((axis, binding)) = fields.get(event.entity) else { continue; };
        if !enabled(&editor, &state, &host) || super::super::ui::control_host(event.entity, &owners) != host.active()
            || !state.world_mesh.as_ref().is_some_and(|mesh| binding.matches(mesh, state.precision.mode)) { continue; }
        let mut next = state.precision.values();
        next[axis.0] = value;
        if let Err(reason) = state.precision.set_values(next) { editor.status = reason; }
    }
}

fn sync(mut commands: Commands, editor: Res<SceneEditorState>, state: Res<MeshEditState>,
    host: super::super::ui::WorkbenchHost, mut fields: NumericFieldSync,
    axes: Query<(Entity, &PrecisionAxis, &NumericInputValue, Has<NumericInputDisabled>, Option<&Binding>)>,
    owners: Query<(Option<&ChildOf>, Option<&ViewportHost>, Option<&ViewportCanvas>)>) {
    let mesh = state.world_mesh.as_ref().filter(|_| enabled(&editor, &state, &host));
    let mode = state.precision.mode;
    let values = state.precision.values();
    for (entity, axis, value, disabled, binding) in &axes {
        let target = mesh.filter(|_| super::super::ui::control_host(entity, &owners) == host.active());
        let mut refresh = NumericRefresh::CancelOnDisable;
        if let Some(mesh) = target {
            if binding.is_none_or(|b| !b.matches(mesh, mode)) {
                commands.entity(entity).insert(Binding(Arc::downgrade(mesh), mode));
                refresh = NumericRefresh::Rebind;
            }
        } else if binding.is_some() {
            commands.entity(entity).remove::<Binding>();
        }
        fields.sync(entity, value, disabled, target.is_some(), target.map(|_| NumericValue::F32(values[axis.0])), refresh);
    }
}

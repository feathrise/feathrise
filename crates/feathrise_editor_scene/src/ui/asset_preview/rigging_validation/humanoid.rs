//! 从空 GLB 的真实树根进入基础人形表单，验证文件历史、正式保存、自动绑骨和重开。
use super::super::{
    AnimationEditorState,
    humanoid::{Action, Field},
};
use super::*;
use crate::{
    standalone::validation_fixture::key_state,
    ui::{
        file_manager_validation::right_click,
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
    },
};
use bevy::input::keyboard::Key;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Root,
    New,
    Choose,
    Focus(usize),
    Type(usize, Entity),
    Switch,
    Panel,
    Create,
    Draft,
    Undo,
    Empty,
    Redo,
    Save,
    Saved,
}

const DIMENSIONS: [f32; 6] = [1.82, 0.43, 0.81, 7.65, 0.72, 0.84];

pub(super) fn advance(
    world: &mut World,
    run: &mut Run,
    window: Entity,
    step: Step,
) -> Result<Option<Phase>, String> {
    use Step::*;
    let path = world.resource::<DocumentState>().asset_root().join(SOURCE);
    let animation = world.resource::<AnimationEditorState>();
    let Some(session) = animation.sessions.get(&path) else {
        return Ok(None);
    };
    let ready = !animation.busy() && animation.author_path() == Some(path.as_path());
    let created =
        ready && session.cursor == 1 && session.dirty() && session.document.has_structure_draft();
    let empty = ready && session.cursor == 0 && !session.dirty();
    let saved = ready
        && !session.dirty()
        && animation
            .project_save_receipt
            .as_ref()
            .is_some_and(|(source, result)| source == &path && result.is_ok());
    let shortcut = |world: &mut World, redo: bool, state: ButtonState| {
        let (code, text) = if redo {
            (KeyCode::KeyY, "y")
        } else {
            (KeyCode::KeyZ, "z")
        };
        if state == ButtonState::Pressed {
            key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
        }
        key_state(world, window, code, Key::Character(text.into()), state);
        if state == ButtonState::Released {
            key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
        }
    };
    let next = match step {
        Root if ready => {
            let Some(row) = gltf_tree::validation_root(world) else {
                return Ok(None);
            };
            let position = world
                .get::<UiGlobalTransform>(row)
                .ok_or("空 GLB 缺少树根坐标")?
                .translation
                .as_dvec2();
            if !right_click(world, &mut run.pointer, window, position) {
                return Ok(None);
            }
            New
        }
        New => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent)
            else {
                return Ok(None);
            };
            let point = world
                .get::<UiGlobalTransform>(button)
                .ok_or("新建菜单没有坐标")?
                .translation
                .as_dvec2();
            move_cursor(world, window, point);
            Choose
        }
        Choose => {
            let button = visible_action_for_validation(world, SceneMenuAction::NewHumanoid);
            if !click_entity(world, run, window, button) {
                return Ok(None);
            }
            Focus(0)
        }
        Focus(i) => {
            let Some(field) = world
                .query::<(Entity, &Field)>()
                .iter(world)
                .find_map(|(id, f)| (f.0 == i).then_some(id))
            else {
                return Ok(None);
            };
            let point = world
                .get::<UiGlobalTransform>(field)
                .ok_or("人形参数框没有窗口坐标")?
                .translation
                .as_dvec2();
            if !crate::ui::file_manager_validation::pointer_click(
                world,
                &mut run.pointer,
                window,
                point,
                MouseButton::Left,
            ) {
                return Ok(None);
            }
            Type(i, field)
        }
        Type(i, field)
            if crate::standalone::validation_fixture::type_numeric(
                world,
                Some(field),
                &DIMENSIONS[i].to_string(),
            )? =>
        {
            if i + 1 == DIMENSIONS.len() {
                Switch
            } else {
                Focus(i + 1)
            }
        }
        Switch if click_matching(world, run, window, |a: &Action| *a == Action::Pose) => Panel,
        Panel if capture(world, run, "humanoid-form.png", None)? => Create,
        Create if click_matching(world, run, window, |a: &Action| *a == Action::Create) => Draft,
        Draft if created && gltf_tree::validation_tree_settled(world, &path) => {
            shortcut(world, false, ButtonState::Pressed);
            Undo
        }
        Undo => {
            shortcut(world, false, ButtonState::Released);
            Empty
        }
        Empty if empty => {
            shortcut(world, true, ButtonState::Pressed);
            Redo
        }
        Redo => {
            shortcut(world, true, ButtonState::Released);
            Save
        }
        Save if created
            && gltf_tree::validation_tree_settled(world, &path)
            && click_matching(world, run, window, |b: &SceneEditorActionButton| {
                b.0 == EditorAction::Save
            }) =>
        {
            Saved
        }
        Saved if saved => return Ok(Some(Phase::GltfSkyView)),
        _ => {
            capture_waiting(world, run, "humanoid-wait.png");
            return Ok(None);
        }
    };
    Ok(Some(Phase::Generate(next)))
}

pub(super) fn verify(assets: &Path) -> Result<Value, String> {
    let mut proof =
        json!({"passed":true, "binding_backend":"native", "model_sha256":hash(assets,OUTPUT)?});
    for (path, skinned) in [(SOURCE, false), (OUTPUT, true)] {
        let glb = bevy::gltf::gltf::Gltf::open(assets.join(path)).map_err(|e| e.to_string())?;
        let node = glb
            .nodes()
            .find(|n| n.mesh().is_some() && n.skin().is_some() == skinned)
            .ok_or("基础人形缺少实际网格节点")?;
        let mesh = node.mesh().unwrap();
        let part = mesh.primitives().next().ok_or("人形网格没有图元")?;
        let read = part.reader(|_| glb.blob.as_deref());
        let vertices: Vec<_> = read.read_positions().ok_or("人形缺少顶点")?.collect();
        let tip = vertices
            .iter()
            .max_by(|a, b| a[0].total_cmp(&b[0]))
            .ok_or("人形顶点为空")?;
        // 从落盘坐标独立核对六项输入。腰环取髋顶至腋下 41% 高处的精确点列。
        let [height, shoulders, waist, heads, arm, leg] = DIMENSIONS;
        let shoulder = height * (0.945 - 1. / heads);
        let expected_x = shoulders * 0.5 + arm * 38_f32.to_radians().cos();
        let expected_y = shoulder - arm * 38_f32.to_radians().sin();
        let top = vertices.iter().map(|p| p[1]).fold(0., f32::max);
        let inseam = vertices
            .iter()
            .filter(|p| p[0] == 0.)
            .map(|p| p[1])
            .fold(top, f32::min);
        let pelvis = leg + 0.034 * height;
        let waist_y = pelvis + 0.41 * (shoulder - 0.054 * height - pelvis);
        let mut ring: Vec<_> = vertices
            .iter()
            .filter(|p| p[0] >= 0. && (p[1] - waist_y).abs() < 1e-5)
            .map(|p| Vec3::from_array(*p))
            .collect();
        ring.sort_by(|a, b| a.z.total_cmp(&b.z));
        let girth = 2. * ring.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>();
        if !skinned && node.name() != Some("基础人形")
            || (tip[1] - expected_y).abs() > 1e-4
            || (tip[0] - expected_x).abs() > 1e-4
            || (top - height).abs() > 1e-4
            || (inseam - leg).abs() > 1e-4
            || (girth - waist).abs() > 1e-4
            || read
                .read_normals()
                .is_none_or(|n| n.count() != vertices.len())
            || read
                .read_tex_coords(0)
                .is_none_or(|uv| uv.into_f32().count() != vertices.len())
        {
            return Err(format!(
                "尺寸、姿势或网格属性错误，身高 {top}、腿长 {inseam}、腰围 {girth}、指尖 {tip:?}"
            ));
        }
        let joints = node.skin().map_or(0, |skin| skin.joints().len());
        if skinned
            && (joints != 65
                || read
                    .read_weights(0)
                    .is_none_or(|w| w.into_f32().count() != vertices.len()))
        {
            return Err("基础人形没有完整绑骨".into());
        }
        proof[path] = json!({"vertices":vertices.len(),"joints":joints,"tip":tip,"pose":"A","height":top,"leg":inseam,"waist":girth});
    }
    Ok(proof)
}

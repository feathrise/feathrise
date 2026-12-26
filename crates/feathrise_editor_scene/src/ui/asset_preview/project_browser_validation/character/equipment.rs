//! 在同一独占角色夹具上验证衣物与挂点。两条路径都只通过窗口输入修改原 GLB 文档。
use super::*;
use crate::ui::{
    file_manager_validation::{replace_validation_field, reveal_rules_control},
    scene_context_menu::{SceneMenuAction, visible_action_for_validation, visible_socket_for_validation},
    scene_source_glb::{file_axes_for_validation, source_position_field_for_validation},
};
use feathrise_editor_weights_model::{components::GarmentField, types::Tool};

const SOCKET: &str = "Socket_RightHand";
const HAND: usize = 8;
// 两次验收各用原始副本，首个新增节点都紧接着 Scene1 的空根。
const NEW_NODE: usize = 51;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Surface, Hide, Tint, Mark, Marked,
    Hand, Menu, Create, SelectSocket, Position, TypeX(Entity, u32), Moved,
}

pub(super) fn marked(s: &Session) -> bool {
    s.document.source_structure().garment(NEW_NODE).is_ok_and(|garment|
        garment.is_some_and(|g| g.hide == ["HeroMesh"] && g.tint == Some([1., 0.5, 0.25, 1.])))
}

pub(super) fn socket_at(s: &Session, x: f32) -> bool {
    s.document.nodes.get(NEW_NODE).is_some_and(|node| node.name == SOCKET && node.parent == Some(HAND)
        && Vec3::from_array(node.translation).abs_diff_eq(Vec3::X * x, 1e-5))
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    use self::Step::*;
    let reopen = run.character_mode.as_deref() == Some("reopen");
    let state = world.resource::<AnimationEditorState>();
    let Some(s) = state.sessions.get(&run.assets.join(skin::PATH)).filter(|_| !state.busy())
        else { return Ok(None); };
    let next = match step {
        Surface => {
            let editor = world.resource::<WeightEditor>();
            let Some(weights) = editor.session.as_ref().filter(|w| !editor.busy() && w.key.path == skin::PATH
                && w.doc.surface_count() == 2) else { return Ok(None); };
            // 绑定后工具可能回到选骨模式。按图元实际归属找到新衣，不依赖当前选中项。
            if weights.tool == Tool::Bone {
                click_weight(world, run, window, Weight::Edit);
                return Ok(None);
            }
            if weights.doc.surface(weights.surface).node != NEW_NODE {
                click_weight(world, run, window, Weight::Mesh(1));
                return Ok(None);
            }
            Hide
        }
        Hide | Tint => {
            if reopen && !marked(s) { return Ok(None); }
            let (kind, value) = if step == Hide { (GarmentField::Hide, "HeroMesh") }
                else { (GarmentField::Tint, "1,0.5,0.25,1") };
            // 原生输入框外壳本身也能滚动。定位外壳才会滚动权重页，不能把文字内部滚动区当作面板。
            let Some((field, area)) = world.query_filtered::<(Entity, &GarmentField, &ChildOf, &ComputedNode), With<EditableText>>()
                .iter(world).find_map(|(e, f, parent, box_)| (*f == kind && !box_.is_empty()).then_some((e, parent.parent())))
                else { return Ok(None); };
            if !reveal_rules_control(world, window, area, &mut None) { return Ok(None); }
            let focused = world.resource::<InputFocus>().get() == Some(field);
            let actual = world.get::<EditableText>(field).unwrap().value().to_string();
            if run.stage_started.elapsed() > Duration::from_secs(1) {
                run.steps.insert(format!("waiting_{step:?}"), json!({"focused":focused,"typed":run.field_step,"value":actual,
                    "center":world.get::<UiGlobalTransform>(field).map(|t| t.translation.to_array())}));
            }
            if !reopen && !replace_validation_field(world, &mut run.click, &mut run.field_step, window, field, value) {
                return Ok(None);
            }
            if actual != value { return Ok(None); }
            run.steps.insert(if step == Hide { "hide" } else { "tint" }.into(), json!(actual));
            run.field_step = 0;
            if step == Hide { Tint } else if reopen {
                if !capture(world, run, "reopen.png")? { return Ok(None); }
                return Ok(Some(Stage::Complete));
            } else { Mark }
        }
        Mark => {
            if !click_weight(world, run, window, Weight::MarkGarment) { return Ok(None); }
            Marked
        }
        Marked => {
            if !marked(s) || !capture(world, run, "garment-marked.png")? { return Ok(None); }
            return Ok(Some(Stage::Character(super::Step::Undo)));
        }
        Hand => {
            let Some(hand) = gltf_tree::validation_node_row(world, HAND) else { return Ok(None); };
            if !author::tree_menu(world, run, window, hand)? { return Ok(None); }
            Menu
        }
        Menu => {
            let Some(item) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent)
                else { return Ok(None); };
            let Some(at) = world.get::<UiGlobalTransform>(item).map(|t| t.translation.as_dvec2())
                else { return Ok(None); };
            move_cursor(world, window, at);
            Create
        }
        Create => {
            let Some(item) = visible_socket_for_validation(world, SOCKET) else { return Ok(None); };
            let menu = "socket-menu.png";
            if !run.screenshots.contains_key(menu) && !capture(world, run, menu)? { return Ok(None); }
            if !click_entity(world, run, window, Some(item)) { return Ok(None); }
            SelectSocket
        }
        SelectSocket => {
            if !socket_at(s, if reopen { 0.125 } else { 0. }) || s.dirty() == reopen { return Ok(None); }
            let row = gltf_tree::validation_node_row(world, NEW_NODE);
            if !click_control(world, run, window, row) { return Ok(None); }
            if reopen { Moved } else { Position }
        }
        Position => {
            let Some(axes) = file_axes_for_validation(world, SOCKET, None) else { return Ok(None); };
            let Some((field, space)) = source_position_field_for_validation(world) else { return Ok(None); };
            if !reveal_rules_control(world, window, field, &mut None) { return Ok(None); }
            // 夹具各级无旋转或缩放。对实际坐标框增加 0.125，保存后再按局部坐标独立检查。
            run.steps.insert("socket_space".into(), json!(space));
            TypeX(field, (axes[0] + 0.125).to_bits())
        }
        TypeX(field, bits) => {
            let text = format!("{:.3}", f32::from_bits(bits));
            if !kinematics::input_number(world, run, window, Some(field), &text) { return Ok(None); }
            Moved
        }
        Moved => {
            if !socket_at(s, 0.125) { return Ok(None); }
            let node = &s.document.nodes[NEW_NODE];
            let position = json!({"parent":node.parent,"x":node.translation[0]});
            if file_axes_for_validation(world, SOCKET,
                Some(Transform::from_xyz(0.125, 0., 0.))).is_none() { return Ok(None); }
            if !capture(world, run, if reopen { "reopen.png" } else { "socket.png" })? { return Ok(None); }
            run.steps.insert("socket_position".into(), position);
            return Ok(Some(if reopen { Stage::Complete } else { Stage::Character(super::Step::Undo) }));
        }
    };
    Ok(Some(Stage::Character(super::Step::Equipment(next))))
}

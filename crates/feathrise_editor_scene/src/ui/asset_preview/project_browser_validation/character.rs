//! 独占蒙皮夹具上的跨文件服装与动作制作。窗口只点击原工具，保存后由宿主另开进程复读。
use super::*;
use feathrise_editor_animation::{self as animation, AnimationAction, AnimationButton, MixAction};
use feathrise_editor_animation_model::preview::PreviewRuntime;
use feathrise_editor_weights_model::{WeightEditor, components::Action as Weight};
use workflow_validation as bridge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Edit, Channel, Curve, Axes, RotationImage, HideCurve,
    Manage, Event, Confirm, EventImage, Undo, Redo, VerifyRedo,
    Mix, AddLayer, Preview, MixImage, Bake, Baked,
    OpenClothing(bool), SelectClothing, Copy, OpenWeights, EditWeights, Bind, Bound,
    Save, Saved, Reopen,
}

/// 属性、修权和组合工具栏可以超过当前视口。复用真实滚轮定位，等到控件中心可见再按下。
fn click_control(world: &mut World, run: &mut Run, window: Entity, entity: Option<Entity>) -> bool {
    if run.click.is_none() && let Some(button) = entity
        && !crate::ui::file_manager_validation::reveal_rules_control(world, window, button, &mut None)
    {
        return false;
    }
    click_entity(world, run, window, entity)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    use Step::*;
    let waiting = "character-waiting.png";
    if run.stage_started.elapsed() > Duration::from_secs(4) && !run.screenshots.contains_key(waiting)
        && !matches!(step, RotationImage | EventImage | MixImage | Bound | Reopen)
        && !capture(world, run, waiting)? {
        return Ok(None);
    }
    let source = run.assets.join(skin::PATH);
    let state = world.resource::<AnimationEditorState>();
    let current = state.sessions.get(&source);
    let click_mix = |world: &mut World, run: &mut Run, action| {
        let button = visible(world, |button: &AnimationButton| button.action == AnimationAction::Mix(action));
        click_control(world, run, window, button)
    };
    let click_weight = |world: &mut World, run: &mut Run, action| {
        let button = visible(world, |button: &Weight| *button == action);
        click_control(world, run, window, button)
    };
    let action = |world: &mut World, run: &mut Run, action| {
        click(world, run, window, |button: &SceneEditorActionButton| button.0 == action)
    };
    let next = match step {
        OpenClothing(second) => {
            let row = asset_row(world, author::PATH);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if second { SelectClothing } else { OpenClothing(true) }
        }
        SelectClothing => {
            if author::active_file(world, author::PATH).is_none() {
                return Ok((run.stage_started.elapsed() > Duration::from_millis(650))
                    .then_some(Stage::Character(OpenClothing(false))));
            }
            let row = gltf_tree::validation_node_row(world, 0);
            if !click_entity(world, run, window, row) { return Ok(None); }
            Copy
        }
        Copy => {
            let button = bridge::composition_button(world, "copy-garment");
            if !click_control(world, run, window, button) { return Ok(None); }
            return Ok(Some(Stage::SkinAuthor(skin::Stage::Assets)));
        }
        OpenWeights => {
            if !click_weight(world, run, Weight::Open) { return Ok(None); }
            EditWeights
        }
        EditWeights => {
            if !world.resource::<WeightEditor>().session.as_ref()
                .is_some_and(|s| s.key.path == skin::PATH && s.doc.surface_count() == 1)
                || !click_weight(world, run, Weight::Edit) { return Ok(None); }
            Bind
        }
        Bind => {
            if !click_weight(world, run, Weight::BindGarment) { return Ok(None); }
            Bound
        }
        Bound => {
            if state.busy() || current.is_none_or(|s| !s.dirty() || s.document.nodes.len() != 52)
                || !world.resource::<WeightEditor>().session.as_ref().is_some_and(|s|
                    s.key.path == skin::PATH && s.doc.surface_count() == 2)
                || !capture(world, run, "garment.png")? { return Ok(None); }
            Save
        }
        Edit => {
            if !state.visible() || state.busy() || state.source() != Some(&source) { return Ok(None); }
            if !state.editable() && !click_animation(world, run, window, AnimationCommand::ToggleEditing) {
                return Ok(None);
            }
            Channel
        }
        Channel => {
            if !state.editable() || !bridge::input_ready(world) { return Ok(None); }
            if state.playing {
                click_animation(world, run, window, AnimationCommand::TogglePlayback);
                return Ok(None);
            }
            if current.is_none_or(|s| s.channel != Some(0)) {
                bridge::select_channel(world, KeyIdentity { clip: 0, channel: 0, key: 0 })?;
            }
            Curve
        }
        Curve | HideCurve => {
            let button = bridge::curve_control(world, false);
            if !click_entity(world, run, window, button) { return Ok(None); }
            if step == Curve { Axes } else { Manage }
        }
        Axes => {
            let button = bridge::curve_tool(world, "xyz");
            if !click_entity(world, run, window, button) { return Ok(None); }
            RotationImage
        }
        RotationImage => {
            if bridge::curve_graph(world).is_none() || !capture(world, run, "rotation.png")? { return Ok(None); }
            HideCurve
        }
        Manage | VerifyRedo => {
            if step == VerifyRedo {
                let Some(s) = current.filter(|s| !state.busy() && s.document.clips[0].events.len() == 1)
                    else { return Ok(None); };
                run.steps.insert("event_redo".into(), json!(s.cursor));
            }
            let button = bridge::original_manage_button(world);
            if !click_entity(world, run, window, button) { return Ok(None); }
            if step == Manage { Event } else { Mix }
        }
        Event | Confirm => {
            let [_, add, ok] = animation::event_buttons(world);
            if !click_entity(world, run, window, if step == Event { add } else { ok }) { return Ok(None); }
            if step == Event { Confirm } else { EventImage }
        }
        EventImage => {
            if state.busy() || current.is_none_or(|s| s.document.clips[0].events.len() != 1 || !s.dirty())
                || !capture(world, run, "event.png")? { return Ok(None); }
            Undo
        }
        Undo => {
            let Some(cursor) = current.map(|s| s.cursor) else { return Ok(None); };
            if !action(world, run, EditorAction::Undo) { return Ok(None); }
            run.steps.insert("event_edit".into(), json!(cursor));
            Redo
        }
        Redo => {
            let Some(cursor) = current.filter(|s| !state.busy() && s.document.clips[0].events.is_empty()).map(|s| s.cursor)
                else { return Ok(None); };
            if !action(world, run, EditorAction::Redo) { return Ok(None); }
            run.steps.insert("event_undo".into(), json!(cursor));
            VerifyRedo
        }
        Mix => {
            let button = animation::mix_menu_button(world);
            if !click_entity(world, run, window, button) { return Ok(None); }
            AddLayer
        }
        AddLayer => {
            if !click_mix(world, run, MixAction::Add) { return Ok(None); }
            Preview
        }
        Preview => {
            if !click_mix(world, run, MixAction::Preview) { return Ok(None); }
            MixImage
        }
        MixImage => {
            let Some(s) = current.filter(|_| !state.busy() && state.mix_preview().is_some())
                else { return Ok(None); };
            if s.document.clips.len() != 2 { return Err("组合预览改变了源动作数量".into()); }
            // 只有真实预览已经采用该会话的组合姿态时，截图才可作为试播证据。
            if world.resource::<PreviewRuntime>().published_pose.as_ref()
                .is_none_or(|pose| !pose.rig.mix || !pose.matches_session(s)) { return Ok(None); }
            // 组合姿态可早于布局换页到达，必须等到两个真实色条都已排版。
            let bars = world.query::<(&Text, &ComputedNode, &UiGlobalTransform, Option<&bevy::ui::CalculatedClip>)>()
                .iter(world).filter(|(label, node, transform, clip)| {
                    label.as_str() == "1.00× · 100%" && !node.is_empty()
                        && clip.is_none_or(|clip| clip.contains_point(transform.translation))
                }).count();
            if bars != 2 || !capture(world, run, "mix.png")? { return Ok(None); }
            run.steps.insert("mix_visible_layers".into(), json!(bars));
            Bake
        }
        Bake => {
            if !click_mix(world, run, MixAction::Bake) { return Ok(None); }
            Baked
        }
        Baked => {
            if state.busy() || current.is_none_or(|s| s.document.clips.len() != 3 || !s.dirty()) {
                return Ok(None);
            }
            Save
        }
        Save => {
            if !action(world, run, EditorAction::Save) { return Ok(None); }
            Saved
        }
        Saved => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if state.busy() || current.is_none_or(|s| s.dirty()) { return Ok(None); }
            let mode = run.character_mode.as_deref().ok_or("缺少角色验收模式")?;
            run.steps.insert(mode.into(), json!({"save":receipt}));
            return Ok(Some(Stage::Complete));
        }
        Reopen => {
            let Some(s) = current.filter(|s| !state.busy() && !s.dirty()) else { return Ok(None); };
            let doc = &s.document;
            let ok = match doc.clips.as_slice() {
                [base, _, baked] => base.events.len() == 1 && baked.events == base.events,
                [_] => doc.nodes.len() == 52,
                _ => false,
            };
            if !ok { return Err("新进程打开的片段、事件或衣物数量不符".into()); }
            let evidence = json!({"clips":doc.clips.len(),"nodes":doc.nodes.len(),"events":doc.clips[0].events.len()});
            if !capture(world, run, "reopen.png")? { return Ok(None); }
            run.steps.insert("reopen".into(), evidence);
            return Ok(Some(Stage::Complete));
        }
    };
    Ok(Some(Stage::Character(next)))
}

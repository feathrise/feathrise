//! 独占蒙皮夹具上的人形定义、跨文件服装与动作制作。窗口只点击原工具，保存后由宿主另开进程复读。
use super::*;
use feathrise_editor_animation::{self as animation, AnimationAction, AnimationButton, MixAction};
use feathrise_editor_animation_model::{preview::PreviewRuntime, resources::Session};
use feathrise_editor_core::EditorLocalePreference;
use feathrise_editor_weights_model::{WeightEditor, components::Action as Weight};
use workflow_validation as bridge;
pub(super) mod equipment;
mod quality;
pub(super) mod rename;
pub(super) mod copies;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Step {
    Edit, Channel, Curve, Axes, RotationImage, HideCurve,
    Manage, Event, Confirm, EventImage, Undo, Redo, VerifyRedo,
    Mix, AddLayer, Preview, MixImage, Bake, Baked,
    OpenClothing(bool), SelectClothing, Copy, OpenWeights, EditWeights, Bind, Bound,
    Equipment(equipment::Step),
    Quality(quality::Phase),
    OpenSettings, ChooseLocale, CloseSettings, BeginBatch,
    Rename(rename::Phase), Copies(copies::Phase),
    OpenDefinition, MissingHip, PickTarget, PickHip, MappedHip, ApplyDefinition,
    FootPrepare, FootBefore, FootApply, FootAfter,
    Save, Saved, Reopen, OpenBaked(usize), SeekBaked, ShowBaked,
}

/// 属性、修权和组合工具栏可以超过当前视口。复用真实滚轮定位，等到控件中心可见再按下。
pub(super) fn click_control(world: &mut World, run: &mut Run, window: Entity, entity: Option<Entity>) -> bool {
    if run.click.is_none() && let Some(button) = entity
        && !crate::ui::file_manager_validation::reveal_rules_control(world, window, button, &mut None)
    {
        return false;
    }
    click_entity(world, run, window, entity)
}

fn click_weight(world: &mut World, run: &mut Run, window: Entity, action: Weight) -> bool {
    let button = visible(world, |button: &Weight| *button == action);
    click_control(world, run, window, button)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    use Step::*;
    let waiting = "character-waiting.png";
    if run.stage_started.elapsed() > Duration::from_secs(4) && !run.screenshots.contains_key(waiting)
        && !matches!(step, RotationImage | EventImage | MixImage | Bound | MissingHip | MappedHip | Reopen | ShowBaked | FootBefore | FootAfter
            | Quality(_) | Rename(_)
            | Equipment(equipment::Step::Marked | equipment::Step::Moved | equipment::Step::Create))
        && (run.capture.is_none() || run.steps.contains_key("character_waiting_at")) {
        // 等待现场只占用空闲的截图槽。按钮、状态等专项像素回读要交还原请求。
        if run.capture.is_none() { run.steps.insert("character_waiting_at".into(), json!(format!("{step:?}"))); }
        if !capture(world, run, waiting)? { return Ok(None); }
    }
    let source = run.assets.join(skin::PATH);
    let state = world.resource::<AnimationEditorState>();
    let current = state.sessions.get(&source);
    let humanoid = run.character_mode.as_deref() == Some("humanoid");
    let weapon = run.contact().is_some_and(Case::sword);
    let accessory = if weapon { STATIC } else { author::PATH };
    let history = match run.character_mode.as_deref() {
        _ if run.contact().is_some() => "root",
        Some("humanoid") => "humanoid",
        Some("garment") => "garment",
        Some("socket") => "socket",
        Some("footlock") => "footlock",
        Some("quality") => "quality",
        Some("root-motion" | "root-in-place") => "root",
        Some("rename" | "rename-en") => "rename",
        Some("copies" | "copies-en") => "copies",
        _ => "event",
    };
    // 目录和画布分开发布。等同一份草稿接管显示再按顶栏，已按下的按钮仍须在原帧序列释放。
    if matches!(history, "rename" | "copies") && matches!(step, Undo | Redo | Save) && run.click.is_none()
        && current.is_none_or(|s| world.resource::<AssetPreviewState>().displayed_model_document(&s.document).is_none())
    {
        return Ok(None);
    }
    let has_hip = |s: &Session| s.document.source_structure().json()["nodes"][0]["extras"]["feathriseJoint"] == "Hips";
    let edited = |s: &Session| match history {
        "humanoid" => has_hip(s),
        "garment" => equipment::marked(s),
        "socket" => equipment::socket_at(s, 0.125),
        "footlock" => s.cursor == 1,
        "quality" => s.document.clips.len() == 3,
        "root" => s.document.clips.len() == 2 && s.document.bone_locked(0),
        "rename" => rename::matches_names(s, true),
        "copies" => copies::matches_clips(s, true),
        _ => s.document.clips[0].events.len() == 1,
    };
    let click_mix = |world: &mut World, run: &mut Run, action| {
        let button = visible(world, |button: &AnimationButton| button.action == AnimationAction::Mix(action));
        click_control(world, run, window, button)
    };
    let action = |world: &mut World, run: &mut Run, action| {
        click(world, run, window, |button: &SceneEditorActionButton| button.0 == action)
    };
    let next = match step {
        OpenDefinition | PickTarget | ApplyDefinition => {
            let (button, next) = match step {
                OpenDefinition => ("humanoid", if humanoid { MissingHip } else { MappedHip }),
                PickTarget => ("mapping-target", PickHip),
                _ => ("mapping-apply", Undo),
            };
            let entity = bridge::composition_button(world, button);
            if !click_control(world, run, window, entity) { return Ok(None); }
            next
        }
        MissingHip | PickHip | MappedHip => {
            // 角色页与关节选择页共用槽位。读实际文字再点击，不能把上一页的可见按钮当成新一页。
            let Some(row) = bridge::composition_button(world, "mapping-row-0") else { return Ok(None); };
            if run.click.is_none() && !crate::ui::file_manager_validation::reveal_rules_control(world, window, row, &mut None) {
                return Ok(None);
            }
            let Some(label) = world.get::<Children>(row).and_then(|children|
                children.iter().find_map(|child| world.get::<Text>(child))).map(|text| text.0.clone())
                else { return Ok(None); };
            if step == PickHip {
                if label != "0 · FixtureJoint0" || !click_entity(world, run, window, Some(row)) { return Ok(None); }
                MappedHip
            } else {
                let missing = step == MissingHip;
                let valid = if missing { label.contains("未指定") || label.contains("Unassigned") }
                    else { label.contains("FixtureJoint0") };
                let filename = if missing { "humanoid-before.png" } else if humanoid { "humanoid-mapped.png" } else { "reopen.png" };
                if !label.contains("Hips") || !valid || !capture(world, run, filename)? { return Ok(None); }
                run.steps.insert(if missing { "unassigned" } else { "humanoid_row" }.into(), json!(label));
                if !humanoid { return Ok(Some(Stage::Complete)); }
                if missing { PickTarget } else { ApplyDefinition }
            }
        }
        OpenClothing(second) => {
            let row = asset_row(world, accessory);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if second { SelectClothing } else { OpenClothing(true) }
        }
        SelectClothing => {
            if author::active_file(world, accessory).is_none() {
                return Ok((run.stage_started.elapsed() > Duration::from_millis(650))
                    .then_some(Stage::Character(OpenClothing(false))));
            }
            let row = gltf_tree::validation_node_row(world, usize::from(weapon));
            if weapon && row.is_none() {
                skin::collapse_skeleton(world, run, window);
                return Ok(None);
            }
            if !click_entity(world, run, window, row) { return Ok(None); }
            Copy
        }
        Copy => {
            let key = if weapon { "contact-weapon" } else { "copy-garment" };
            let button = bridge::composition_button(world, key);
            if !click_control(world, run, window, button) { return Ok(None); }
            return Ok(Some(if weapon { Stage::RestoreDirectory } else { Stage::SkinAuthor(skin::Stage::Assets) }));
        }
        OpenWeights => {
            if !click_weight(world, run, window, Weight::Open) { return Ok(None); }
            EditWeights
        }
        EditWeights => {
            let reopen = run.character_mode.as_deref() == Some("reopen");
            if !world.resource::<WeightEditor>().session.as_ref()
                .is_some_and(|s| s.key.path == skin::PATH && s.doc.surface_count() == if reopen { 2 } else { 1 })
                || !click_weight(world, run, window, Weight::Edit) { return Ok(None); }
            if reopen { Equipment(equipment::Step::Surface) } else { Bind }
        }
        Bind => {
            if !click_weight(world, run, window, Weight::BindGarment) { return Ok(None); }
            Bound
        }
        Bound => {
            if state.busy() || current.is_none_or(|s| !s.dirty() || s.document.nodes.len() != 52)
                || !world.resource::<WeightEditor>().session.as_ref().is_some_and(|s|
                    s.key.path == skin::PATH && s.doc.surface_count() == 2)
                || !capture(world, run, "garment.png")? { return Ok(None); }
            Equipment(equipment::Step::Surface)
        }
        Equipment(step) => return equipment::advance(world, run, window, step),
        Quality(phase) => return quality::advance(world, run, window, phase),
        // 宿主已为两个进程隔离作者偏好。走正式设置面板切换本轮语言，避免依赖系统区域。
        OpenSettings => {
            if !click(world, run, window, |b: &SceneEditorSettingsButton| b.0 == EditorSettingsAction::Open) {
                return Ok(None);
            }
            ChooseLocale
        }
        ChooseLocale | CloseSettings => {
            if !world.resource::<SceneEditorSettingsState>().open { return Ok(None); }
            let english = run.character_mode.as_deref().is_some_and(|m| m.ends_with("-en"));
            let preference = if english { EditorLocalePreference::English } else { EditorLocalePreference::Chinese };
            if step == ChooseLocale {
                let button = visible(world, |b: &SceneEditorSettingsButton| b.0 == EditorSettingsAction::SetLocale(preference));
                if !click_control(world, run, window, button) { return Ok(None); }
                CloseSettings
            } else {
                if world.resource::<EditorSettings>().ui_locale != preference
                    || (*world.resource::<EditorLocale>() == EditorLocale::English) != english { return Ok(None); }
                key(world, window, KeyCode::Escape, Key::Escape, None);
                BeginBatch
            }
        }
        BeginBatch => {
            if world.resource::<SceneEditorSettingsState>().open { return Ok(None); }
            if history == "copies" { Copies(copies::Phase::Narrow) } else { Rename(rename::Phase::First) }
        }
        Rename(phase) => return rename::advance(world, run, window, phase),
        Copies(phase) => return copies::advance(world, run, window, phase),
        Edit => {
            if !state.visible() || state.busy() || state.source() != Some(&source) { return Ok(None); }
            // 追加后选中新片段，时间轴仍为只读。通过原「编辑动画」按钮取得当前 GLB 的历史权限。
            if history == "root" && (state.mix.is_some() || !state.can_edit_selected()
                || current.is_none_or(|s| s.cursor != 1 || !s.dirty() || !edited(s) || s.clip != 1)) {
                return Ok(None);
            }
            let checking = history == "quality" || current.is_some_and(quality::is_fixture);
            if !state.editable() && !click_animation(world, run, window, AnimationCommand::ToggleEditing) {
                return Ok(None);
            }
            if history == "root" { return Ok(Some(Stage::Character(Undo))); }
            if checking { return Ok(Some(Stage::Character(Quality(quality::Phase::Manage)))); }
            if history == "footlock" || run.character_mode.as_deref() == Some("reopen") { FootPrepare } else { Channel }
        }
        FootPrepare => {
            let Some(s) = current.filter(|s| state.editable() && !state.busy() && s.clip == 0) else { return Ok(None); };
            // 显示原骨架工具并停在支撑段。夹具的网格只覆盖躯干和手臂，按真实脚部投影退远取景。
            let action = if state.playing { Some(AnimationCommand::TogglePlayback) }
                else if !s.show_skeleton_tools { Some(AnimationCommand::ToggleSkeletonTools) }
                else if state.pose_tool != feathrise_editor_animation_model::types::PoseTool::Select { Some(AnimationCommand::SelectPose) }
                else if s.position > 0.3 { Some(AnimationCommand::FirstFrame) }
                else if s.position < 0.18 { Some(AnimationCommand::NextFrame) } else { None };
            if let Some(action) = action { click_animation(world, run, window, action); return Ok(None); }
            if s.dirty() || s.foot_stride.is_some() { return Err("锁脚验收需要未修改的自动步距动作".into()); }
            let Some(canvas) = crate::standalone::pose_canvas(world) else { return Ok(None); };
            for foot in [11, 14] {
                let Some((at, ..)) = crate::standalone::joint_move_targets(world, foot) else { return Ok(None); };
                if !canvas.contains(at.as_vec2()) {
                    author::zoom_viewport(world, window, -1.);
                    return Ok(None);
                }
            }
            FootBefore
        }
        FootBefore | FootAfter => {
            let after = step == FootAfter;
            let Some(s) = current.filter(|s| !state.busy() && s.dirty() == after) else { return Ok(None); };
            let reopen = run.character_mode.as_deref() == Some("reopen");
            let (key, image) = if reopen { ("footlock_reopened", "reopen.png") }
                else if after { ("footlock_after", "footlock-after.png") }
                else { ("footlock_before", "footlock-before.png") };
            let document = s.document.clone();
            if !capture(world, run, image)? { return Ok(None); }
            run.steps.insert(key.into(), bridge::foot_lock_probe(&document)?);
            if reopen { return Ok(Some(Stage::Complete)); }
            if after {
                run.steps.insert("footlock_feedback".into(), json!(world.resource::<AnimationEditorState>().status));
                Undo
            } else { FootApply }
        }
        FootApply => {
            let button = run.click.map(|(entity, _)| entity)
                .or_else(|| bridge::original_button(world, AnimationCommand::AutoFootLock));
            if !click_control(world, run, window, button) { return Ok(None); }
            FootAfter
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
                let Some(s) = current.filter(|s| !state.busy() && s.dirty() && edited(s))
                    else { return Ok(None); };
                run.steps.insert(format!("{history}_redo"), json!(s.cursor));
                if history == "quality" && quality::probe(s)? != run.steps["quality_after"] {
                    return Err("重做未恢复修复副本".into());
                }
                if matches!(history, "quality" | "root" | "rename" | "copies") {
                    if !skin::source_unchanged(run, "编辑在显式保存前改写了源文件")? { return Ok(None); }
                    run.steps.insert(format!("{history}_source_unchanged"), json!(true));
                }
                if history == "footlock" && bridge::foot_lock_probe(&s.document)? != run.steps["footlock_after"] {
                    return Err("重做未恢复锁脚后的支撑姿势".into());
                }
                if history != "event" { return Ok(Some(Stage::Character(Save))); }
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
            if history == "root" && !state.editable() { return Ok(None); }
            let Some(s) = current.filter(|s| !state.busy() && s.dirty() && edited(s))
                else { return Ok(None); };
            let cursor = s.cursor;
            if history == "quality" { run.steps.insert("quality_after".into(), quality::probe(s)?); }
            if !action(world, run, EditorAction::Undo) { return Ok(None); }
            run.steps.insert(format!("{history}_edit"), json!(cursor));
            Redo
        }
        Redo => {
            // 服装绑定和挂点新建各自保留第一条修改，仅撤销标记或局部坐标。
            let Some(s) = current.filter(|s| !state.busy() && match history {
                "garment" => s.dirty() && s.document.nodes.len() == 52
                    && matches!(s.document.source_structure().garment(51), Ok(None)),
                "socket" => s.dirty() && equipment::socket_at(s, 0.),
                "root" => !s.dirty() && s.document.clips.len() == 1 && s.document.bone_locked(0),
                "rename" => !s.dirty() && rename::matches_names(s, false),
                "copies" => !s.dirty() && copies::matches_clips(s, false),
                _ => !s.dirty() && !edited(s),
            }) else { return Ok(None); };
            if history == "quality" && quality::probe(s)? != run.steps["quality_before"] {
                return Err("撤销未删除修复副本或改变了源动作".into());
            }
            if history == "footlock" && bridge::foot_lock_probe(&s.document)? != run.steps["footlock_before"] {
                return Err("撤销未恢复原始行走姿势".into());
            }
            let cursor = s.cursor;
            if !action(world, run, EditorAction::Redo) { return Ok(None); }
            run.steps.insert(format!("{history}_undo"), json!(cursor));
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
            if matches!(history, "rename" | "copies") && state.glb_publication_sequence != 0 {
                return Err("批量编辑在显式保存前已发布 GLB".into());
            }
            if !action(world, run, EditorAction::Save) { return Ok(None); }
            Saved
        }
        Saved => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if state.busy() || current.is_none_or(|s| s.dirty()) { return Ok(None); }
            let mode = run.character_mode.clone().ok_or("缺少角色验收模式")?;
            if matches!(history, "rename" | "copies") {
                let Some(s) = object_copy::active(world, run, skin::PATH) else { return Ok(None); };
                // 资产刷新会消费发布消息。用单调序号和活动会话实际采用的版本核对同一次保存。
                let publication = state.glb_publication_sequence;
                if publication == 0 || s.transfer_dirty() || s.cursor != 1 || !edited(s) {
                    return Err("保存未发布或未采用本次批量编辑".into());
                }
                let Some((request, digest)) = object_copy::adopted_digest(run, s)? else { return Ok(None); };
                run.steps.insert("adopted_save".into(), json!({"request":request,"sha256":digest,"publication":publication}));
            }
            run.steps.insert(mode, json!({"save":receipt}));
            return Ok(Some(Stage::Complete));
        }
        Reopen => {
            let Some(s) = current.filter(|s| !state.busy() && !s.dirty()) else { return Ok(None); };
            if matches!(s.document.clips.as_slice(), [_, added] if matches!(added.name.as_str(), "冲刺转身-根运动" | "冲刺转身-原地")
                || added.name.ends_with("-接触校正")) {
                return Ok(Some(Stage::RootMotion(root_motion::Step::Select)));
            }
            if has_hip(s) { return Ok(Some(Stage::Character(OpenDefinition))); }
            if equipment::marked(s) { return Ok(Some(Stage::Character(OpenWeights))); }
            if equipment::socket_at(s, 0.125) {
                return Ok(Some(Stage::Character(Equipment(equipment::Step::SelectSocket))));
            }
            if rename::matches_names(s, true) {
                return Ok(Some(Stage::Character(Rename(rename::Phase::Result))));
            }
            if copies::matches_clips(s, true) {
                return Ok(Some(Stage::Character(Copies(copies::Phase::Result))));
            }
            let doc = &s.document;
            if quality::is_fixture(s) || matches!(doc.clips.as_slice(), [walk] if walk.name == "Walk") {
                return Ok(Some(Stage::SkinAuthor(skin::Stage::Clip)));
            }
            let id = match doc.clips.as_slice() {
                [base, _, baked] if base.events.len() == 1 && baked.events == base.events => baked.source_index,
                _ => return Err("新进程打开的片段、事件或衣物数量不符".into()),
            };
            // 文档先于渲染容器就绪。打开新增的组合并定位末帧，避免把载入中的空画布当成重开证据。
            if !skin::select_clip(world, run, window, skin::PATH, id) { return Ok(None); }
            OpenBaked(id)
        }
        OpenBaked(id) => {
            if !skin::open_clip(world, run, window, id) { return Ok(None); }
            SeekBaked
        }
        SeekBaked => {
            if state.busy() || current.is_none_or(|s| s.clip != 2)
                || !click_animation(world, run, window, AnimationCommand::LastFrame) { return Ok(None); }
            ShowBaked
        }
        ShowBaked => {
            let Some(s) = current.filter(|s| s.clip == 2 && !s.dirty() && !state.playing && !state.busy())
                else { return Ok(None); };
            let Some((time, arm, morph, _)) = skin::bound_surface(world, run) else { return Ok(None); };
            if time != 1. || s.position != time { return Ok(None); }
            let expected = Quat::from_xyzw(0., 0., 0.2, 0.9797959);
            if 1. - arm.dot(expected).abs() > 1e-5 || (morph - 0.9).abs() > 1e-4 {
                return Err("重开组合动作的末帧手臂姿势或形态权重不符".into());
            }
            let doc = &s.document;
            let evidence = json!({"clips":doc.clips.len(),"nodes":doc.nodes.len(),"events":doc.clips[0].events.len(),
                "name":doc.clips[s.clip].name,"time":time,"arm":arm.to_array(),"morph":morph});
            if !capture(world, run, "reopen.png")? { return Ok(None); }
            run.steps.insert("reopen".into(), evidence);
            return Ok(Some(Stage::Complete));
        }
    };
    Ok(Some(Stage::Character(next)))
}

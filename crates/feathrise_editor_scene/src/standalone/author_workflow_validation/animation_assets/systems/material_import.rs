//! 自建工程实窗。按住材质或纹理行经过目标标签，直到真实图元或纹理槽出现才松开。

mod branch;
mod sphere;
use super::*;
use crate::standalone::validation_fixture as ui;
use crate::ui::asset_preview::project_browser_validation::{evidence, project_point};
use crate::ui::file_manager_validation::{DRAG_RELEASE_FRAME, move_cursor, pointer_drag};
use bevy::{image::{ImageAddressMode, ImageFilterMode, ImageSampler}, math::DVec2, mesh::{UvChannel, VertexAttributeValues}, ui::RelativeCursorPosition};
use feathrise_editor_animation_model::{
    data::MaterialSlot, request::{GlbContentDropTarget, GlbTreeSelection}, resources::AnimationDocumentVersion,
};

const FILE: &str = "scene/客栈.glb";
const LIBRARY: &str = "scene/材质库.glb";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Step {
    #[default]
    Open,
    Tree(u8),
    Node,
    Slots,
    Roof,
    BackToLibrary,
    Library,
    Resources,
    Press,
    Hover,
    Release,
    Draft,
    Screenshot,
    Sphere,
    Undo,
    Restored,
    Redo,
    Reapplied,
    Away,
    Back,
    Branch,
    PreviewBranch,
    Single,
    SingleScreenshot,
    Rejected,
    Scene,
    PreviewScene,
    Full,
    Save,
    Receipt,
    Digest,
}

#[derive(Resource, Default)]
struct Probe {
    step: Step,
    reopen: bool,
    local: usize,
    texture: bool,
    second: bool,
    rejecting: bool,
    expanding: bool,
    source: Option<AnimationDocumentVersion>,
    history: Vec<usize>,
    scroll: Option<f32>,
    from: DVec2,
    tab: DVec2,
    frame: u8,
    images: Value,
    capture: Option<evidence::CaptureTask>,
    check_spheres: bool,
    sphere: Option<sphere::Check>,
    parked_view: Option<feathrise_editor_animation_model::media::AssetPreviewNavigation>,
    spheres: Vec<Value>,
    receipt: Option<(u64, Task<String>)>,
}

impl Probe {
    // 先让加载器为没有切线的屋顶生成切线。第二次只换基础色，保留刚加入的法线贴图。
    fn drag_target(&self) -> (ContentKind, usize, &'static str) {
        match (self.texture, self.second) {
            (false, _) => (ContentKind::Material, 0, "slot-second"),
            (true, false) => (ContentKind::Texture, 2, "texture-normal"),
            (true, true) => (ContentKind::Texture, 0, "texture-base"),
        }
    }
}

pub(super) fn start_if_enabled(world: &mut World) -> Result<bool, String> {
    let mode = std::env::var("FEATHRISE_GLB_MATERIAL_IMPORT_VALIDATION").unwrap_or_default();
    if !matches!(mode.as_str(), "1" | "default" | "texture" | "reopen" | "reopen-default" | "reopen-texture") { return Ok(false); }
    world.insert_resource(Probe {
        reopen: mode.starts_with("reopen"),
        local: if mode.ends_with("default") { 0 } else { 2 },
        texture: mode.ends_with("texture"),
        check_spheres: !mode.ends_with("texture")
            && std::env::var("FEATHRISE_GLB_MATERIAL_SPHERE_VALIDATION").as_deref() == Ok("1"),
        ..default()
    });
    reveal_asset(world, FILE)?;
    Ok(true)
}

pub(super) fn diagnostic(world: &mut World) -> Value {
    let details = material_slots::diagnostic(world);
    let over_tab = world.query::<(&GlbContentDropTarget, &RelativeCursorPosition, &InheritedVisibility)>()
        .iter(world).find_map(|(tab, cursor, visible)| (visible.get() && cursor.cursor_over()).then(|| tab.0.clone()));
    let hover = bridge::composition_button(world, "hovered-slot");
    let (kind, id, channel) = world.resource::<Probe>().drag_target();
    let slot = bridge::composition_button(world, channel);
    let cursor = slot.and_then(|e| world.get::<RelativeCursorPosition>(e)).is_some_and(|c| c.cursor_over());
    let author = world.resource::<AnimationEditorState>();
    let can_freeze = author.author_path().is_some_and(|path| author.can_freeze_transfer(path));
    let p = world.resource::<Probe>();
    json!({"step":format!("{:?}",p.step),"history":p.history,"frame":p.frame,"details":details,
        "sphere":p.sphere.as_ref().map(|s| format!("{:?}",s.stage)),
        "origin":p.from.to_array(),"tab":p.tab.to_array(),"hovered_tab":over_tab,"can_freeze":can_freeze,
        "resource":kind.key(),"id":id,"control":channel,
        "slot_cursor":cursor,"accepted_hover":hover.is_some() && hover == slot,"selection_revision":world.resource::<GlbTreeSelection>().revision,
        "projecting":world.resource::<GlbTreeSelection>().projecting,"drag":bridge::composition_drag_origin(world),
        "pressed":world.resource::<ButtonInput<MouseButton>>().pressed(MouseButton::Left)})
}

fn click(world: &mut World, fixture: &mut Fixture, name: &str) -> Result<bool, String> {
    let button = bridge::composition_button(world, name);
    click_property_button(world, fixture, name, button)
}

fn target(world: &World, paths: &Paths) -> bool {
    let author = world.resource::<AnimationEditorState>();
    author.author_path() == Some(paths.assets.join(FILE).as_path()) && !author.busy()
        && author.current().is_some_and(|s| !s.source_changed) && material_slots::published(world)
}

pub(super) fn advance(world: &mut World, fixture: &mut Fixture, paths: &Paths) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut probe: Mut<Probe>| {
        let p = &mut *probe;
        // 球体多次进出目录。原按钮回读已写 process.log，专项摘要保留请求、业务结果和采样证据。
        if p.check_spheres && fixture.trace.last().is_some_and(|entry| entry["kind"] == "original_action_observed") {
            fixture.trace.pop();
        }
        let before = p.step;
        match before {
            Step::Open if expanded_model_ready(world, FILE) && target(world, paths) => {
                let count = if p.reopen { 1 + usize::from(p.texture) } else { 0 };
                if let Some(proof) = observe(world, p, 0, count)? {
                    if p.reopen {
                        p.images = proof;
                        p.step = Step::Screenshot;
                    } else {
                        p.step = Step::Tree(0);
                    }
                }
            }
            Step::Tree(frame) if ui::open_scene_tree(world)? => {
                p.step = ui::scene_tree::set_compact(world, false, frame)?.map_or(Step::Node, Step::Tree);
            }
            Step::Node if click_tree_item(world, fixture, ContentKind::Node, 0)? => p.step = Step::Slots,
            Step::Slots if click(world, fixture, "slots")? => p.step = Step::Roof,
            Step::Roof if p.rejecting && click(world, fixture, "slot-second")? => p.step = Step::Save,
            Step::Roof if !p.rejecting && click(world, fixture, "slot-second")? => {
                reveal_asset(world, LIBRARY)?;
                p.step = Step::Library;
            }
            Step::BackToLibrary if branch::tab(world, fixture, p, LIBRARY)? => p.step = Step::Library,
            Step::Library if p.second && branch::ready(world, paths, LIBRARY)
                || !p.second && expanded_model_ready(world, LIBRARY) => {
                let author = world.resource::<AnimationEditorState>();
                if !author.busy() && author.author_path() == Some(paths.assets.join(LIBRARY).as_path())
                    && let Some(session) = author.current()
                    && !session.source_changed && !session.dirty()
                    && (if p.texture {
                        session.document.material_count() == 0 && session.document.content_count(ContentKind::Texture) == 3
                            && session.document.content_count(ContentKind::Image) == 2
                    } else { session.document.material_name(0) == Some("青瓦") })
                {
                    if !p.source.get_or_insert_with(|| AnimationDocumentVersion::capture(session)).matches(session) {
                        return Err("再次切回时材质库草稿已改变".into());
                    }
                    p.step = Step::Resources;
                }
            }
            Step::Resources if ui::open_scene_tree(world)? => {
                let (kind, id, _) = p.drag_target();
                if material_slots::reveal_resource(world, fixture, kind, id)? {
                    if p.check_spheres && !p.second {
                        p.sphere = Some(sphere::Check::start(world, true, false, id)?);
                        p.step = Step::Sphere;
                    } else { p.step = Step::Press; }
                }
            }
            Step::Press | Step::Hover | Step::Release => drag(world, fixture, paths, p)?,
            Step::Draft | Step::Restored | Step::Reapplied if target(world, paths) => {
                let count = usize::from(p.second) + usize::from(before != Step::Restored);
                if let Some(proof) = observe(world, p, count, count)? {
                    match before {
                        Step::Draft if p.second && !p.texture => p.step = Step::Undo,
                        Step::Draft => {
                            p.images = proof;
                            p.step = Step::Screenshot;
                        }
                        // 整材质撤销第二笔后改选分店。单槽两笔都重做，最后同时保存法线和基础色。
                        Step::Restored => p.step = if p.second && !p.texture { Step::Away } else { Step::Redo },
                        Step::Reapplied if proof != p.images => return Err("重做后的可见贴图与撤销前不符".into()),
                        Step::Reapplied if p.second => p.step = Step::Save,
                        _ => {
                            // 直接回库拖第二项，不能靠重新展开面板或重选目标刷新版本。
                            p.second = true;
                            p.frame = 0;
                            p.step = Step::BackToLibrary;
                        }
                    }
                }
            }
            Step::Screenshot if capture_roof(world, fixture, p)? => {
                if p.check_spheres {
                    p.sphere = Some(sphere::Check::start(world, false, p.reopen, p.local)?);
                    p.step = Step::Sphere;
                } else if p.reopen {
                    return Ok(Some(json!({"history":p.history,"images":p.images})));
                } else { p.step = Step::Undo; }
            }
            Step::Sphere => {
                let check = p.sphere.as_mut().ok_or("缺少材质球验收状态")?;
                if let Some(proof) = check.advance(world, fixture, paths, &mut p.capture)? {
                    p.spheres.push(proof);
                    if p.reopen { return Ok(Some(json!({"history":p.history,"images":p.images,"spheres":p.spheres}))); }
                    p.step = if check.library { Step::Press } else if p.rejecting {
                        // 在球上直接离签。只带走视角，不保活原网格、材质或实体。
                        p.parked_view = Some(check.navigation);
                        Step::Away
                    } else { Step::Undo };
                    p.sphere = None;
                }
            }
            Step::Undo if click(world, fixture, "slot-undo")? => p.step = Step::Restored,
            Step::Redo if click(world, fixture, "slot-redo")? => p.step = Step::Reapplied,
            // 保持首笔未保存。普通离签再回到折叠的检查器，手动点分店图元后重试同一个拖放。
            Step::Away if branch::tab(world, fixture, p, LIBRARY)? => p.step = Step::Back,
            Step::Back if (fixture.click.is_some() || branch::ready(world, paths, LIBRARY))
                && branch::tab(world, fixture, p, FILE)? => p.step = Step::Branch,
            Step::Branch if p.parked_view.is_some() => {
                if branch::restored(world, paths, p.local)? {
                    let restored = world.resource::<feathrise_editor_animation_model::media::AssetPreviewNavigation>();
                    if restored.view != p.parked_view.take().unwrap().view || !restored.framed {
                        return Err("在材质球上切换标签后，分店图元的视角没有恢复".into());
                    }
                    trace(fixture, json!({"kind":"material_sphere_tab_restore","target":"Mesh0/Primitive1"}));
                    p.step = Step::BackToLibrary;
                }
            }
            Step::Branch if target(world, paths) && branch::pick(world, fixture, paths, &mut p.expanding, false)? => p.step = Step::PreviewBranch,
            Step::PreviewBranch if branch::preview(world, fixture, false)? => p.step = Step::Single,
            Step::Single if branch::unchanged(world, paths, p.local)? => {
                p.step = Step::SingleScreenshot;
            }
            Step::SingleScreenshot if capture_roof(world, fixture, p)? => {
                p.frame = 0;
                p.rejecting = true;
                if p.check_spheres {
                    p.sphere = Some(sphere::Check::start(world, false, false, p.local)?);
                    p.step = Step::Sphere;
                } else { p.step = Step::BackToLibrary; }
            }
            Step::Rejected if branch::restored(world, paths, p.local)? => {
                p.step = Step::Scene;
            }
            Step::Scene if branch::pick(world, fixture, paths, &mut p.expanding, true)? => p.step = Step::PreviewScene,
            Step::PreviewScene if branch::preview(world, fixture, true)? => p.step = Step::Full,
            Step::Full if target(world, paths) => {
                if let Some(proof) = observe(world, p, 1, 1)? {
                    if proof != p.images { return Err("从分店返回后客栈屋顶图像已改变".into()); }
                    p.step = Step::Node;
                }
            }
            Step::Save if click(world, fixture, "slot-save")? => p.step = Step::Receipt,
            Step::Receipt if target(world, paths) => {
                let author = world.resource::<AnimationEditorState>();
                if let Some((ticket, bytes)) = author.current().and_then(|s| s.adopted_disk_save()) {
                    let source = author.sessions.get(&paths.assets.join(LIBRARY)).ok_or("材质库已关闭")?;
                    if source.dirty() || source.source_changed || !p.source.as_ref().is_some_and(|v| v.matches(source)) {
                        return Err("材质库版本发生变化".into());
                    }
                    let bytes = bytes.clone();
                    p.receipt = Some((ticket, IoTaskPool::get().spawn(async move { io::hash(&bytes) })));
                    p.step = Step::Digest;
                }
            }
            Step::Digest => {
                let (ticket, task) = p.receipt.as_mut().ok_or("缺少保存任务回执")?;
                if let Some(hash) = check_ready(task) {
                    return Ok(Some(json!({"history":p.history,"images":p.images,"request":*ticket,"sha256":hash,"spheres":p.spheres})));
                }
            }
            _ => {}
        }
        // 保留业务结果和输入轨迹。过渡步骤不占公共夹具的有界记录，避免挤掉第一次落点的截图证据。
        if before != p.step && matches!(before, Step::Draft | Step::Restored | Step::Reapplied
            | Step::Single | Step::Rejected | Step::Full | Step::Receipt) {
            let mut entry = json!({"kind":"material_import","step":format!("{before:?}"),"history":p.history});
            // 保存只携带最后一次结果。两笔单槽操作分别留下五张实际图片的回执，供独立复查。
            if p.texture && before == Step::Draft { entry["images"] = p.images.clone(); }
            trace(fixture, entry);
        }
        Ok(None)
    })
}

/// 从当前实体和实际网格投影夹具三角形的重心。避开网格线和边缘的选中描边。
fn triangle_region(world: &mut World, entity: Entity, color: fn(u8, u8, u8) -> bool) -> Option<evidence::Region> {
    let mesh = world.resource::<Assets<Mesh>>().get(&world.get::<Mesh3d>(entity)?.0)?;
    let [a, b, c] = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()? else { return None; };
    let center = (Vec3::from(*a) + Vec3::from(*b) + Vec3::from(*c)) / 3.;
    let point = world.get::<GlobalTransform>(entity)?.transform_point(center);
    let pixel = project_point(world, point)?;
    let rect = URect::from_corners((pixel - 4.).as_uvec2(), (pixel + 4.).as_uvec2());
    Some(evidence::Region::Material(rect, color))
}

/// 句柄就绪后各管线仍可能分帧出图。整根必须在同一张图上看到屋顶和其余三个未改图元。
fn capture_roof(world: &mut World, fixture: &mut Fixture, p: &mut Probe) -> Result<bool, String> {
    let original: fn(u8, u8, u8) -> bool = if p.texture {
        // 首笔只加法线。四处原漆 [128,128,255] 都偏蓝紫，第二笔只有客栈屋顶换成青瓦。
        |r, g, b| b.saturating_sub(r.max(g)) >= 3 && g.saturating_sub(r) < 3
    } else if p.local == 0 {
        |r, g, b| r.min(g).min(b) > 0 && r.max(g).max(b) - r.min(g).min(b) < 12
    } else {
        |r, g, b| r / 2 > g.max(b)
    };
    let mut checks = Vec::with_capacity(4);
    let name = if p.step == Step::SingleScreenshot {
        let Some(entity) = world.resource::<AssetPreviewState>().model.as_ref().and_then(|m| m.primitive_root) else { return Ok(false); };
        let Some(check) = triangle_region(world, entity, original) else { return Ok(false); };
        checks.push(check);
        "material-import-branch.png"
    } else {
        let Some(rows) = material_slots::visible_primitives(world, FILE) else { return Ok(false); };
        let normal_only = p.texture && !p.second && !p.reopen;
        for i in [1, 0, 2, 3] {
            let color = if i == 1 && !normal_only { cyan_tile } else { original };
            let Some(check) = triangle_region(world, rows[i].0, color) else { return Ok(false); };
            checks.push(check);
        }
        if p.reopen { "material-import-reopen.png" }
        else if normal_only { "texture-normal-draft.png" } else { "material-import-draft.png" }
    };
    capture_material(world, fixture, &mut p.capture, name, checks)
}

fn cyan_tile(r: u8, g: u8, b: u8) -> bool {
    b >= g && g.saturating_sub(r) >= 3
}

// 整根、单体和材质球共用同一个在途回读及证据格式。全部区域同时命中才留图。
fn capture_material(world: &mut World, fixture: &mut Fixture, pending: &mut Option<evidence::CaptureTask>,
    name: &str, checks: Vec<evidence::Region>) -> Result<bool, String> {
    let output = PathBuf::from(std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("材质截图缺少自有目录")?);
    let Some(proof) = evidence::capture(world, pending, &output.join(name), checks)? else { return Ok(false); };
    trace(fixture, json!({"kind":"material_pixels","file":name,"proof":proof}));
    Ok(true)
}

fn drag(world: &mut World, fixture: &mut Fixture, paths: &Paths, p: &mut Probe) -> Result<(), String> {
    let (kind, id, channel) = p.drag_target();
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
    // 展开分组后，行池和标签会重新排版。按下前复核当前行，按住期间只移动到仍在屏幕上的客栈标签。
    let waiting_tab = p.step == Step::Hover && world.resource::<AssetPreviewWorkspace>().expanded.as_ref()
        .is_some_and(|tab| tab.path == LIBRARY);
    if p.step == Step::Press && p.frame <= 1 || waiting_tab {
        let Some((tab, point)) = world.query::<(Entity, &GlbContentDropTarget, &UiGlobalTransform, &ComputedNode)>()
            .iter(world).find_map(|(e, tab, transform, node)| (tab.0 == FILE && !node.is_empty())
                .then_some((e, transform.translation.as_dvec2()))) else { return Ok(()); };
        if !reveal_workspace_tab(world, fixture, window, tab, &mut p.scroll)? { return Ok(()); }
        p.tab = point;
        if waiting_tab {
            move_cursor(world, window, point);
            return Ok(());
        }
    }
    if p.step == Step::Press {
        if p.frame <= 1 {
            if !bridge::input_ready(world) || world.resource::<GlbTreeSelection>().projecting
                || !crate::ui::asset_preview::gltf_tree::validation_tree_settled(world, &paths.assets.join(LIBRARY))
            { return Ok(()); }
            let Some(row) = tree_item(world, kind, id) else { return Ok(()); };
            let Some(origin) = crate::standalone::glb_tree_validation::caption_point(world, row) else { return Ok(()); };
            if origin != p.from || !world.get::<RelativeCursorPosition>(row).is_some_and(|cursor| cursor.cursor_over()) {
                p.frame = 0; // pointer_drag 的第 0 帧只移动，不重复按键。
            }
            if p.frame == 1 {
                trace(fixture, json!({"kind":"material_import_press","resource":kind.key(),"id":id,
                    "row":origin.to_array(),"tab":p.tab.to_array()}));
            }
            p.from = origin;
        }
        pointer_drag(world, window, p.from, p.tab, &mut p.frame);
        if p.frame == DRAG_RELEASE_FRAME {
            if bridge::composition_drag_origin(world) != Some(paths.assets.join(LIBRARY).as_path()) {
                return Err(format!("{}行按下后未保留来源，位置 {:?}，{}", kind.label(), p.from, bridge::diagnostic(world)));
            }
            p.step = Step::Hover;
        }
    } else if p.step == Step::Hover {
        // 不调用打开目标文件的辅助入口。切签必须来自刚才的按住悬停。
        if p.rejecting {
            if branch::ready(world, paths, FILE) {
                branch::no_target(world)?;
                if pointer_drag(world, window, p.from, p.tab, &mut p.frame) { p.step = Step::Rejected; }
            }
            return Ok(());
        }
        if !target(world, paths) || world.resource::<GlbTreeSelection>().projecting
            || !crate::ui::asset_preview::gltf_tree::validation_tree_settled(world, &paths.assets.join(FILE))
        { return Ok(()); }
        let Some(slot) = bridge::composition_button(world, channel) else { return Ok(()); };
        if !ui::ui_visible(world, slot) { ui::reveal_property_control(world, slot)?; return Ok(()); }
        let point = world.get::<UiGlobalTransform>(slot).ok_or("目标槽未排版")?.translation.as_dvec2();
        if std::mem::replace(&mut p.from, point) == point {
            p.frame = 2; // 延续同一次按下，后半段只发送移动和松开。
            p.step = Step::Release;
        }
    } else {
        if p.frame == DRAG_RELEASE_FRAME {
            // 切签后的目录复验和画布命中可能晚于排版。等真正的槽位提示出现，全程保持同一次按下。
            if bridge::composition_drag_origin(world) != Some(paths.assets.join(LIBRARY).as_path()) {
                return Err(format!("松手前已丢失原始拖动，{}", bridge::diagnostic(world)));
            }
            let Some(slot) = bridge::composition_button(world, channel) else { return Ok(()); };
            let point = world.get::<UiGlobalTransform>(slot).ok_or("松手前目标槽未排版")?.translation.as_dvec2();
            let cursor = world.get::<RelativeCursorPosition>(slot).is_some_and(|c| c.cursor_over());
            let hit = bridge::composition_button(world, "hovered-slot") == Some(slot);
            if std::mem::replace(&mut p.from, point) != point || !cursor || !hit || !target(world, paths) {
                move_cursor(world, window, point);
                return Ok(());
            }
            trace(fixture, json!({"kind":"glb_drop","resource":kind.key(),"id":id,"control":channel,"point":point.to_array()}));
        }
        if pointer_drag(world, window, p.tab, p.from, &mut p.frame) { p.step = Step::Draft; }
    }
    Ok(())
}

// 只读已经发布的真实四个图元。初始、撤销和干净重开分别核对历史，不能只比较槽编号。
fn observe(world: &mut World, p: &mut Probe, expected_cursor: usize, imports: usize) -> Result<Option<Value>, String> {
    let author = world.resource::<AnimationEditorState>();
    let Some(session) = author.current() else { return Ok(None); };
    if session.cursor != expected_cursor || session.dirty() != (expected_cursor != 0) {
        if p.step == Step::Draft && !author.busy() {
            return Err(format!("松手后未产生第 {expected_cursor} 笔历史，游标 {}，{}", session.cursor, author.status));
        }
        return Ok(None);
    }
    let cursor = session.cursor;
    let edits = usize::from(!p.reopen && p.step != Step::Open) + usize::from(p.second);
    // 单槽首笔需要隔离实例共享的材质，第二笔应原位编辑已经独占的材质。
    let added = if p.texture { imports.min(1) } else { imports };
    if session.history.len() != edits || session.document.material_count() != p.local + added {
        return Err("跨文件替换没有形成独立的一笔历史或材质数量不符".into());
    }
    if p.texture && (session.document.content_count(ContentKind::Texture) != 2 + imports
        || session.document.content_count(ContentKind::Image) != 1 + imports)
    { return Err("单槽历史没有连同对应贴图依赖一起撤销或重做".into()); }
    for i in 0..4 {
        let slot = MaterialSlot { node: i / 2, primitive: i % 2 };
        let expected = if i == 1 && added > 0 { Some(p.local + added - 1) } else { (p.local != 0).then_some(0) };
        if session.document.slot_material(slot) != Some(expected) { return Err(format!("图元 {i} 材质槽不符")); }
    }
    let Some(primitives) = material_slots::visible_primitives(world, FILE) else { return Ok(None); };
    let assets = world.resource::<Assets<StandardMaterial>>();
    let meshes = world.resource::<Assets<Mesh>>();
    let mut proof = Value::Null;
    for (index, (_, mesh, handle)) in primitives.iter().enumerate() {
        let Some(material) = assets.get(handle) else { return Ok(None); };
        let Some(mesh) = meshes.get(mesh) else { return Ok(None); };
        let roof = index == 1 && imports != 0;
        let tangent = mesh.try_attribute_option(Mesh::ATTRIBUTE_TANGENT).map_err(|e| e.to_string())?;
        if roof {
            if !matches!(tangent, Some(VertexAttributeValues::Float32x4(values)) if values.len() == 3 && values.iter().all(|t|
                Vec3::new(t[0], t[1], t[2]).is_normalized() && t[3].abs() == 1.0))
            { return Err("屋顶法线贴图缺少有效切线".into()); }
        } else if tangent.is_some() {
            return Err(format!("图元 {index} 意外产生切线"));
        }
        if p.texture {
            if !mesh.contains_attribute(Mesh::ATTRIBUTE_UV_1) { return Err("目标的第二套 UV 丢失".into()); }
            let observed = inspect_slots(material, world.resource::<Assets<Image>>(), if roof { imports } else { 0 })
                .map_err(|e| format!("图元 {index} 的单槽预览异常：{e}"))?;
            if roof { proof = observed; }
        } else if roof {
            proof = inspect_images(material, world.resource::<Assets<Image>>())?;
        } else {
            let color = if p.local == 0 { [1.;4] } else { [0.8,0.05,0.04,1.] };
            if !near_color(material.base_color.to_linear().to_f32_array(), color)
                || material.base_color_texture.is_some() || material.metallic_roughness_texture.is_some()
                || material.normal_map_texture.is_some()
            { return Err(format!("非目标图元 {index} 的实际预览被改变")); }
        }
    }
    p.history.push(cursor);
    Ok(Some(proof))
}

fn inspect_slots(material: &StandardMaterial, images: &Assets<Image>, imports: usize) -> Result<Value, String> {
    if !near_color(material.base_color.to_linear().to_f32_array(), [0.9,0.8,0.7,1.])
        || !near_color(material.emissive.to_f32_array(), [0.0008,0.0007,0.0006,1.])
        || (material.perceptual_roughness - 0.44).abs() > 1e-5 || (material.metallic - 0.32).abs() > 1e-5
        || material.cull_mode.is_some() || !material.double_sided || material.base_color_channel != UvChannel::Uv1
        || material.normal_map_channel != UvChannel::Uv0 || material.metallic_roughness_channel != UvChannel::Uv0
        || material.occlusion_channel != UvChannel::Uv0 || material.emissive_channel != UvChannel::Uv0
        || material.uv_transform.translation != Vec2::new(0.25, 0.125)
    { return Err("原有漆色、发光、金粗、双面或纹理 UV 被改写".into()); }
    let base = material.base_color_texture.as_ref().ok_or("基础色丢失")?;
    let metal = material.metallic_roughness_texture.as_ref().ok_or("金粗丢失")?;
    let emissive = material.emissive_texture.as_ref().ok_or("发光丢失")?;
    let occlusion = material.occlusion_texture.as_ref().ok_or("遮蔽丢失")?;
    // 未替换时基础色与发光共用旧纹理，金粗与遮蔽则始终共用另一张线性纹理。
    if base == metal || (base == emissive) != (imports < 2) || occlusion != metal
        || material.normal_map_texture.is_some() != (imports > 0)
    { return Err("贴图句柄共享关系不符".into()); }
    let old = [128,128,255,255];
    let mut proof = vec![
        inspect_image(images, base, true, true, if imports == 2 { [35,128,159,255] } else { old })?,
        inspect_image(images, metal, false, false, old)?,
        inspect_image(images, emissive, true, true, old)?,
        inspect_image(images, occlusion, false, false, old)?,
    ];
    if let Some(normal) = &material.normal_map_texture {
        proof.push(inspect_image(images, normal, false, true, [128,128,255,255])?);
    }
    Ok(Value::Array(proof))
}

fn inspect_images(material: &StandardMaterial, images: &Assets<Image>) -> Result<Value, String> {
    if !near_color(material.base_color.to_linear().to_f32_array(), [0.65,0.8,0.9,1.])
        || (material.perceptual_roughness - 0.73).abs() > 1e-5 || (material.metallic - 0.21).abs() > 1e-5
        || material.cull_mode.is_some() || !material.double_sided
    { return Err("青瓦实际材质的系数或双面设置错误".into()); }
    let base = material.base_color_texture.as_ref().ok_or("青瓦无基础色贴图")?;
    let metal = material.metallic_roughness_texture.as_ref().ok_or("青瓦无金属粗糙度贴图")?;
    let normal = material.normal_map_texture.as_ref().ok_or("青瓦无法线贴图")?;
    if base == metal || base == normal || metal == normal { return Err("不同纹理用途共用了图片句柄".into()); }
    let mut proof = Vec::new();
    for (handle, srgb, repeat, rgba) in [
        (base, true, true, [35u8,128,159,255]),
        (metal, false, false, [35,128,159,255]),
        (normal, false, true, [128,128,255,255]),
    ] {
        proof.push(inspect_image(images, handle, srgb, repeat, rgba)?);
    }
    Ok(Value::Array(proof))
}

fn inspect_image(images: &Assets<Image>, handle: &Handle<Image>, srgb: bool, repeat: bool, rgba: [u8;4]) -> Result<Value, String> {
    let image = images.get(handle).ok_or("可见材质指向未就绪图片")?;
    let ImageSampler::Descriptor(sampler) = &image.sampler else { return Err("未使用指定采样器".into()); };
    let address = if repeat { ImageAddressMode::Repeat } else { ImageAddressMode::ClampToEdge };
    let filter = if repeat { ImageFilterMode::Nearest } else { ImageFilterMode::Linear };
    if image.texture_descriptor.format.is_srgb() != srgb || image.data.as_deref() != Some(rgba.as_slice())
        || sampler.address_mode_u != address || sampler.address_mode_v != address
        || sampler.mag_filter != filter || sampler.min_filter != filter
    { return Err(format!("图像像素、颜色空间或采样器不符：{:?} {sampler:?}", image.texture_descriptor.format)); }
    Ok(json!({"srgb":srgb,"rgba":rgba,"address":format!("{address:?}"),"filter":format!("{filter:?}")}))
}

//! 独立 GLB 主动清理的窗口验证。复用原立方体普通保存、内容树、翻页、顶栏命令和真实材质读取。
use super::{PATH, surface, super::*};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind}, request::GlbTreeSelection, resources::Session,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Step {
    Select, Export, WriteCopy, Open, Review(usize), Close, Cancelled, Again, Confirm,
    Applied, Undone, Redone, Save, Saved, Empty,
}

// 全部待删项与第一个移动项均逐页读取实际 Text，验证编号、名称及顺序。
const PAGES: [(&str, &str); 5] = [
    ("meshes[0]", "旧网格"), ("materials[0]", "旧材质"), ("textures[0]", "旧纹理"),
    ("images[0]", "旧图像"), ("meshes[1]", "使用中"),
];

/// 本专项只有结构事务。直接查询已采用文档的固定位置，不在帧上打包或扫描 GLB。
fn sample(session: &Session, cleaned: bool) -> Result<Value, String> {
    let j = session.document.source_structure().json();
    let n = usize::from(!cleaned);
    let counts = ["meshes", "materials", "textures", "images"].map(|k| j[k].as_array().map_or(0, Vec::len));
    if counts[0] != n + 2 || counts[2] != n + 1 || counts[3] != n + 1
        || j["nodes"][0]["mesh"] != n || j["nodes"][1]["mesh"] != n + 1
        || j["meshes"][n]["primitives"][0]["material"] != n
        || j["materials"][n]["name"] != "保留材质"
        || j["materials"][n]["pbrMetallicRoughness"]["baseColorTexture"]["index"] != n
        || j["textures"][n]["source"] != n || j["textures"][n]["sampler"] != 1
        || j["images"][n]["name"] != "共用图像"
        || !cleaned && (j["materials"][0]["emissiveTexture"]["index"] != 1
            || j["meshes"][0]["primitives"][0]["material"] != 0)
    {
        return Err(format!("普通保存或清理后共享贴图、立方体、材质或重排编号不符 {counts:?}"));
    }
    Ok(json!({"cursor":session.cursor,"history":session.history.len(),"dirty":session.dirty(),
        "counts":counts,"shared_image":j["images"][n]["name"],"mesh":n}))
}

/// 后台换文档时旧画面仍可见。只有完整画布已经采用这一份文档，才能把材质当作当前回执。
fn displayed(world: &World, session: &Session) -> bool {
    world.resource::<AssetPreviewState>().displayed_model_document(&session.document).is_some()
        && surface::displayed(world).is_some_and(|(uv, texture)| texture && uv.len() == 12)
}

fn action(world: &mut World, run: &mut Run, window: Entity, id: &str) -> bool {
    let button = workflow_validation::composition_button(world, id);
    character::click_control(world, run, window, button)
}

fn caption(world: &mut World, window: Entity) -> Option<String> {
    let entity = workflow_validation::composition_button(world, "dependency-caption")?;
    if !crate::ui::file_manager_validation::reveal_rules_control(world, window, entity, &mut None) { return None; }
    Some(world.get::<Text>(entity)?.0.clone())
}

pub(in super::super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step)
    -> Result<Option<Stage>, String> {
    use Step::*;
    let source = run.assets.join(PATH);
    let state = world.resource::<AnimationEditorState>();
    let Some(session) = state.current().filter(|_| !state.busy() && state.author_path() == Some(source.as_path()))
        else { return Ok(None); };
    let reopen = run.character_mode.as_deref() == Some("cleanup-reopen");
    let cursor = session.cursor;
    let base = run.steps.get("cleanup_before").and_then(|v| v["cursor"].as_u64()).unwrap_or(0) as usize;
    let top = |world: &mut World, run: &mut Run, command|
        click(world, run, window, |b: &SceneEditorActionButton| b.0 == command);
    let next = match step {
        Select => {
            if session.dirty() || !displayed(world, session) { return Ok(None); }
            let current = sample(session, reopen)?;
            let row = gltf_tree::validation_node_row(world, 0);
            if !character::click_control(world, run, window, row) { return Ok(None); }
            run.steps.insert(if reopen { "cleanup_reopen" } else { "cleanup_before" }.into(), current);
            if reopen { Again } else { Export }
        }
        Export => {
            let tree = world.resource::<GlbTreeSelection>();
            if tree.path.as_ref() != Some(&source) || tree.item != Some(ContentItem { kind:ContentKind::Node, id:0 })
                || !action(world, run, window, "export") { return Ok(None); }
            WriteCopy
        }
        WriteCopy => {
            if !action(world, run, window, "confirm") { return Ok(None); }
            Open
        }
        Open => {
            if !state.selection_written { return Ok(None); }
            let snapshot = sample(session, false)?;
            if snapshot != run.steps["cleanup_before"] { return Err("所选另存改变了原文档或历史".into()); }
            let receipt = state.status.clone();
            if !action(world, run, window, "cleanup") { return Ok(None); }
            run.steps.insert("cleanup_copy".into(), json!(receipt));
            Review(0)
        }
        Review(page) => {
            if sample(session, false)? != run.steps["cleanup_before"] { return Err("预览提前发布了候选".into()); }
            let (id, name) = PAGES[page];
            let key = format!("cleanup_page_{page}");
            if !run.steps.contains_key(&key) {
                let Some(text) = caption(world, window).filter(|text| text.contains(id) && text.contains(name))
                    else { return Ok(None); };
                if page + 1 == PAGES.len() && !text.contains("→ meshes[0]") {
                    return Err("清理预览未显示保留网格的新编号".into());
                }
                run.steps.insert(key, json!(text));
                return Ok(None); // 等该页完成一帧绘制后再取证。
            }
            if page + 1 == PAGES.len() {
                if !capture(world, run, "cleanup-remap.png")? { return Ok(None); }
                Close
            } else {
                if !action(world, run, window, "dependency-next") { return Ok(None); }
                Review(page + 1)
            }
        }
        Close => {
            if !action(world, run, window, "dependency-close") { return Ok(None); }
            Cancelled
        }
        Cancelled => {
            let current = sample(session, false)?;
            if current != run.steps["cleanup_before"] { return Err("取消预览改动了历史或草稿".into()); }
            if workflow_validation::composition_button(world, "dependency-caption").is_some()
                || !capture(world, run, "cleanup-cancel.png")? { return Ok(None); }
            run.steps.insert("cleanup_cancel".into(), current);
            Again
        }
        Again => {
            if !action(world, run, window, "cleanup") { return Ok(None); }
            if reopen { Empty } else { Confirm }
        }
        Confirm => {
            if sample(session, false)? != run.steps["cleanup_before"] { return Err("确认前原草稿有变".into()); }
            if !run.screenshots.contains_key("cleanup-preview.png") {
                if !caption(world, window).is_some_and(|v| v.contains(PAGES[0].0))
                    || workflow_validation::composition_button(world, "cleanup-confirm").is_none() { return Ok(None); }
                capture(world, run, "cleanup-preview.png")?;
                return Ok(None);
            }
            if !action(world, run, window, "cleanup-confirm") { return Ok(None); }
            Applied
        }
        Applied | Undone | Redone => {
            let applied = step != Undone;
            if cursor != base + usize::from(applied) || session.dirty() != applied { return Ok(None); }
            let current = sample(session, applied)?;
            if session.history.len() != base + 1 { return Err("清理未形成单笔可回放历史".into()); }
            if !displayed(world, session) { return Ok(None); }
            if step == Applied {
                if !run.screenshots.contains_key("cleanup-applied.png") {
                    capture(world, run, "cleanup-applied.png")?;
                    return Ok(None);
                }
                if !top(world, run, EditorAction::Undo) { return Ok(None); }
                run.steps.insert("cleanup_applied".into(), current);
                Undone
            } else if step == Undone {
                if !top(world, run, EditorAction::Redo) { return Ok(None); }
                run.steps.insert("cleanup_undo".into(), current);
                Redone
            } else {
                // 沿用普通保存已经归还的读取槽。确认、撤销和重做都不能提前改写文件。
                if run.author.readback.is_none() {
                    run.author.readback = Some(IoTaskPool::get().spawn(async move {
                        fs::read(source).map(|bytes| json!(evidence::sha256(&bytes))).map_err(|e| e.to_string())
                    }));
                }
                let Some(hash) = run.author.readback.as_mut().and_then(check_ready) else { return Ok(None); };
                run.author.readback = None;
                let hash = hash?;
                if hash != run.steps["standalone_glb_cuboid_saved"]["disk"]["source_after_sha256"] {
                    return Err("显式保存前清理流程改写了原文件".into());
                }
                run.steps.insert("cleanup_before_save_sha256".into(), hash);
                run.steps.insert("cleanup_redo".into(), current);
                Save
            }
        }
        Save => {
            if !top(world, run, EditorAction::Save) { return Ok(None); }
            Saved
        }
        Saved => {
            let Some((_, receipt)) = state.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
                else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if session.dirty() { return Ok(None); }
            let mut result = sample(session, true)?;
            result["save"] = json!(receipt);
            run.steps.insert("cleanup_saved".into(), result);
            return Ok(Some(Stage::Complete));
        }
        Empty => {
            if sample(session, true)? != run.steps["cleanup_reopen"] { return Err("重开复查产生了额外历史".into()); }
            let Some(text) = caption(world, window).filter(|s| s.contains("没有未使用") || s.contains("No unused"))
                else { return Ok(None); };
            if workflow_validation::composition_button(world, "cleanup-confirm").is_some() {
                return Err("没有待删项仍可确认清理".into());
            }
            if !run.steps.contains_key("cleanup_empty") {
                run.steps.insert("cleanup_empty".into(), json!(text));
                return Ok(None);
            }
            if !capture(world, run, "reopen.png")? { return Ok(None); }
            return Ok(Some(Stage::Complete));
        }
    };
    Ok(Some(Stage::Cleanup(next)))
}

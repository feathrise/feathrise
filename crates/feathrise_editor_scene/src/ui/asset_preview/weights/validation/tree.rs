//! 自建长骨架夹具，逐帧通过真实窗口输入验收 GLB 树的折叠、缩进和滚动选骨。

use super::super::super::{
    gltf_tree::{self, Slot},
    rigging_validation as input,
};
use super::*;
use crate::ui::sidebars::EditorNavigatorTab;
use crate::ui::gltf_browser::SceneEditorGltfBrowserList;
use bevy::tasks::IoTaskPool;
use feathrise_editor_ui::{InteractionButton, UiInteraction};
use std::{
    io::Write,
    sync::{Mutex, mpsc},
};

const MODEL: &str = "gltf-tree-fixture.glb";
const JOINTS: usize = 65;
const IMAGES: [&str; 4] = [
    "gltf-tree-collapsed.png",
    "gltf-tree-child-collapsed.png",
    "gltf-tree-expanded.png",
    "gltf-tree-selected.png",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Locate,
    Open,
    Enter,
    Tree,
    Layout,
    CloseRoot,
    RootClosed,
    CaptureClosed,
    OpenRoot,
    RootOpened,
    CloseChild,
    ChildClosed,
    CaptureChild,
    OpenChild,
    ChildOpened,
    CaptureExpanded,
    Scroll,
    Pick,
    Selected,
    CaptureSelected,
    Finish,
}

#[derive(Resource)]
struct TreeRun {
    root: PathBuf,
    assets: PathBuf,
    digest: String,
    stage: Stage,
    started: Instant,
    stage_started: Instant,
    click: Option<(Entity, bool)>,
    capture: Option<Mutex<mpsc::Receiver<Result<(), String>>>>,
    indentation: [f32; 2],
    initial_scroll: f32,
    final_scroll: f32,
    wheel_time: Instant,
    chosen: Option<(usize, usize)>,
    open_click_observed: bool,
    open_work_observed: bool,
}

pub(super) fn install(app: &mut App, root: PathBuf, assets: PathBuf) -> Result<(), String> {
    if ["gltf-tree.json", "gltf-tree-failure.json"]
        .into_iter()
        .chain(IMAGES)
        .any(|name| root.join(name).exists())
    {
        return Err("GLB 树验收需要新的夹具目录".into());
    }
    let path = assets.join(MODEL);
    let data = fixture()?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .and_then(|mut file| file.write_all(&data))
        .map_err(|error| format!("创建自有 GLB 夹具失败：{error}"))?;
    let digest = Sha256::digest(&data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    app.insert_resource(TreeRun {
        root,
        assets,
        digest,
        stage: Stage::Locate,
        started: Instant::now(),
        stage_started: Instant::now(),
        click: None,
        capture: None,
        indentation: [0.; 2],
        initial_scroll: 0.,
        final_scroll: 0.,
        wheel_time: Instant::now(),
        chosen: None,
        open_click_observed: false,
        open_work_observed: false,
    })
    .add_systems(Update, focus.before(crate::SceneEditorSystemSet::Input))
    .add_systems(Last, drive.after(bevy::gizmos::GizmoMeshSystems));
    Ok(())
}

/// GLB 中仅包含测试三角形及真实的 65 级蒙皮关节；文件独占创建在已校验归属的工程内。
pub(in crate::ui::asset_preview::weights) fn fixture() -> Result<Vec<u8>, String> {
    let mut bin = Vec::new();
    let mut views = Vec::new();
    fn append(bin: &mut Vec<u8>, views: &mut Vec<Value>, data: &[u8]) {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        views.push(json!({"buffer":0,"byteOffset":bin.len(),"byteLength":data.len()}));
        bin.extend_from_slice(data);
    }
    fn floats(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
        values.into_iter().flat_map(f32::to_le_bytes).collect()
    }
    append(
        &mut bin,
        &mut views,
        &floats([-0.5, 0., 0., 0.5, 0., 0., 0., 1., 0.]),
    );
    append(&mut bin, &mut views, &[0, 0, 1, 0, 2, 0]);
    append(&mut bin, &mut views, &[0; 12]);
    append(&mut bin, &mut views, &floats([1., 0., 0., 0.].repeat(3)));
    let identity = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    append(&mut bin, &mut views, &floats(identity.repeat(JOINTS)));
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let mut nodes = (0..JOINTS)
        .map(|index| {
            let name = match index {
                0 => "TreeRoot".into(),
                1 => "TreeChild".into(),
                64 => "TreeFarJoint".into(),
                _ => format!("TreeJoint{index}"),
            };
            let mut node = json!({"name":name,"translation":[0.,0.01,0.]});
            if index + 1 < JOINTS {
                node["children"] = json!([index + 1]);
            }
            node
        })
        .collect::<Vec<_>>();
    nodes.push(json!({"name":"FixtureMesh","mesh":0,"skin":0}));
    let doc = json!({
        "asset":{"version":"2.0"}, "scene":0,
        "scenes":[{"name":"TreeFixture","nodes":[0,JOINTS]}], "nodes":nodes,
        "meshes":[{"name":"FixtureMesh","primitives":[{"attributes":{"POSITION":0,"JOINTS_0":2,"WEIGHTS_0":3},"indices":1}]}],
        "skins":[{"joints":(0..JOINTS).collect::<Vec<_>>(),"skeleton":0,"inverseBindMatrices":4}],
        "buffers":[{"byteLength":bin.len()}], "bufferViews":views,
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[-0.5,0.,0.],"max":[0.5,1.,0.]},
            {"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"},
            {"bufferView":2,"componentType":5121,"count":3,"type":"VEC4"},
            {"bufferView":3,"componentType":5126,"count":3,"type":"VEC4"},
            {"bufferView":4,"componentType":5126,"count":JOINTS,"type":"MAT4"}
        ]
    });
    let mut json = serde_json::to_vec(&doc).map_err(|error| error.to_string())?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2_u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}

pub(super) struct Row {
    pub(super) entity: Entity,
    branch: Entity,
    pub(super) text: Entity,
    icon: Entity,
}

/// 检查虚拟行确实位于当前裁剪范围；池内未显示的旧行不能当作用户可见证据。
pub(super) fn row(world: &mut World, needle: &str) -> Option<Row> {
    let labels = gltf_tree::validation_rows(world)?.1;
    let label = labels.iter().find(|label| label.contains(needle))?;
    let rows = world
        .query_filtered::<(Entity, &Node, &Children), With<Slot>>()
        .iter(world)
        .filter(|(_, node, _)| node.display != Display::None)
        .map(|(entity, _, children)| (entity, children.iter().collect::<Vec<_>>()))
        .collect::<Vec<_>>();
    for (entity, children) in rows {
        let branch = children
            .iter()
            .copied()
            .find(|&child| world.get::<InteractionButton>(child).is_some())?;
        for child in children {
            let Some(caption) = world.get::<Children>(child) else {
                continue;
            };
            let text = caption
                .iter()
                .find(|&item| world.get::<Text>(item).is_some_and(|text| text.0 == *label));
            let icon = caption
                .iter()
                .find(|&item| world.get::<ImageNode>(item).is_some());
            if let (Some(text), Some(icon)) = (text, icon) {
                return Some(Row {
                    entity,
                    branch,
                    text,
                    icon,
                });
            }
        }
    }
    None
}

pub(super) fn visible<T: Component>(world: &mut World, matches: impl Fn(&T) -> bool) -> Option<Entity> {
    world
        .query::<(
            Entity,
            &T,
            &Node,
            &ComputedNode,
            &InheritedVisibility,
            Option<&InteractionDisabled>,
        )>()
        .iter(world)
        .find(|(_, value, node, computed, visible, disabled)| {
            matches(value)
                && node.display != Display::None
                && !computed.is_empty()
                && visible.get()
                && disabled.is_none()
        })
        .map(|(entity, ..)| entity)
}

fn click(world: &mut World, run: &mut TreeRun, window: Entity, entity: Option<Entity>) -> bool {
    let entity = run.click.map(|(entity, _)| entity).or(entity);
    input::click_window_entity(world, &mut run.click, window, entity)
}

pub(super) fn click_row(world: &mut World, click: &mut Option<(Entity, bool)>, window: Entity, row: Row) -> bool {
    let Some(rect) = ui_rect(world, row.text) else {
        return false;
    };
    let Some(view) = tree_view(world).and_then(|entity| ui_rect(world, entity)) else {
        return false;
    };
    let point = Vec2::new((rect.min.x + 12.).min(view.max.x - 8.), rect.center().y);
    input::move_cursor(world, window, point.as_dvec2());
    match *click {
        None => *click = Some((row.entity, false)),
        Some((_, false))
            if world.get::<UiInteraction>(row.entity) == Some(&UiInteraction::Hovered) =>
        {
            input::window_event(
                world,
                MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Pressed,
                },
            );
            *click = Some((row.entity, true));
        }
        Some((_, true))
            if world.get::<UiInteraction>(row.entity) == Some(&UiInteraction::Pressed) =>
        {
            input::window_event(
                world,
                MouseButtonInput {
                    window,
                    button: MouseButton::Left,
                    state: ButtonState::Released,
                },
            );
            *click = None;
            return true;
        }
        _ => {}
    }
    false
}

pub(super) fn tree_view(world: &mut World) -> Option<Entity> {
    world
        .query_filtered::<Entity, With<SceneEditorGltfBrowserList>>()
        .single(world)
        .ok()
}

fn capture(world: &mut World, run: &mut TreeRun, name: &'static str) -> Result<bool, String> {
    if let Some(receiver) = &mut run.capture {
        return match receiver
            .get_mut()
            .map_err(|error| error.to_string())?
            .try_recv()
        {
            Ok(result) => {
                run.capture = None;
                result.map(|()| true)
            }
            Err(mpsc::TryRecvError::Empty) => Ok(false),
            Err(mpsc::TryRecvError::Disconnected) => Err("GPU 截图没有保存回执".into()),
        };
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    run.capture = Some(Mutex::new(receiver));
    let path = run.root.join(name);
    world
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            let (image, path, sender) = (event.image.clone(), path.clone(), sender.clone());
            IoTaskPool::get()
                .spawn(async move {
                    let result = image
                        .try_into_dynamic()
                        .map_err(|error| error.to_string())
                        .and_then(|image| image.save(path).map_err(|error| error.to_string()));
                    let _ = sender.send(result);
                })
                .detach();
        });
    Ok(false)
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<TreeRun>| {
        let result = if run.started.elapsed() > Duration::from_secs(240)
            || run.stage_started.elapsed() > Duration::from_secs(40)
        {
            Err(format!("GLB 树等待 {:?} 超时", run.stage))
        } else {
            advance(world, &mut run)
        };
        match result {
            Ok(Some(report)) => {
                if write_report(&run.root.join("gltf-tree.json"), &report).is_ok() {
                    world.write_message(AppExit::Success);
                } else {
                    world.write_message(AppExit::error());
                }
            }
            Err(error) => {
                eprintln!("{error}");
                let state = diagnostics(world, &run);
                let _ = write_report(
                    &run.root.join("gltf-tree-failure.json"),
                    &json!({"stage":format!("{:?}",run.stage),"error":error,"state":state}),
                );
                world.write_message(AppExit::error());
            }
            Ok(None) => {}
        }
    });
}

/// 超时保留真实生产状态，区分按钮未触发、后台失败和目标切换。
fn diagnostics(world: &mut World, run: &TreeRun) -> Value {
    let weights = world.resource::<WeightEditor>();
    let weight_state = json!({
        "session": weights.session.as_ref().map(|session| &session.key.path),
        "opening": weights.opening.as_ref().map(|(key, ..)| &key.path),
        "working": weights.work.is_some(),
        "notice": weights.notice.as_str(),
    });
    let preview = world.resource::<AssetPreviewState>();
    let preview_state = json!({
        "selected_path": preview.selected_path.as_deref(),
        "content": format!("{:?}", preview.content),
        "status": preview.status.as_str(),
        "render_visible": preview.render_visible,
    });
    let editor = world.resource::<SceneEditorState>();
    let editor_state =
        json!({"open":editor.open,"selected_asset":editor.selected_asset.as_deref()});
    let sidebar = world.resource::<SceneEditorSidebarState>();
    let sidebar_state = json!({"navigator":format!("{:?}",sidebar.navigator),"right":format!("{:?}",sidebar.right)});
    let workspace = world.resource::<AssetPreviewWorkspace>();
    let active = workspace.expanded.as_ref().map(|tab| tab.path.clone());
    let buttons = world
        .query::<(
            Entity,
            &Action,
            &Node,
            &ComputedNode,
            &InheritedVisibility,
            Option<&InteractionDisabled>,
            Option<&UiInteraction>,
        )>()
        .iter(world)
        .filter(|(_, action, ..)| **action == Action::Open)
        .map(
            |(entity, _, node, computed, visible, disabled, interaction)| {
                json!({
                    "entity":format!("{entity:?}"),"display":format!("{:?}",node.display),
                    "size":[computed.size().x,computed.size().y],"visible":visible.get(),
                    "disabled":disabled.is_some(),"interaction":format!("{interaction:?}")
                })
            },
        )
        .collect::<Vec<_>>();
    json!({"weights":weight_state,"preview":preview_state,"editor":editor_state,
        "sidebar":sidebar_state,"active_tab":active,"open_buttons":buttons,
        "pending_click":format!("{:?}",run.click),"open_click_observed":run.open_click_observed,
        "open_work_observed":run.open_work_observed})
}

fn write_report(path: &Path, report: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(report).map_err(|error| error.to_string())?;
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .and_then(|mut file| file.write_all(&bytes))
        .map_err(|error| error.to_string())
}

fn advance(world: &mut World, run: &mut TreeRun) -> Result<Option<Value>, String> {
    let Some(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .iter(world)
        .next()
    else {
        return Ok(None);
    };
    let stage = run.stage;
    let next = match stage {
        Stage::Locate if world.resource::<SceneEditorState>().open => {
            world.resource_scope(|world, mut catalog: Mut<EditorAssetCatalog>| {
                world.resource_scope(|world, mut editor: Mut<SceneEditorState>| {
                    request_asset_reveal(
                        &mut catalog,
                        &mut editor,
                        &mut world.resource_mut::<SceneEditorSidebarState>(),
                        MODEL,
                    )
                })
            })?;
            Stage::Open
        }
        Stage::Open
            if world
                .resource::<SceneEditorState>()
                .selected_asset
                .as_deref()
                == Some(MODEL) =>
        {
            world.write_message(OpenAssetPreview { path: MODEL.into() });
            Stage::Enter
        }
        Stage::Enter => {
            let entity = visible(world, |action: &Action| *action == Action::Open);
            if click(world, run, window, entity) {
                Stage::Tree
            } else {
                stage
            }
        }
        Stage::Tree => {
            run.open_click_observed |= world
                .query::<(&Action, &EditorButtonClick)>()
                .iter(world)
                .any(|(action, click)| *action == Action::Open && click.is_clicked());
            run.open_work_observed |= world.resource::<WeightEditor>().work.is_some();
            let ready = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .is_some_and(|session| session.key.path == MODEL);
            if !ready {
                stage
            } else if world
                .resource::<SceneEditorSidebarState>()
                .scene_tree_visible()
            {
                Stage::Layout
            } else {
                let entity = visible(world, |tab: &SceneEditorSidebarTabButton| {
                    tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                });
                if click(world, run, window, entity) {
                    Stage::Layout
                } else {
                    stage
                }
            }
        }
        Stage::Layout => {
            let (Some(root), Some(child), Some(grandchild)) = (
                row(world, "TreeFixture"),
                row(world, "TreeRoot"),
                row(world, "TreeChild"),
            ) else {
                return Ok(None);
            };
            let scale = world
                .get::<ComputedNode>(root.icon)
                .unwrap()
                .inverse_scale_factor();
            let x = |entity| {
                world
                    .get::<UiGlobalTransform>(entity)
                    .unwrap()
                    .affine()
                    .translation
                    .x
                    * scale
            };
            let deltas = [
                x(child.icon) - x(root.icon),
                x(grandchild.icon) - x(child.icon),
            ];
            if deltas.iter().any(|delta| (*delta - 14.).abs() > 1.) {
                return Err(format!("真实树行缩进不符合 14 像素：{deltas:?}"));
            }
            run.indentation = deltas;
            Stage::CloseRoot
        }
        Stage::CloseRoot => {
            let entity = row(world, "TreeFixture").map(|row| row.branch);
            if click(world, run, window, entity) {
                Stage::RootClosed
            } else {
                stage
            }
        }
        Stage::RootClosed
            if row(world, "TreeFixture").is_some() && row(world, "TreeRoot").is_none() =>
        {
            Stage::CaptureClosed
        }
        Stage::CaptureClosed if capture(world, run, IMAGES[0])? => Stage::OpenRoot,
        Stage::OpenRoot => {
            let entity = row(world, "TreeFixture").map(|row| row.branch);
            if click(world, run, window, entity) {
                Stage::RootOpened
            } else {
                stage
            }
        }
        Stage::RootOpened
            if row(world, "TreeRoot").is_some() && row(world, "TreeChild").is_some() =>
        {
            Stage::CloseChild
        }
        Stage::CloseChild => {
            let entity = row(world, "TreeRoot").map(|row| row.branch);
            if click(world, run, window, entity) {
                Stage::ChildClosed
            } else {
                stage
            }
        }
        Stage::ChildClosed
            if row(world, "TreeRoot").is_some() && row(world, "TreeChild").is_none() =>
        {
            Stage::CaptureChild
        }
        Stage::CaptureChild if capture(world, run, IMAGES[1])? => Stage::OpenChild,
        Stage::OpenChild => {
            let entity = row(world, "TreeRoot").map(|row| row.branch);
            if click(world, run, window, entity) {
                Stage::ChildOpened
            } else {
                stage
            }
        }
        Stage::ChildOpened if row(world, "TreeChild").is_some() => Stage::CaptureExpanded,
        Stage::CaptureExpanded if capture(world, run, IMAGES[2])? => {
            let view = tree_view(world).ok_or("缺少 GLB 树滚动区")?;
            run.initial_scroll = world.get::<ScrollPosition>(view).ok_or("缺少滚动状态")?.y;
            Stage::Scroll
        }
        Stage::Scroll => {
            let view = tree_view(world).ok_or("缺少 GLB 树滚动区")?;
            run.final_scroll = world.get::<ScrollPosition>(view).ok_or("缺少滚动状态")?.y;
            let target_visible = row(world, "TreeFarJoint")
                .and_then(|target| ui_rect(world, target.text))
                .zip(ui_rect(world, view))
                .is_some_and(|(target, viewport)| {
                    target.center().y > viewport.min.y && target.center().y < viewport.max.y
                });
            if target_visible && run.final_scroll > run.initial_scroll + 1. {
                Stage::Pick
            } else {
                if run.wheel_time.elapsed() > Duration::from_millis(120) {
                    let rect = ui_rect(world, view).ok_or("缺少滚动区坐标")?;
                    input::move_cursor(
                        world,
                        window,
                        Vec2::new(rect.center().x, rect.max.y - 12.).as_dvec2(),
                    );
                    input::window_event(
                        world,
                        MouseWheel {
                            unit: MouseScrollUnit::Pixel,
                            x: 0.,
                            y: -160.,
                            window,
                            phase: TouchPhase::Moved,
                        },
                    );
                    run.wheel_time = Instant::now();
                }
                stage
            }
        }
        Stage::Pick => {
            let Some(target) = row(world, "TreeFarJoint") else {
                return Ok(None);
            };
            if click_row(world, &mut run.click, window, target) {
                Stage::Selected
            } else {
                stage
            }
        }
        Stage::Selected => {
            let session = world
                .resource::<WeightEditor>()
                .session
                .as_ref()
                .ok_or("权重会话已关闭")?;
            let joint = &session.doc.surface(session.surface).skin.joints[session.joint as usize];
            if joint.name == "TreeFarJoint" && !session.dirty() {
                run.chosen = Some((session.joint as usize, joint.node));
                let view = tree_view(world)
                    .and_then(|entity| ui_rect(world, entity))
                    .ok_or("缺少滚动区坐标")?;
                input::move_cursor(
                    world,
                    window,
                    Vec2::new(view.max.x + 30., view.center().y).as_dvec2(),
                );
                Stage::CaptureSelected
            } else {
                stage
            }
        }
        Stage::CaptureSelected => {
            let Some(target) = row(world, "TreeFarJoint") else {
                return Ok(None);
            };
            let selected = world
                .get::<BackgroundColor>(target.entity)
                .is_some_and(|color| color.0 == crate::ui::theme::SELECT_BG);
            if selected && capture(world, run, IMAGES[3])? {
                Stage::Finish
            } else {
                stage
            }
        }
        Stage::Finish => {
            let digest = hash_input(&run.assets, MODEL)?;
            if digest != run.digest {
                return Err("自建 GLB 的原始字节发生变化".into());
            }
            let images = IMAGES
                .into_iter()
                .map(|name| {
                    let bytes = fs::read(run.root.join(name)).map_err(|error| error.to_string())?;
                    let digest: String = Sha256::digest(bytes)
                        .iter()
                        .map(|byte| format!("{byte:02x}"))
                        .collect();
                    Ok(json!({"file":name,"sha256":digest}))
                })
                .collect::<Result<Vec<_>, String>>()?;
            return Ok(Some(
                json!({"passed":true,"os_input_verified":false,"fixture":MODEL,"sha256":digest,
                "joint_count":JOINTS,"root_collapsed_and_expanded":true,"child_collapsed_and_expanded":true,
                "indentation_px":run.indentation,"scroll_before":run.initial_scroll,"scroll_after":run.final_scroll,
                "selected_joint":run.chosen,"screenshots":images}),
            ));
        }
        _ => stage,
    };
    if stage != next {
        run.stage = next;
        run.stage_started = Instant::now();
    }
    Ok(None)
}

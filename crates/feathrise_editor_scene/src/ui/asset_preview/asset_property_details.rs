//! 中央标签固定期间的独立文件属性；在后台读取所选文件的摘要。

use super::super::{AssetPreviewState, DocumentState};
use crate::ui::gltf_browser::content as data;
use crate::{
    SceneEditorSystemSet,
    resources::{EditorAssetCatalog, SceneEditorLayoutState, SceneEditorState},
    ui::{
        asset_shortcuts::AssetVisited,
        scene::FONT_PATH,
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        theme as colors,
    },
};
use bevy::{
    asset::AssetId,
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready},
    text::FontSourceTemplate,
    world_serialization::WorldAsset,
};
use feathrise_editor_ui::{localization::EditorLocale, metrics};
use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{Arc, atomic::{AtomicBool, Ordering}},
};

const IMAGE_HEADER_LIMIT: u64 = 512 * 1024;

#[derive(Component, Clone, Default)]
struct DetailText;

#[derive(Clone, PartialEq, Eq)]
struct FileKey {
    root: PathBuf,
    path: String,
    project: Option<u64>,
    refresh: (u64, u64, u64),
    model: Option<u64>,
    source: Option<(AssetId<WorldAsset>, u64)>,
    cinematic: u64,
}

type Identity<'a> = (&'a Path, &'a str, Option<u64>, (u64, u64, u64), Option<u64>, Option<(AssetId<WorldAsset>, u64)>, u64);

impl FileKey {
    fn identity(&self) -> Identity<'_> {
        (&self.root, &self.path, self.project, self.refresh, self.model, self.source, self.cinematic)
    }
}

enum FormatDetails {
    Model(Box<data::ModelStatistics>),
    Image(u32, u32),
    Cinematic { name: String, id: String, duration: f32, counts: [usize; 5] },
}

enum Header {
    Model(Arc<Vec<u8>>),
    Image(Vec<u8>, image::ImageFormat),
    Ktx2(Vec<u8>),
    Cinematic(Vec<u8>),
    None,
}

struct Details {
    size: u64,
    format: Result<Option<FormatDetails>, String>,
}

type Outcome = Result<Details, String>;

struct Work {
    key: FileKey,
    cancel: Arc<AtomicBool>,
    task: Task<Outcome>,
}

#[derive(Resource, Default)]
struct State {
    visible: bool,
    compact: bool,
    selected: Option<FileKey>,
    completed: Option<Outcome>,
    work: Option<Work>,
    revision: u64,
}

pub(in crate::ui::asset_preview) fn install(app: &mut App) {
    app.init_resource::<State>()
        .add_systems(Update, update
            .after(feathrise_editor_scene_model::preview::PreviewStage::Poll)
            .in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, present.in_set(SceneEditorSystemSet::Presentation));
}

pub(super) fn panel() -> impl Scene {
    bsn! {
        DetailText Text("") TextLayout { linebreak: LineBreak::AnyCharacter }
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(metrics::FONT_CONTROL) }
        TextColor(colors::TEXT_VALUE)
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0 }
    }
}

fn update(
    mut state: ResMut<State>,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    layout: Option<Res<SceneEditorLayoutState>>,
    documents: Res<DocumentState>,
    tree: Option<Res<feathrise_editor_animation_model::request::GlbTreeSelection>>,
    preview: Res<AssetPreviewState>,
    media: Option<Res<super::super::AssetPreviewWorkspace>>,
    catalog: Res<EditorAssetCatalog>,
    hosted: Option<Res<crate::workbench::WorkbenchModel>>,
    browser: Option<Res<crate::ui::gltf_browser::EditorGltfBrowserState>>,
    mut visits: Option<MessageReader<AssetVisited>>,
    mut visit: Local<u64>,
) {
    let root = documents.asset_root();
    // 固定栏、定位和浮窗共用明确的浏览消息。浮窗可独立刷新，重选同路径也要重新打开文件。
    if let Some(visits) = visits.as_mut() {
        for event in visits.read() {
            if !event.is_directory && Some(event.path.as_str()) == editor.selected_asset.as_deref() {
                *visit = visit.wrapping_add(1);
            }
        }
    }
    let wanted = editor.selected_asset.as_deref().filter(|path| {
        editor.open && !editor.close_requested && editor.pending_scene_transition.is_none()
            && !root.as_os_str().is_empty()
            && tree.as_ref().is_none_or(|tree| tree.properties_for(root, path).is_none())
    }).map(|path| {
        let model = if preview.selected_path.as_deref() == Some(path) && preview.external_preview.is_none() {
            preview.model.as_ref().map(|model| model.generation)
        } else {
            None
        };
        // 场景树有自己的目录监听。文件栏未打开时，保存后的演出属性也能刷新。
        let cinematic = browser.as_deref().filter(|_| feathrise_cinematic::is_cinematic_path(Path::new(path)))
            .map_or(0, crate::ui::gltf_browser::EditorGltfBrowserState::cinematic_files_revision);
        let source = browser.as_ref().and_then(|browser| browser.ready_source_revision(path));
        // 隐藏且有筛选的目录可能不启动扫描。请求与采用分别使旧结果失效，读文件无需等目录追平。
        let refresh = (catalog.requested_revision, catalog.applied_revision, *visit);
        (root, path, hosted.as_ref().map(|host| host.context), refresh, model, source, cinematic)
    });
    state.visible = wanted.is_some() && sidebar.right == EditorRightSidebarTab::Assets
        && layout.is_none_or(|layout| layout.inspector_shown());
    state.compact = media.as_ref().is_some_and(|media|
        super::standalone_model_tab(media, editor.selected_asset.as_deref()).is_some());
    advance(&mut state, wanted, || {
        let (_, path, ..) = wanted?;
        browser.as_ref()?.file_index(path)?.ok()?.disk_summary.clone()
    });
}

fn advance(state: &mut State, wanted: Option<Identity<'_>>, cached: impl FnOnce() -> Option<Arc<data::DiskSummary>>) {
    if state.selected.as_ref().map(FileKey::identity) != wanted {
        state.selected = wanted.map(|(root, path, project, refresh, model, source, cinematic)| FileKey {
            root: root.to_owned(), path: path.to_owned(), project, refresh, model, source, cinematic,
        });
        state.completed = None;
        state.revision = state.revision.wrapping_add(1);
    }
    if let Some(work) = &mut state.work {
        if !state.visible || Some(work.key.identity()) != wanted {
            work.cancel.store(true, Ordering::Release);
        }
        let Some(outcome) = check_ready(&mut work.task) else { return };
        let work = state.work.take().unwrap();
        if !work.cancel.load(Ordering::Acquire) && Some(&work.key) == state.selected.as_ref() {
            state.completed = Some(outcome);
            state.revision = state.revision.wrapping_add(1);
        }
    }
    if state.visible && state.completed.is_none() && let Some(key) = state.selected.clone() {
        let input = key.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let cached = cached();
        // 仅一个在途槽。切文件先换身份，待旧读取结束才派发当前选择，迟到值不能串入右栏。
        let task = IoTaskPool::get().spawn(async move {
            let (before, header) = read_header(&input, &worker_cancel)?;
            let size = before.len();
            let frozen = if let Ok(Header::Model(bytes)) = &header { Some(bytes.clone()) } else { None };
            let parse_cancel = worker_cancel.clone();
            let format = match header {
                Ok(Header::None) => Ok(None),
                Ok(header) => AsyncComputeTaskPool::get().spawn(async move {
                    parse_header(header, cached.as_deref(), &parse_cancel).map(Some)
                }).await,
                Err(error) => Err(error),
            };
            if worker_cancel.load(Ordering::Acquire) { return Err("文件属性读取已取消".into()); }
            if let Some(json) = frozen { verify_model(&input, &before, &json, &worker_cancel)?; }
            Ok(Details { size, format })
        });
        state.work = Some(Work { key, cancel, task });
    }
}

fn read_header(key: &FileKey, cancel: &AtomicBool) -> Result<(std::fs::Metadata, Result<Header, String>), String> {
    if cancel.load(Ordering::Acquire) { return Err("文件属性读取已取消".into()); }
    let mut file = data::open_asset(&key.root, &key.path)?;
    let before = file.metadata().map_err(|error| error.to_string())?;
    let extension = Path::new(&key.path).extension().and_then(|extension| extension.to_str())
        .unwrap_or_default().to_ascii_lowercase();
    let mut read = |limit, convert: fn(Vec<u8>) -> Header| -> Result<Header, String> {
        let mut bytes = Vec::new();
        (&mut file).take(limit).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
        Ok(convert(bytes))
    };
    // 属性以磁盘版本为准。纯动作、资源库、已预览模型都用同一份 JSON，跳过 BIN 和外部文件。
    let header = if feathrise_cinematic::is_cinematic_path(Path::new(&key.path)) {
        let limit = feathrise_editor_documents_model::constants::MAX_FILE_BYTES as u64;
        if before.len() > limit { Err("演出文件超出编辑器文档大小上限".into()) }
        else { read(limit, Header::Cinematic) }
    } else {
        match extension.as_str() {
            "glb" | "gltf" => data::read_json_file(&mut file, cancel).map(|bytes| Header::Model(Arc::new(bytes))),
            "png" => read(IMAGE_HEADER_LIMIT, |bytes| Header::Image(bytes, image::ImageFormat::Png)),
            "jpg" | "jpeg" => read(IMAGE_HEADER_LIMIT, |bytes| Header::Image(bytes, image::ImageFormat::Jpeg)),
            "ktx2" => read(80, Header::Ktx2),
            _ => Ok(Header::None),
        }
    };
    let after = file.metadata().map_err(|error| error.to_string())?;
    check_version(&before, &after)?;
    Ok((before, header))
}

// 外部替换可能保留长度和修改时间。回到同一个 IO 槽重新打开路径，只按块比对冻结的 JSON。
fn verify_model(key: &FileKey, before: &std::fs::Metadata, json: &[u8], cancel: &AtomicBool) -> Result<(), String> {
    let mut file = data::open_asset(&key.root, &key.path)?;
    check_version(before, &file.metadata().map_err(|e| e.to_string())?)?;
    data::verify_json_file(&mut file, json, cancel)?;
    check_version(before, &file.metadata().map_err(|e| e.to_string())?)
}

fn check_version(before: &std::fs::Metadata, after: &std::fs::Metadata) -> Result<(), String> {
    if after.len() != before.len() || after.modified().ok() != before.modified().ok() {
        return Err("文件在读取期间发生变化，请刷新目录".into());
    }
    Ok(())
}

fn parse_header(header: Header, cached: Option<&data::DiskSummary>, cancel: &AtomicBool) -> Result<FormatDetails, String> {
    if cancel.load(Ordering::Acquire) { return Err("文件属性读取已取消".into()); }
    match header {
        Header::Model(bytes) => data::model_statistics(&bytes, cached, cancel)
            .map(|stats| FormatDetails::Model(Box::new(stats))),
        Header::Image(bytes, format) => image::ImageReader::with_format(Cursor::new(bytes), format)
            .into_dimensions().map(|(width, height)| FormatDetails::Image(width, height))
            .map_err(|error| error.to_string()),
        Header::Ktx2(bytes) => {
            if bytes.len() < 80 || &bytes[..12] != b"\xABKTX 20\xBB\r\n\x1A\n" {
                return Err("KTX2 文件头无效".into());
            }
            let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
            Ok(FormatDetails::Image(word(20), word(24).max(1)))
        }
        Header::Cinematic(bytes) => {
            // 与时间轴使用同一反序列化和校验，ECS 只采用属性所需的小摘要。
            let film = feathrise_cinematic::Cinematic::from_slice(&bytes)?;
            Ok(FormatDetails::Cinematic {
                name: film.name, id: film.id, duration: film.duration,
                counts: [film.camera.len(), film.scene_animations.len(), film.actors.len(), film.objects.len(), film.dialogue.len()],
            })
        }
        Header::None => unreachable!("空文件头无额外格式属性"),
    }
}

/// 保留原文件概览的字段顺序。分开列出图元定义和按网格节点展开的工作量，数字不随树开合改变。
fn model_report(s: &data::ModelStatistics, zh: bool) -> String {
    use std::fmt::Write;
    let data::ModelStatistics {
        scenes, nodes, meshes, skins, clips, channels, joints, skinned_nodes, mesh_nodes, shared_meshes,
        unused_meshes, position_vertices, definitions: d, instances: n, ..
    } = s;
    let mut text = if zh {
        format!(
            "磁盘版本 · 全文件\n场景 {scenes} · 节点 {nodes} · 网格 {meshes}\n蒙皮 {skins} · 动画 {clips} · 通道 {channels}\n\
             关节 {joints} · 蒙皮节点 {skinned_nodes}\n网格节点 {mesh_nodes} · 共享网格 {shared_meshes} · 未挂接网格 {unused_meshes}\n\
             图元定义 {} · 有索引 {} · 无索引 {}\n按定义 · 顶点 {} · 索引 {} · 三角形 ≈{} · 线段 ≈{} · 点 ≈{}\n\
             按不同 POSITION 访问器计顶点 {position_vertices}\n按节点 · 图元 {} · 顶点 {} · 索引 {}\n\
             估算 · 三角形 {} · 线段 {} · 点 {}",
            d.primitives, d.indexed, d.primitives - d.indexed, d.vertices, d.indices, d.triangles, d.lines, d.points,
            n.primitives, n.vertices, n.indices, n.triangles, n.lines, n.points,
        )
    } else {
        format!(
            "Saved file · All scenes and resources\nScenes {scenes} · Nodes {nodes} · Meshes {meshes}\nSkins {skins} · Animations {clips} · Channels {channels}\n\
             Joints {joints} · Skinned nodes {skinned_nodes}\nMesh nodes {mesh_nodes} · Shared meshes {shared_meshes} · Unattached meshes {unused_meshes}\n\
             Primitive definitions {} · Indexed {} · Non-indexed {}\nBy definition · Vertices {} · Indices {} · Triangles ≈{} · Lines ≈{} · Points ≈{}\n\
             Vertices by distinct POSITION accessor {position_vertices}\nBy node · Primitives {} · Vertices {} · Indices {}\n\
             Estimated · Triangles {} · Lines {} · Points {}",
            d.primitives, d.indexed, d.primitives - d.indexed, d.vertices, d.indices, d.triangles, d.lines, d.points,
            n.primitives, n.vertices, n.indices, n.triangles, n.lines, n.points,
        )
    };
    if let Some((mesh, triangles)) = s.largest_mesh {
        if zh { write!(text, "\n各节点合计三角形最多 · Mesh{mesh} · ≈{triangles}").unwrap(); }
        else { write!(text, "\nMost triangles across nodes · Mesh{mesh} · ≈{triangles}").unwrap(); }
    }
    let labels = if zh { ["材质", "纹理", "图像"] } else { ["Materials", "Textures", "Images"] };
    for (label, usage) in labels.into_iter().zip([&s.materials, &s.textures, &s.images]) {
        let (total, used, shared, slots) = (usage.total, usage.referenced, usage.shared, usage.references);
        if zh { write!(text, "\n{label} {total} · 引用 {slots} 次 · 涉及 {used} · 多次引用 {shared}").unwrap(); }
        else { write!(text, "\n{label} {total} · References {slots} · Used {used} · Reused {shared}").unwrap(); }
    }
    text.push_str(if zh { "\n按文件拓扑估算，含退化面。未测 GPU 耗时或显存。" }
        else { "\nTopology estimates include degenerate faces. GPU time and memory are unmeasured." });
    text
}

fn present(
    state: Res<State>,
    locale: Option<Res<EditorLocale>>,
    mut previous: Local<Option<(Entity, u64, EditorLocale, bool)>>,
    mut texts: Query<(Entity, &mut Node, &mut Text), With<DetailText>>,
) {
    let Ok((entity, mut node, mut text)) = texts.single_mut() else { return };
    let display = if state.visible { Display::Flex } else { Display::None };
    if node.display != display { node.display = display; }
    if !state.visible { return; }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let current = (entity, state.revision, locale, state.compact);
    if *previous == Some(current) { return; }
    *previous = Some(current);
    let zh = locale == EditorLocale::Chinese;
    let wanted = match state.completed.as_ref() {
        None => if zh { "正在读取文件属性…" } else { "Reading file properties…" }.to_owned(),
        Some(Err(error)) => format!("{} · {error}", if zh { "无法读取文件属性" } else { "File properties unavailable" }),
        Some(Ok(details)) => {
            let size = if state.compact && details.size >= 1024 * 1024 {
                format!("{:.2} MiB", details.size as f64 / (1024. * 1024.))
            } else if state.compact && details.size >= 1024 {
                format!("{:.2} KiB", details.size as f64 / 1024.)
            } else { format!("{} B", details.size) };
            let mut value = format!("{} · {size}", if zh { "文件大小" } else { "File size" });
            match &details.format {
                Err(error) => value.push_str(&format!("\n{} · {error}", if zh { "格式详情不可用" } else { "Format details unavailable" })),
                Ok(Some(FormatDetails::Model(stats))) => {
                    value.push('\n');
                    value.push_str(&model_report(stats, zh));
                }
                Ok(Some(FormatDetails::Image(width, height))) => value.push_str(&format!(
                    "\n{} · {width} × {height} px", if zh { "图像尺寸" } else { "Image dimensions" }
                )),
                Ok(Some(FormatDetails::Cinematic { name, id, duration, counts: [camera, animation, actors, objects, dialogue] })) => {
                    value.push_str(&if zh {
                        format!("\n演出名称 · {name}\n演出 ID · {id}\n时长 · {duration:.2} 秒\n机位 {camera} · 动画 {animation} · 角色 {actors} · 物件 {objects} · 对白 {dialogue}")
                    } else {
                        format!("\nCinematic name · {name}\nCinematic ID · {id}\nDuration · {duration:.2} s\nCamera keys {camera} · Animation {animation} · Actors {actors} · Objects {objects} · Dialogue {dialogue}")
                    });
                }
                Ok(None) => {}
            }
            value
        }
    };
    if text.as_str() != wanted { text.0 = wanted; }
}

#[cfg(feature = "validation")]
pub(crate) fn validation_text(world: &mut World) -> Option<String> {
    let (node, text) = world.query_filtered::<(&Node, &Text), With<DetailText>>().single(world).ok()?;
    (node.display == Display::Flex).then(|| text.0.clone())
}

#[cfg(test)]
#[path = "asset_property_details_tests.rs"]
mod tests;

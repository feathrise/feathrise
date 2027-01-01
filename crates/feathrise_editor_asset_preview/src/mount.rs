//! 来源适配只交出路径和可选宿主，挂载、分代、失败诊断都沿用同一预览会话。
use bevy::{gltf::Gltf,prelude::*};
use feathrise_editor_animation_model::media::*;

/// 预览库还接受 Bevy 内嵌源。文件名中的井号属于文件，不要把它解释成子资源选择。
pub(super) fn preview_file(path: String) -> bevy::asset::AssetPath<'static> {
    if let Some(relative) = path.strip_prefix("embedded://") {
        return bevy::asset::AssetPath::from_path_buf(relative.into()).with_source("embedded");
    }
    feathrise_scene_content::gltf_source::asset_file_request(path)
}

fn begin_model(state: &mut AssetPreviewState, root: Entity, gltf: Handle<Gltf>) {
    let generation = state.allocate_model_generation();
    state.content = AssetPreviewContent::Model {
        handle: Handle::default(), root, phase: AssetPreviewPhase::Loading,
    };
    state.model = Some(AssetPreviewModelSession::new(generation, gltf));
}

pub(super) fn start(commands: &mut Commands, asset_server: &AssetServer, state: &mut AssetPreviewState,
    assembly: Option<Entity>, external_root: Option<Entity>) {
    state.content = AssetPreviewContent::None;
    state.texture_preview = None;
    state.display_image = None;
    state.status.clear();
    if let Some(root) = assembly {
        begin_model(state, root, Handle::default());
        state.status = "正在组装当前档的模型部件与材质".into();
    } else if let Some(root) = state.embedded_root.or(external_root.filter(|_| state.external_constructed)) {
        commands.entity(root).try_insert((AssetPreviewModelRoot, SceneEditorOwnedEntity));
        begin_model(state, root, Handle::default());
        if state.embedded_root.is_some() {
            state.begin_external_bounds_scan(root);
            state.status = "正在准备样块取景".into();
        } else {
            state.status = "正在本地准备完整作者模型、附件与动画".into();
        }
    } else if let Some(path) = state.selected_path.clone() {
        if state.embedded_primitive.is_some() {
            begin_model(state, Entity::PLACEHOLDER, asset_server.load(preview_file(path)));
            state.status = "正在加载所选档位的 GLTF 图元".into();
            return;
        }
        match preview_file_kind(&path) {
            AssetPreviewFileKind::Image => {
                state.texture_preview = Some(asset_server.load(preview_file(path.clone()))); // 画面和元数据始终来自同一私有安全发布。
                state.content = AssetPreviewContent::Image {
                    handle: Handle::default(), // 不再额外请求原Image；采用后记录同一安全label供原会话使用。
                    phase: AssetPreviewPhase::Loading,
                };
                state.status = format!("正在异步加载图片 assets/{path}");
            }
            AssetPreviewFileKind::Model => {
                let gltf: Handle<Gltf> = asset_server.load(preview_file(path.clone())); // 根元数据只异步加载一次并保活全部子资产。
                let root = if let Some(root) = external_root {
                    root // 应用只提交已冻结完整来源的展示根，生命周期、扫描与唯一RTT仍由本预览接管。
                } else {
                    super::model::spawn_scene0(commands, &path, None)
                };
                begin_model(state, root, gltf);
                state.status = format!("正在异步加载模型Scene0 assets/{path}");
            }
            AssetPreviewFileKind::Audio => {
                state.content = AssetPreviewContent::Audio { phase: AssetPreviewPhase::Loading };
                state.status = format!("正在异步加载音频 assets/{path}"); // 只发布来源；试听模块按同一身份准备完整音频。
            }
            AssetPreviewFileKind::Data => {
                state.content = AssetPreviewContent::Data;
                state.status =
                    "作者数据文件不提供图形画面；当前只显示所选路径与格式".to_owned();
            }
            AssetPreviewFileKind::Document => {
                state.content = AssetPreviewContent::Document; // 独立后台IO读文档，不要求AssetServer注册文本加载器。
                state.status.clear(); // 文档自己的工具栏回显读取、草稿和保存状态。
            }
            AssetPreviewFileKind::Unsupported => {
                state.content = AssetPreviewContent::Unsupported;
                state.status = "当前文件格式没有可视预览器".to_owned();
            }
        }
    }
}

//! 异步图片依赖、GLTF 与骨架预览统一采用。
use bevy::asset::{DependencyLoadState, LoadState, RecursiveDependencyLoadState}; // Scene0完整依赖失败诊断。
use bevy::gltf::Gltf;
use bevy::prelude::*; // ECS、UI、相机、灯光与资产类型。
use bevy::world_serialization::{WorldAsset, WorldAssetRoot}; // Scene0按需生成。
use feathrise_editor_animation_model::{data::ContentKind, host::AnimationHost, media::*};
use feathrise_editor_ui::image_preview::sample_compatible;
/// Scene0本体或任一依赖失败时返回作者可读的确定原因。
fn scene_load_failure(asset_server: &AssetServer, handle: &Handle<WorldAsset>) -> Option<String> {
    let (direct, dependencies, recursive) = asset_server.get_load_states(handle.id())?;
    match direct {
        LoadState::Failed(error) => Some(format!("Scene0加载失败：{error}")),
        _ if matches!(dependencies, DependencyLoadState::Failed(_)) => {
            Some("Scene0直接依赖加载失败，请检查模型引用的纹理或缓冲文件".to_owned())
        }
        _ if matches!(recursive, RecursiveDependencyLoadState::Failed(_)) => {
            Some("Scene0递归依赖加载失败，请检查模型引用链".to_owned())
        }
        _ => None,
    }
}

/// 纯动作可以没有Scene0，但根文件或依赖失败仍须报告，不能被旧缓存元数据掩盖。
fn gltf_source_load_failure(asset_server: &AssetServer, handle: &Handle<Gltf>) -> Option<String> {
    let (direct, dependencies, recursive) = asset_server.get_load_states(handle.id())?;
    match direct {
        LoadState::Failed(error) => Some(format!("GLTF源文件加载失败：{error}")),
        _ if matches!(dependencies, DependencyLoadState::Failed(_)) => {
            Some("GLTF源文件直接依赖加载失败，请检查纹理或缓冲文件".to_owned())
        }
        _ if matches!(recursive, RecursiveDependencyLoadState::Failed(_)) => {
            Some("GLTF源文件递归依赖加载失败，请检查资源引用链".to_owned())
        }
        _ => None,
    }
}

/// 每帧只轮询当前一个图片或Scene0句柄；加载失败不阻塞，文件热更后仍可恢复。
pub fn poll_asset_preview_loading(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    scene_roots: Query<&WorldAssetRoot>,
    images: Res<Assets<Image>>,
    retry: Option<Res<feathrise_editor_thumbnails_model::RetryPreview>>,
    previews: Option<Res<Assets<CompatiblePreviewTexture>>>,
    animation: Option<Res<feathrise_editor_animation_model::resources::AnimationEditorState>>,
    host: Option<Res<AnimationHost>>,
    skeleton: Option<Res<feathrise_editor_animation_model::preview::PreviewRuntime>>,
    gltfs: Option<Res<Assets<Gltf>>>,
    mut state: ResMut<AssetPreviewState>,
    mut model_roots: Query<&mut Visibility, With<AssetPreviewModelRoot>>,
) {
    enum PollResult {
        Waiting(String),
        Ready(String),
        Failed(String),
    }

    let previewing_scene = !state.is_embedded() && state.model.as_ref().is_some_and(|model| {
        model.target == AssetPreviewModelTarget::Scene0 // 单体模式由独立子资产状态机诊断，不拿Scene句柄覆盖它。
    });
    // 合法纯动画可没有 Scene0 或 Mesh。只有源文档成功、GLTF根真实就绪、完整骨架已经发布时，
    // 才让骨架接管这一种预览；带网格的依赖损坏仍沿原失败诊断，不能被动画草稿遮掩。
    let animation_only_ready = animation.as_ref().zip(skeleton.as_ref()).is_some_and(|(animation, skeleton)| {
        skeleton.document_ready(animation, &state)
            && state.model.as_ref().filter(|model| asset_server.is_loaded_with_dependencies(model.catalog.gltf.id()))
                .and_then(|model| gltfs.as_ref().and_then(|gltfs| gltfs.get(&model.catalog.gltf)))
                .is_some_and(|gltf| gltf.scenes.is_empty() || gltf.meshes.is_empty())
    });
    // 初载只请求 GLTF 根。实际目录和依赖完整后才挂入 Scene0，来源无此场景时仍允许纯动画接管。
    let mut scene_error = None;
    if !state.is_embedded() && !state.external_constructed && !animation_only_ready
        && let AssetPreviewContent::Model { handle, root, phase: AssetPreviewPhase::Loading | AssetPreviewPhase::Failed } = &state.content
        && *handle == Handle::default()
        && let Some((model, gltfs)) = state.model.as_ref().zip(gltfs.as_deref())
        && model.catalog.gltf != Handle::default() {
        // 纯资源库没有 Scene0。材质看已加载的根，独立纹理看同文件的作者快照。
        if previewing_scene && asset_server.is_loaded_with_dependencies(model.catalog.gltf.id())
            && let Some(gltf) = gltfs.get(&model.catalog.gltf)
            && gltf.scenes.is_empty() && gltf.meshes.is_empty() && gltf.animations.is_empty()
            && let Some(hint) = if !gltf.materials.is_empty() {
                Some("材质库没有三维场景，可单击材质预览或拖到图元槽")
            } else {
                animation.as_deref().and_then(|editor| editor.current()).filter(|session| {
                    !session.source_changed && state.selected_path.as_deref().zip(host.as_deref())
                        .is_some_and(|(path, host)| host.asset_root().join(path) == session.document.source_path())
                        && session.document.content_count(ContentKind::Texture) > 0
                }).map(|_| "纹理库没有三维场景，可从左树拖出纹理")
            }
        {
            if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
                *phase = AssetPreviewPhase::Ready;
                state.status = hint.into();
            }
            return;
        }
        match feathrise_editor_mesh_projection_model::subassets::scene0(&asset_server, gltfs, &model.catalog.gltf) {
            Ok(Some(scene)) => {
                if scene_roots.get(*root).is_err() {
                    commands.entity(*root).try_insert(WorldAssetRoot(scene.clone()));
                }
                if let AssetPreviewContent::Model { handle, .. } = &mut state.content { *handle = scene; }
            }
            Ok(None) => {}
            Err(error) => scene_error = Some(error),
        }
    }
    // Ready仍须复验；主图只采用私有label，原图热更不会把整数纹理直接塞进UI绑定。
    let image_source = match &state.content {
        AssetPreviewContent::Image { handle, phase } => Some((handle.clone(), *phase)),
        _ => None,
    };
    let result = if let Some((_source, _phase)) = image_source {
        if state.texture_preview.is_none() && let Some(path) = state.selected_path.clone() {
            state.texture_preview = Some(asset_server.load(super::mount::preview_file(path)));
        }
        state.texture_preview.clone().map(|handle| match asset_server.load_state(handle.id()) {
            LoadState::Failed(error) => {
                let diagnostic = error.to_string();
                if retry.as_deref().is_some_and(|retry| (retry.0)(&asset_server, &handle, &diagnostic)) {
                    PollResult::Waiting("正在等待兼容预览后台槽".to_owned())
                } else { PollResult::Failed(format!("图片兼容预览失败：{diagnostic}")) }
            }
            LoadState::Loaded => {
                if let Some(preview) = previews.as_ref().and_then(|assets| assets.get(&handle)) {
                    if let Some(failure) = &preview.failure {
                        PollResult::Failed(format!("{} · {failure}", preview.description))
                    } else if images.get(&preview.image).is_some_and(sample_compatible) {
                        let display = Some(preview.image.clone());
                        if state.display_image != display { state.display_image = display; }
                        if let AssetPreviewContent::Image { handle, .. } = &mut state.content
                            && *handle != preview.image { *handle = preview.image.clone(); }
                        PollResult::Ready(preview.description.clone())
                    } else {
                        PollResult::Waiting("图片已解码，正在采用安全预览".to_owned())
                    }
                } else { PollResult::Waiting("图片已解码，正在采用安全预览".to_owned()) }
            }
            LoadState::NotLoaded | LoadState::Loading => PollResult::Waiting("正在后台准备图片预览".to_owned()),
        })
    } else { match &state.content {
        AssetPreviewContent::Model {
            handle,
            root,
            phase,
        } if !matches!(
            phase,
            AssetPreviewPhase::Scanning | AssetPreviewPhase::RevealPending
        ) && previewing_scene =>
        {
            if animation_only_ready {
                None // 骨架已采用；不在每帧把同一个合法纯动作重新置为Scene0失败。
            } else if let Some(error) = state.model.as_ref()
                .and_then(|model| gltf_source_load_failure(&asset_server, &model.catalog.gltf))
                .or(scene_error).or_else(|| scene_load_failure(&asset_server, handle)) {
                if let Ok(mut visibility) = model_roots.get_mut(*root) {
                    *visibility = Visibility::Hidden; // 热更失败也不留下与新文件不一致的旧画面。
                }
                Some(PollResult::Failed(error))
            } else if *phase == AssetPreviewPhase::Failed
                && state.model.as_ref().is_some_and(|model| !model.scene_ready)
            {
                // Scene0 已实例化时，空网格等扫描失败须保留，等真实热更新或显式选择后再扫描。
                Some(PollResult::Waiting(
                    "模型文件已更新，正在重新加载Scene0".to_owned(),
                ))
            } else {
                None // WorldInstanceReady是完整模型可用的唯一成功门。
            }
        }
        _ => None,
    }};

    let Some(result) = result else {
        return;
    };
    match result {
        PollResult::Waiting(status) => {
            if state.display_image.is_some() { state.display_image = None; }
            if matches!(&state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Loading, .. }) && state.status == status { return; }
            match &mut state.content {
                AssetPreviewContent::Image { phase, .. }
                | AssetPreviewContent::Model { phase, .. } => *phase = AssetPreviewPhase::Loading,
                _ => return,
            }
            state.status = status;
        }
        PollResult::Ready(status) => {
            if matches!(&state.content, AssetPreviewContent::Image { phase: AssetPreviewPhase::Ready, .. }) && state.status == status { return; }
            if let AssetPreviewContent::Image { phase, .. } = &mut state.content {
                *phase = AssetPreviewPhase::Ready;
                state.status = status;
            }
        }
        PollResult::Failed(status) => {
            if state.display_image.is_some() { state.display_image = None; }
            let already_reported = matches!(
                &state.content,
                AssetPreviewContent::Image {
                    phase: AssetPreviewPhase::Failed,
                    ..
                } | AssetPreviewContent::Model {
                    phase: AssetPreviewPhase::Failed,
                    ..
                }
            ) && state.status == status;
            if already_reported {
                return; // 持续失败也是稳定状态，不每帧唤醒整块预览UI。
            }
            match &mut state.content {
                AssetPreviewContent::Image { phase, .. }
                | AssetPreviewContent::Model { phase, .. } => *phase = AssetPreviewPhase::Failed,
                _ => return,
            }
            state.bounds_scan = None;
            state.model_bounds = None;
            state.status = status;
        }
    }
}

//! 同源与兼容角色的双容器蒙皮预览：后台核对节点，隐藏容器完整写入后才发布姿态。

pub(super) use super::resources::BindingState;
use super::{
    components::BoundModel, data::AnimationDocument,
    resources::AnimationEditorState, types::*,
};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_animation_model::{
    assembly::AnimationSystems,
    host::AnimationHost,
    media::{AssetPreviewCamera, AssetPreviewContent, AssetPreviewModelTarget, AssetPreviewPhase, AssetPreviewState, SceneEditorOwnedEntity},
};
use bevy::{
    camera::visibility::{NoFrustumCulling, RenderLayers},
    gltf::GltfAssetLabel,
    mesh::skinning::SkinnedMesh,
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool, futures::check_ready},
    world_serialization::{WorldAsset, WorldAssetRoot, WorldInstanceReady},
};
use feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
#[cfg(test)]
use std::path::PathBuf;

pub(super) fn install(app: &mut App) {
    // 动画宿主可独立启动；与场景插件并存时仍只安装同一个加载器。
    install_gltf_source_identity(app);
    app.init_resource::<BindingState>()
        .add_observer(ready)
        .add_systems(
            Update,
            drive
                .in_set(AnimationSystems::Preview)
                .before(super::preview::drive)
                .in_set(SceneEditorSystemSet::Tasks),
        );
}

fn embedded_mapping(source: &AnimationDocument, trial: Option<&crate::data::Clip>) -> Result<SkeletonMapping, String> {
    let embedded_nodes: HashSet<_> = source.scene_node_indices().into_iter().collect();
    if !trial.into_iter().chain(&source.clips).flat_map(|clip| &clip.channels)
        .any(|channel| embedded_nodes.contains(&channel.node))
    {
        return Err("当前 Scene0 没有可由内嵌动作驱动的节点".into());
    }
    Ok(SkeletonMapping { names: HashMap::new(), retarget: None, embedded_nodes })
}

/// 目标由实际完整画布提供，不得只按路径重读磁盘来绑定未保存草稿。
fn displayed_binding_target(preview: &AssetPreviewState, model: &str,
    document: &Arc<AnimationDocument>) -> Option<BindingTarget> {
    if preview.selected_path.as_deref() != Some(model) { return None; }
    let shown = preview.displayed_model_document(document)?;
    Some(BindingTarget { root: shown.root, generation: shown.generation, scene: shown.scene.clone(),
        document: Arc::downgrade(&shown.document) })
}

/// 完整根仍在准备时也保留播放意图，使播放头等待真实画面。
pub(super) fn embedded_candidate<'p>(
    editor: &AnimationEditorState, preview: &'p AssetPreviewState, asset_root: &Path,
) -> Option<(&'p str, u64)> {
    let session = editor.current()?;
    if (session.document.clips.is_empty() && editor.mix_preview().is_none()) || editor.preview_model_path().is_some()
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    {
        return None;
    }
    let model = preview.model.as_ref().filter(|model| {
        model.target == AssetPreviewModelTarget::Scene0 && model.scene_mesh_count > 0
    })?;
    let relative_source = editor.source()?.strip_prefix(asset_root).ok()?;
    let path = preview.selected_path.as_deref().filter(|path| relative_source == Path::new(path))?;
    Some((path, model.generation))
}

pub(super) fn embedded_target<'p>(
    editor: &AnimationEditorState, preview: &'p AssetPreviewState, asset_root: &Path,
) -> Option<(&'p str, u64)> {
    let target = embedded_candidate(editor, preview, asset_root)?;
    let session = editor.current().filter(|session| !session.source_changed)?;
    // 部分网格交接不能把旧 Scene0 当作新文档的动画容器。
    preview.displayed_model_document(&session.document)?;
    Some(target)
}

fn compatible(
    source: &AnimationDocument,
    target: &AnimationDocument,
) -> Result<SkeletonMapping, String> {
    let mut target_names = HashMap::new();
    for (i, node) in target.nodes.iter().enumerate() {
        if target_names.insert(node.name.as_str(), i).is_some() {
            return Err(format!("模型有重名节点 {}，无法唯一绑定", node.name));
        }
    }
    let mut animated = vec![false; source.nodes.len()];
    // 材质与形态权重仅属于同源模型，手动绑定只匹配变换轨。
    for channel in source.clips.iter().flat_map(|c| &c.channels)
        .filter(|channel| matches!(channel.path.as_str(), "translation" | "rotation" | "scale"))
    {
        animated[channel.node] = true;
    }
    let mut names = HashMap::new();
    for (i, n) in source
        .nodes
        .iter()
        .enumerate()
        .filter(|(i, _)| animated[*i])
    {
        let target_index = *target_names
            .get(n.name.as_str())
            .ok_or_else(|| format!("模型缺少骨骼 {}", n.name))?;
        if source.source_structure().json()["nodes"][i]["name"].as_str().is_none_or(|s| s.trim().is_empty())
            || target.source_structure().json()["nodes"][target_index]["name"].as_str().is_none_or(|s| s.trim().is_empty())
        {
            return Err("无名骨骼不能按序号跨文件绑定，请明确人形定义或骨架映射".into());
        }
        let other = &target.nodes[target_index];
        if names.insert(n.name.clone(), i).is_some() {
            return Err(format!("动画有重名骨骼 {}", n.name));
        }
        let parent_animated = n.parent.filter(|p| animated[*p]);
        if let Some(parent) = parent_animated {
            if other.parent.map(|p| target.nodes[p].name.as_str())
                != Some(source.nodes[parent].name.as_str())
            {
                return Err(format!("骨骼 {} 的父级不兼容", n.name));
            }
            let length = Vec3::from_array(n.translation).length();
            let target_length = Vec3::from_array(other.translation).length();
            if (length - target_length).abs() > 0.005_f32.max(length * 0.01) {
                return Err(format!(
                    "骨骼 {} 的骨长/单位不同，需先在Blender重定向",
                    n.name
                ));
            }
            let q = Quat::from_array(n.rotation).normalize();
            let target_q = Quat::from_array(other.rotation).normalize();
            if q.dot(target_q).abs() < 0.999 {
                return Err(format!("骨骼 {} 的局部坐标不同，需先重定向", n.name));
            }
        } else {
            // 外层包装名称可以不同，但世界轴向与单位必须一致；根骨的初始位移可来自不同动作。
            let ancestors = |doc: &AnimationDocument, mut parent: Option<usize>| {
                let mut matrix = Mat4::IDENTITY;
                while let Some(p) = parent {
                    let n = &doc.nodes[p];
                    matrix = Mat4::from_scale_rotation_translation(
                        Vec3::from_array(n.scale),
                        Quat::from_array(n.rotation).normalize(),
                        Vec3::from_array(n.translation),
                    ) * matrix;
                    parent = n.parent;
                }
                matrix
            };
            if !ancestors(source, n.parent).abs_diff_eq(ancestors(target, other.parent), 0.001) {
                return Err("骨架外层坐标或单位不兼容，需先在Blender统一".into());
            }
        }
        if !Vec3::from_array(n.scale).abs_diff_eq(Vec3::from_array(other.scale), 0.001) {
            return Err(format!("骨骼 {} 的缩放不同", n.name));
        }
    }
    if names.is_empty() {
        return Err("动画没有可绑定骨骼".into());
    }
    Ok(SkeletonMapping { names, retarget: None, embedded_nodes: Default::default() })
}

pub(crate) fn ready(
    event: On<WorldInstanceReady>,
    roots: Query<&BoundModel>,
    mut binding: ResMut<BindingState>,
    mut commands: Commands,
    mut editor: ResMut<AnimationEditorState>,
) {
    let Ok(marker) = roots.get(event.entity) else {
        return;
    };
    let bank = &mut binding.banks[marker.0];
    if bank.root != Some(event.entity) {
        return;
    }
    commands.entity(event.entity).try_insert(Visibility::Hidden);
    if bank.ready {
        let obsolete = std::mem::take(&mut bank.stack);
        bank.stack.push_back((event.entity, 0));
        if !obsolete.is_empty() { binding.retired.stacks.push(obsolete); }
        // 同一实例可因初次资产晚到或热更再次 Ready。两种情况都先撤下旧映射。
        binding.failed = true;
        binding.revision = binding.revision.wrapping_add(1);
        binding.hide(&mut commands);
        let current = binding.identity.as_ref().is_some_and(|identity| {
            editor.source() == Some(identity.source.as_path())
                && editor.source_revision == identity.revision
                && editor.model_binding_revision == identity.request
                && (identity.embedded_generation.is_some()
                    || editor.preview_model_path() == Some(identity.model.as_str()))
        });
        if current {
            if binding.identity.as_ref().is_some_and(|identity| identity.retarget || identity.embedded_generation.is_some()) {
                // 原位预览仍拥有同一模型意图。换票后另一旧容器的 Ready 不再命中，
                // 旧容器按原预算退役，再匹配新模型代并应用当前动作。
                editor.model_binding_revision = editor.model_binding_revision.wrapping_add(1);
                editor.model_status = "角色模型已重新就绪，正在复验动作映射".into();
            } else {
                editor.model_status = "模型已热更新，请重新绑定以检查新骨架".into();
                if let Some(s) = editor.current_mut() {
                    s.model_path = None;
                    s.retarget_model = false;
                }
            }
        }
        return;
    }
    bank.ready = true;
    bank.stack.push_back((event.entity, 0));
}

fn drive(
    mut commands: Commands,
    mut editor: ResMut<AnimationEditorState>,
    documents: Res<AnimationHost>,
    preview: Res<AssetPreviewState>,
    assets: Res<AssetServer>,
    children: Query<&Children>,
    names: Query<&Name>,
    indices: Query<&EmbeddedNodeIndex>,
    meshes: Query<(), With<Mesh3d>>,
    surfaces: feathrise_editor_animation_model::surface::SurfaceIdentity,
    skinned_meshes: Query<(), With<SkinnedMesh>>,
    mut cameras: Query<&mut Camera, Without<AssetPreviewCamera>>,
    mut binding: ResMut<BindingState>,
    workspace: Option<Res<feathrise_editor_animation_model::media::AssetPreviewWorkspace>>,
) {
    let desired = editor.preview_requested(&preview)
        .then(|| {
            let source = editor.source()?;
            // 工程动作的角色由当前标签请求拥有，原文件会话仍保留自己的模型绑定。
            let (model, embedded_generation) = if let Some(model) = editor.preview_model_path() {
                (model, None)
            } else {
                let (model, generation) = embedded_target(&editor, &preview, documents.asset_root())?;
                (model, Some(generation))
            };
            let target = if editor.in_place_rig_preview() || embedded_generation.is_some() {
                let active = editor.active.as_deref().filter(|active|
                    *active == documents.asset_root().join(model).as_path())?;
                let session = editor.sessions.get(active).filter(|session| !session.source_changed)?;
                Some(displayed_binding_target(&preview, model, &session.document)?)
            } else { None };
            Some(BindingIdentity {
                source: source.to_owned(),
                revision: editor.source_revision,
                request: editor.model_binding_revision,
                model: model.to_owned(),
                retarget: embedded_generation.is_none() && editor.retargeting(),
                target,
                embedded_generation,
            })
        })
        .flatten();
    if binding.identity != desired && !binding.retiring {
        for bank in &binding.banks {
            if let Some(root) = bank.root {
                commands.entity(root).try_insert(Visibility::Hidden);
            }
        }
        binding.active = false;
        binding.retiring = true;
        binding.failed = false;
        binding.revision = binding.revision.wrapping_add(1);
    }
    if binding.retiring {
        for bank in &mut binding.banks {
            // 切源可能发生在隔离扫描途中；先按预算补齐未访问子树，再逆序回收，禁止根递归析构大模型。
            for _ in 0..64 {
                let Some((entity, index)) = bank.stack.back_mut() else {
                    break;
                };
                if *index == 0 && Some(*entity) != bank.root {
                    bank.entities.push_back(*entity);
                }
                if let Some(child) = children
                    .get(*entity)
                    .ok()
                    .and_then(|c| c.get(*index))
                    .copied()
                {
                    *index += 1;
                    bank.stack.push_back((child, 0));
                } else {
                    bank.stack.pop_back();
                }
            }
            if !bank.stack.is_empty() {
                continue;
            }
            // 反向回收先子后父，单次最多64节点，避免递归删除整模型占用一帧。
            for _ in 0..32 {
                if let Some(entity) = bank.entities.pop_back() {
                    commands.entity(entity).try_despawn();
                } else {
                    break;
                }
            }
        }
        if binding
            .banks
            .iter()
            .any(|b| !b.entities.is_empty() || !b.stack.is_empty())
        {
            return;
        }
        // 若还在加载，根删除也取消尚未安装的实例；旧任务继续占槽直到真正结束。
        let banks = std::mem::take(&mut binding.banks);
        for bank in &banks {
            if let Some(root) = bank.root {
                commands.entity(root).try_despawn();
            }
        }
        if let Some(mapping) = binding.mapping.take() {
            binding.retired.mappings.push(mapping);
        }
        for bank in banks {
            if !bank.nodes.is_empty() || !bank.model_nodes.is_empty() || !bank.primitives.is_empty() {
                binding.retired.banks.push(bank);
            }
        }
        binding.handle = None;
        binding.retiring = false;
        binding.identity = desired.clone();
    }
    if let Some(result) = binding
        .task
        .as_mut()
        .and_then(|(_, task)| check_ready(task))
    {
        let (identity, _) = binding.task.take().unwrap();
        if identity == desired {
            match result {
                Ok(Some(mapping)) => {
                    binding.mapping = Some(mapping);
                    editor.model_status = "骨架匹配，正在加载角色蒙皮".into();
                }
                Ok(None) => {}
                Err(error) => {
                    binding.failed = true;
                    editor.model_status = format!("无法绑定：{error}");
                }
            }
        } else if let Ok(Some(mapping)) = result {
            binding.retired.mappings.push(mapping);
        }
    }
    let load = desired.is_some() && binding.mapping.is_none() && !binding.failed;
    if binding.task.is_none()
        && (load || !binding.retired.banks.is_empty() || !binding.retired.mappings.is_empty()
            || !binding.retired.stacks.is_empty())
    {
        let source = load.then(|| editor.document_snapshot()).flatten();
        let trial = editor.mix_preview().map(|preview| preview.clip.clone());
        let path = desired
            .as_ref()
            .map(|id| documents.asset_root().join(&id.model));
        let retarget = desired.as_ref().filter(|id| id.retarget)
            .map(|id| (documents.asset_root().to_owned(), id.source.clone(),
                id.target.as_ref().map(|target| target.document.upgrade())));
        let embedded = desired.as_ref().is_some_and(|id| id.embedded_generation.is_some());
        let retired = std::mem::take(&mut binding.retired);
        binding.task = Some((
            desired.clone(),
            IoTaskPool::get().spawn(async move {
                drop(retired);
                if let (Some(source), Some(path)) = (source, path) {
                    let mapping = if embedded {
                        embedded_mapping(&source, trial.as_deref())?
                    } else if let Some((root, source_path, target)) = retarget {
                        // 原动画列表来自当前工程；再次复验磁盘实际目标，拒绝替换成工程外的链接。
                        let root = root.canonicalize().map_err(|error| format!("无法打开工程资产根：{error}"))?;
                        let path = path.canonicalize().map_err(|error| format!("无法打开预览角色：{error}"))?;
                        let source_path = source_path.canonicalize().map_err(|error| format!("无法打开动作资产：{error}"))?;
                        if !path.starts_with(&root) || !source_path.starts_with(&root)
                            || source_path != source.source_path()
                        {
                            return Err("动作或模型已离开当前工程资产目录，或文件目标发生变化".into());
                        }
                        // 原位动作使用画布完整根冻结的目标文档；普通独立绑定才读取目标磁盘。
                        let target = match target {
                            Some(Some(target)) if target.source_path() == path => target,
                            Some(_) => return Ok(None),
                            None => Arc::new(AnimationDocument::load(&path)?),
                        };
                        // 路径和文件读取完成后让计算池核对全骨架与片段，仍占用原单个绑定任务槽。
                        AsyncComputeTaskPool::get().spawn(async move {
                            super::retarget::mapping(&source, &target)
                        }).await?
                    } else {
                        let target = AnimationDocument::load(&path)?;
                        compatible(&source, &target)?
                    };
                    Ok(Some(mapping))
                } else {
                    Ok(None)
                }
            }),
        ));
        if load {
            return;
        }
    }
    let Some(identity) = desired else {
        return;
    };
    if binding.failed || binding.mapping.is_none() {
        return;
    }
    let embedded = identity.embedded_generation.is_some();
    // 复用原双缓冲容器，只在挂载时改变摆放坐标与可见层。隐藏候选沿原预算完成节点映射。
    let target = workspace.as_ref().and_then(|media| media.scene_animation.as_ref())
        .filter(|target| embedded && preview.selected_tab == Some(target.id) && target.path == identity.model);
    let layer = target.map_or(SCENE_EDITOR_ASSET_PREVIEW_LAYER, |target| target.layer);
    if binding.handle.is_none() {
        let handle: Handle<WorldAsset> = if embedded || identity.target.is_some() {
            let AssetPreviewContent::Model { handle, .. } = &preview.content else { return };
            handle.clone()
        } else {
            assets.load(GltfAssetLabel::Scene(0).from_asset(std::path::PathBuf::from(identity.model)))
        };
        for (index, bank) in binding.banks.iter_mut().enumerate() {
            bank.root = Some(
                commands
                    .spawn((
                        Name::new("动画绑定角色"),
                        BoundModel(index),
                        SceneEditorOwnedEntity,
                        WorldAssetRoot(handle.clone()),
                        target.map_or(Transform::IDENTITY, |target| Transform::from_matrix(target.world)),
                        Visibility::Hidden,
                        RenderLayers::layer(layer),
                    ))
                    .id(),
            );
        }
        binding.handle = Some(handle);
        return;
    }
    if binding
        .handle
        .as_ref()
        .is_some_and(|h| matches!(assets.load_state(h.id()), bevy::asset::LoadState::Failed(_)))
    {
        binding.failed = true;
        editor.model_status = "角色模型加载失败，请检查GLB资源".into();
        return;
    }
    let binding = &mut *binding;
    let mapping = binding.mapping.as_ref().unwrap();
    let expected_nodes = if embedded {
        mapping.embedded_nodes.len()
    } else if let Some(rig) = &mapping.retarget {
        rig.mapping.pairs().len()
    } else {
        mapping.names.len()
    };
    for bank in &mut binding.banks {
        if !bank.ready || bank.scanned {
            continue;
        }
        for _ in 0..128 {
            let Some((entity, child_index)) = bank.stack.back_mut() else {
                bank.scanned = true;
                if bank.nodes.len() != expected_nodes || bank.mesh_count == 0 {
                    binding.failed = true;
                    editor.model_status = "模型Scene0缺少匹配骨骼或蒙皮网格".into();
                }
                binding.revision = binding.revision.wrapping_add(1);
                break;
            };
            if *child_index == 0 {
                commands.entity(*entity).try_insert((
                    RenderLayers::layer(layer),
                    NoFrustumCulling,
                ));
                if let Ok(mut camera) = cameras.get_mut(*entity) {
                    camera.is_active = false;
                }
                if meshes.contains(*entity) && (!identity.retarget || skinned_meshes.contains(*entity)) {
                    bank.mesh_count += 1;
                    // 独立打开和场景内原位预览都按同一份源节点、图元目录驱动材质。
                    if embedded && let Some(surface) = surfaces.resolve(*entity) {
                        bank.primitives.insert((surface.node_index, surface.index), *entity);
                    }
                }
                if !embedded && let Ok(index) = indices.get(*entity)
                    && bank.model_nodes.insert(index.0, *entity).is_some()
                {
                    // 目标节点重复时不能把同一个 GLB 节点认领成任意一个实例。
                    binding.failed = true;
                    editor.model_status = "实例中出现重复的目标节点，绑定已取消".into();
                }
                let source = if embedded {
                    indices.get(*entity).ok().map(|index| index.0).filter(|index| mapping.embedded_nodes.contains(index))
                } else if let Some(rig) = &mapping.retarget {
                    // 目标 GLB 的实际节点号由加载器登记。仅兼容预览继续沿用原来的同名绑定。
                    indices.get(*entity).ok().and_then(|index| rig.mapping.source_for_target(index.0))
                } else {
                    names.get(*entity).ok().and_then(|name| mapping.names.get(name.as_str()).copied())
                };
                if let Some(source) = source {
                    if bank.nodes.insert(source, *entity).is_some() {
                        binding.failed = true;
                        editor.model_status = "实例中出现重名骨骼，绑定已取消".into();
                    }
                }
                if Some(*entity) != bank.root {
                    bank.entities.push_back(*entity);
                }
            }
            if let Some(child) = children
                .get(*entity)
                .ok()
                .and_then(|c| c.get(*child_index))
                .copied()
            {
                *child_index += 1;
                bank.stack.push_back((child, 0));
            } else {
                bank.stack.pop_back();
            }
        }
    }
    if binding.ready() {
        let status = match &mapping.retarget {
            Some(rig) if rig.supports(editor.active_clip()) && editor.editing_animation() => "当前角色预览 · 正在编辑源动画",
            Some(rig) if rig.supports(editor.active_clip()) => "动作已重定向 · 原地播放 · 预览只读",
            Some(rig) => rig.clips.get(editor.active_clip()).and_then(|clip| clip.as_ref().err())
                .map_or("所选动作片段已改变", String::as_str),
            None if embedded => "正在预览当前模型的内嵌动作",
            None => "角色已绑定 · 同骨架蒙皮预览",
        };
        if editor.model_status != status {
            editor.model_status = status.into();
        }
        if mapping.retarget.as_ref().is_some_and(|rig| !rig.supports(editor.active_clip())) && binding.active {
            binding.hide(&mut commands);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::world_serialization::WorldInstanceSpawner;

    #[test]
    fn in_place_binding_tracks_exact_displayed_document_and_root() {
        use feathrise_editor_animation_model::media::{AssetPreviewModelSession, DisplayedModelDocument};

        let mut world = World::new();
        let root = world.spawn_empty().id();
        let other_root = world.spawn_empty().id();
        let source = Arc::new(super::super::data::tests::test_document());
        let newer = Arc::new((*source).clone());
        let gltf = Handle::default();
        let mut model = AssetPreviewModelSession::new(1, gltf.clone());
        model.scene_ready = true;
        let mut preview = AssetPreviewState {
            selected_path: Some("rig.glb".into()), render_visible: true, model: Some(model),
            content: AssetPreviewContent::Model { handle: Handle::default(), root, phase: AssetPreviewPhase::Ready },
            displayed_document: Some(DisplayedModelDocument { document: source.clone(), root, generation: 1,
                gltf, scene: default(), valid: true, complete_root: true }), ..default()
        };
        let old = displayed_binding_target(&preview, "rig.glb", &source).expect("完整原模型可绑定");
        assert!(old.matches(&source, root, 1));
        assert!(!old.matches(&newer, root, 1));
        // 场景引用的动画预览由场景相机显示，RTT 关闭不能阻断源文档绑定。
        preview.render_visible = false;
        preview.selected_tab = Some(3);
        assert!(displayed_binding_target(&preview, "rig.glb", &source).is_none());
        preview.scene_animation_tab = Some(2);
        assert!(displayed_binding_target(&preview, "rig.glb", &source).is_none());
        preview.scene_animation_tab = Some(3);
        assert!(displayed_binding_target(&preview, "rig.glb", &source).is_some());
        assert!(displayed_binding_target(&preview, "other.glb", &source).is_none());
        preview.displayed_document.as_mut().unwrap().valid = false;
        assert!(displayed_binding_target(&preview, "rig.glb", &source).is_none());
        preview.displayed_document.as_mut().unwrap().valid = true;
        preview.displayed_document.as_mut().unwrap().document = newer.clone();
        assert!(displayed_binding_target(&preview, "rig.glb", &source).is_none());
        let next = displayed_binding_target(&preview, "rig.glb", &newer).unwrap();
        assert!(next != old && next.matches(&newer, root, 1));
        preview.displayed_document.as_mut().unwrap().root = other_root;
        assert!(displayed_binding_target(&preview, "rig.glb", &newer).is_none());
    }

    #[test]
    fn visible_model_binding_begins_when_its_first_clip_is_authored() {
        use feathrise_editor_animation_model::media::{AssetPreviewModelSession, DisplayedModelDocument};
        use super::super::resources::Session;

        let asset_root = Path::new("assets");
        let source = asset_root.join("shape.glb");
        let mut editor = AnimationEditorState { active: Some(source.clone()), ..default() };
        let document = super::super::data::tests::test_scene(&serde_json::json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "网格"}],
        }));
        editor.sessions.insert(source.clone(), Session::new(document));
        let mut model = AssetPreviewModelSession::new(1, Handle::default());
        model.scene_mesh_count = 1;
        model.scene_ready = true;
        let mut preview = AssetPreviewState {
            selected_path: Some("shape.glb".into()),
            render_visible: true,
            model: Some(model),
            content: AssetPreviewContent::Model {
                handle: Handle::default(),
                root: Entity::PLACEHOLDER,
                phase: AssetPreviewPhase::Ready,
            },
            ..default()
        };
        assert_eq!(embedded_target(&editor, &preview, asset_root), None);

        let document = std::sync::Arc::make_mut(&mut editor.sessions.get_mut(&source).unwrap().document);
        document.clips.push(document.create_clip().unwrap());
        assert!(embedded_mapping(document, None).is_ok());
        let document = editor.sessions[&source].document.clone();
        preview.displayed_document = Some(DisplayedModelDocument {
            document: document.clone(), root: Entity::PLACEHOLDER, generation: 1,
            gltf: default(), scene: default(), valid: true, complete_root: false,
        });
        assert_eq!(embedded_candidate(&editor, &preview, asset_root), Some(("shape.glb", 1)));
        assert_eq!(embedded_target(&editor, &preview, asset_root), None, "局部草稿不能绑定旧场景");
        preview.displayed_document.as_mut().unwrap().complete_root = true;
        assert_eq!(embedded_target(&editor, &preview, asset_root), Some(("shape.glb", 1)));
        let other_scene = Assets::<WorldAsset>::default().reserve_handle();
        preview.content = AssetPreviewContent::Model {
            handle: other_scene, root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready,
        };
        assert_eq!(embedded_target(&editor, &preview, asset_root), None, "同根换 Scene0 也必须重新绑定");
        preview.displayed_document.as_mut().unwrap().scene = match &preview.content {
            AssetPreviewContent::Model { handle, .. } => handle.clone(), _ => unreachable!(),
        };
        assert_eq!(embedded_target(&editor, &preview, asset_root), Some(("shape.glb", 1)));
        editor.sessions.get_mut(&source).unwrap().source_changed = true;
        assert_eq!(embedded_target(&editor, &preview, asset_root), None, "磁盘换代不能认领旧画面");
    }

    #[test]
    fn repeated_ready_revalidates_in_place_once_and_preserves_strict_unbind() {
        use super::super::resources::Session;

        for (retarget, embedded_generation) in [(true, None), (false, None), (false, Some(1))] {
            let source = PathBuf::from("motion.glb");
            let model = "hero.glb".to_owned();
            let mut editor = AnimationEditorState {
                active: Some(source.clone()),
                model_binding_revision: 7,
                ..default()
            };
            let mut session = Session::new(super::super::data::tests::test_document());
            session.model_path = embedded_generation.is_none().then(|| model.clone());
            session.retarget_model = retarget;
            editor.sessions.insert(source.clone(), session);
            let identity = BindingIdentity {
                source,
                revision: editor.source_revision,
                request: editor.model_binding_revision,
                model,
                retarget,
                target: None,
                embedded_generation,
            };
            let mut app = App::new();
            app.insert_resource(editor).add_observer(ready);
            let roots = std::array::from_fn(|bank| {
                app.world_mut().spawn((BoundModel(bank), Visibility::Inherited)).id()
            });
            app.insert_resource(BindingState {
                identity: Some(identity),
                banks: roots.map(|root| ModelBank { root: Some(root), ready: true, ..default() }),
                active: true,
                ..default()
            });
            let mut spawner = WorldInstanceSpawner::default();
            for root in roots {
                let instance_id = spawner.spawn(Handle::<WorldAsset>::default());
                app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id });
            }
            app.world_mut().flush();

            let editor = app.world().resource::<AnimationEditorState>();
            assert_eq!(editor.model_binding_revision, if retarget || embedded_generation.is_some() { 8 } else { 7 });
            assert_eq!(editor.retargeting(), retarget);
            assert_eq!(editor.current().unwrap().model_path.is_some(), retarget);
            assert!(!app.world().resource::<BindingState>().active);
            assert!(roots.iter().all(|&root| app.world().get::<Visibility>(root) == Some(&Visibility::Hidden)));
        }
    }

    #[test]
    fn mismatched_bone_units_are_rejected() {
        let source = super::super::data::tests::test_document();
        let mut target = source.clone();
        for node in &mut target.nodes {
            node.scale = [0.01; 3];
        }
        assert!(compatible(&source, &target).is_err());
    }
    #[test]
    fn neutral_rig_accepts_matching_model_and_rejects_different_proportions() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/animation_preview");
        let source = AnimationDocument::load(&root.join("animated_rig.glb")).unwrap();
        let mut target = AnimationDocument::load(&root.join("skinned_rig.glb")).unwrap();
        assert!(compatible(&source, &target).is_ok());
        // 仍核对实际GLB节点和父级；同名骨骼的比例变化不能被直接绑定接受。
        target.nodes[2].translation[0] *= 1.2;
        assert!(compatible(&source, &target).is_err());
    }
}

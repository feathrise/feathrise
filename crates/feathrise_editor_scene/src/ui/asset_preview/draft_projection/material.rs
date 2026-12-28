//! 材质行只替换公共画布的展示内容。球面不进入 GLB、场景树、历史或摆放命令。

use super::*;
use crate::ui::{asset_preview::{DocumentState, gltf_tree::{TreeState, current_source, ready_tree_index}},
    gltf_browser::EditorGltfBrowserState};
use bevy::{ecs::system::SystemParam, gltf::GltfMaterial, pbr::gltf::standard_material_from_gltf_material};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind}, request::GlbTreeSelection, resources::AnimationDocumentVersion,
};

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq)]
pub(super) struct Selection {
    item: ContentItem,
    revision: u64,
    project: Option<u64>,
    catalog: AssetId<Gltf>,
    origin: Option<(Entity, AssetPreviewPrimitiveId)>,
    version: AnimationDocumentVersion,
}

#[derive(SystemParam)]
pub(super) struct Rows<'w> {
    pick: Option<Res<'w, GlbTreeSelection>>,
    tree: Option<Res<'w, TreeState>>,
    documents: Option<Res<'w, DocumentState>>,
    tabs: Option<Res<'w, feathrise_editor_core::PresetWorkspaceState>>,
    browser: Option<Res<'w, EditorGltfBrowserState>>,
}

impl Rows<'_> {
    pub(super) fn selected(&self, preview: &AssetPreviewState, workspace: &AssetPreviewWorkspace,
        editor: &AnimationEditorState, host: &AnimationHost) -> Option<Selection> {
        let pick = self.pick.as_deref()?;
        let item = pick.single_item().filter(|item| item.kind == ContentKind::Material)?;
        // 原位试播依赖宿主 Scene0。切到展示球会让动作驱动误判已离开宿主，结束试播后再响应当前行。
        if editor.in_place_rig_preview() || !host.open || host.closing || host.switching_scene || host.weights_own_viewport
            || host.geometry_owns_viewport || workspace.scene_animation.is_some()
            || workspace.restore_view || !workspace.editing_model() || !workspace.active(host.tab)
        { return None; }
        let project = host.project_identity.as_ref().filter(|p| p.asset_root == host.asset_root)?;
        let model = preview.model.as_ref()?;
        let tree = self.tree.as_deref()?;
        let source = tree.selected.as_ref()?;
        if !current_source(tree, self.documents.as_deref()?, workspace, preview, self.tabs.as_deref()?)
            || source.root != project.asset_root || host.reserves_file(&source.absolute)
            || editor.active.as_ref() != Some(&source.absolute)
            || model.catalog.phase != AssetPreviewCatalogPhase::Ready
        { return None; }
        // 暂留的旧树可能恰有相同的行号和材质编号。须与当前文档已采用的目录逐一核对。
        let session = editor.sessions.get(&source.absolute)?;
        let index = ready_tree_index(tree, self.browser.as_deref()?, Some(&session.document))?;
        if !pick.matches_document(&source.absolute, &session.document)
            || index.get(tree.selected_row?)?.content_item() != Some(item)
            || item.id >= session.document.material_count()
        { return None; }
        // 球借用单图元时原目标仍是同一实体。迟到回执不能认领同目录中的另一个图元。
        let primitive = model.selected_primitive.or_else(|| model.material_return.as_ref()?.primitive.as_ref().map(|p| p.0));
        Some(Selection { item, revision: pick.revision, catalog: model.catalog.gltf.id(),
            project: project.context, origin: model.primitive_root.zip(primitive.map(|c| c.id)),
            version: AnimationDocumentVersion::capture(session) })
    }
}

fn sphere() -> Result<Mesh, String> {
    // 公共球体的极轴为 Z，转到模型 Y 轴使纹理上下方向与场景一致。两个 UV 通道都可用于法线等贴图。
    let mut mesh = Sphere::new(1.0).mesh().uv(64, 32).rotated_by(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2));
    let uv = mesh.attribute(Mesh::ATTRIBUTE_UV_0).ok_or("展示球缺少 UV")?.clone();
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, uv);
    mesh.with_generated_tangents().map_err(|e| format!("展示球无法生成切线：{e}"))
}

impl Selection {
    pub(super) fn retains(&self, target: &PrimitiveTarget) -> bool {
        self.catalog == target.catalog && self.origin == Some((target.entity, target.choice))
    }

    pub(super) fn prepare(&self, preview: &AssetPreviewState, document: &Arc<AnimationDocument>,
        root: &std::path::Path, cancel: Arc<AtomicBool>) -> Task<Result<super::Prepared, String>> {
        let same_catalog = preview.displayed_document.as_ref().map_or_else(
            || !document.has_structure_draft() && !document.has_material_draft(),
            |shown| shown.valid && shown.complete_root && shown.gltf.id() == self.catalog
                && Arc::ptr_eq(&shown.document, document));
        let build = preview.model.as_ref().is_none_or(|model| model.material_return.is_none());
        let (document, item, root) = (document.clone(), self.item, root.to_owned());
        AsyncComputeTaskPool::get().spawn(async move {
            // 只有尚未投影到当前目录的草稿才裁出单个材质及其依赖。该内存 GLB 不携带展示球或来源几何。
            let bytes = (!same_catalog).then(|| document.encode_selection_in_cancellable(&[item], Some(&root), &cancel)).transpose()?;
            if cancel.load(Ordering::Acquire) { return Err("已取消材质预览".into()); }
            Ok(super::Prepared::Material(Prepared { bytes, mesh: build.then(sphere).transpose()? }))
        })
    }
}

pub(super) struct Prepared {
    bytes: Option<Vec<u8>>,
    mesh: Option<Mesh>,
}

impl Prepared {
    pub(super) fn register(self, version: Version, registry: &EmbeddedAssetRegistry, server: &AssetServer) -> File {
        File { version, mesh: self.mesh, asset: self.bytes.map(|b| MeshCandidateAsset::register(registry, server, b)) }
    }
}

pub(super) struct File {
    pub(super) version: Version,
    mesh: Option<Mesh>,
    asset: Option<MeshCandidateAsset>,
}

impl File {
    fn retire(self, registry: &EmbeddedAssetRegistry) -> RetiredProjection {
        RetiredProjection {
            version: Some(self.version), primitive: self.asset.map(|asset| asset.retire(registry)),
            unused: self.mesh.map(|mesh| super::Prepared::Material(Prepared { bytes: None, mesh: Some(mesh) })),
            ..default()
        }
    }

    fn ready(&self, server: &AssetServer, gltfs: &Assets<Gltf>, materials: &Assets<GltfMaterial>)
        -> Result<Option<(usize, StandardMaterial)>, String> {
        let Target::Material(row) = &self.version.target else { unreachable!("材质候选绑定真实材质行") };
        let (id, index) = if let Some(asset) = &self.asset {
            if !asset.file_ready(server)? { return Ok(None); }
            (asset.gltf().ok_or("材质候选缺少 GLB")?.id(), 0) // 单材质副本的唯一局部编号。
        } else {
            if !subassets::asset_ready(server, row.catalog.untyped(), "材质库")? { return Ok(None); }
            (row.catalog, row.item.id)
        };
        // 无人引用的 MaterialN/std 派生标签可能已释放。根始终持有 GltfMaterial，沿用加载器的正式转换。
        let gltf = gltfs.get(id).ok_or("已就绪的材质库已失效")?;
        let handle = gltf.materials.get(index).ok_or("当前目录已没有所选材质")?;
        if !subassets::asset_ready(server, handle.id().untyped(), "所选材质")? { return Ok(None); }
        let material = materials.get(handle).ok_or("所选材质已失效")?;
        Ok(Some((row.item.id, standard_material_from_gltf_material(material))))
    }
}

#[derive(SystemParam)]
pub(in crate::ui::asset_preview) struct Context<'w, 's> {
    pub(super) rows: Rows<'w>,
    roots: Query<'w, 's, (), (With<AssetPreviewPrimitiveRoot>, Without<ChildOf>)>,
    sources: Option<Res<'w, Assets<GltfMaterial>>>,
    materials: Option<ResMut<'w, Assets<StandardMaterial>>>,
    meshes: Option<ResMut<'w, Assets<Mesh>>>,
    navigation: Option<ResMut<'w, AssetPreviewNavigation>>,
}

/// 从图元进入球体、或连点新的材质时，沿用图元候选的起始句柄校验。
pub(super) fn displayed_pair(preview: &AssetPreviewState,
    primitives: &Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>) -> Option<(AssetId<Mesh>, AssetId<StandardMaterial>)> {
    let (mesh, material) = primitives.get(preview.model.as_ref()?.primitive_root?).ok()?;
    Some((mesh.0.id(), material.0.id()))
}

impl Context<'_, '_> {
    // 同一对句柄也可能已挂到别的父级。只接管原来独立的、身份仍有效的预览根。
    fn owned_sphere(&self, preview: &AssetPreviewState,
        primitives: &Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>) -> Option<Entity> {
        let previous = preview.mounted_material()?;
        (self.roots.contains(previous.sphere) && displayed_pair(preview, primitives) == Some(previous.installed))
            .then_some(previous.sphere)
    }

    pub(super) fn advance(&mut self, projection: &mut DraftProjection, preview: &mut AssetPreviewState,
        wanted: Option<&Version>, commands: &mut Commands, server: &AssetServer, registry: &EmbeddedAssetRegistry,
        gltfs: &Assets<Gltf>, primitives: &Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>) {
        if projection.visible_material.is_some() && preview.model.as_ref().is_none_or(|m| m.material_return.is_none()) {
            projection.retired = projection.visible_material.take().map(|file| file.retire(registry));
            return;
        }
        let Some(file) = projection.pending_material.as_ref() else { return; };
        let current = wanted.is_some_and(|version| file.version.matches(version));
        let result = if current {
            self.sources.as_deref().ok_or_else(|| "材质资源尚未注册".to_owned())
                .and_then(|sources| file.ready(server, gltfs, sources))
        } else { Ok(None) };
        if current && matches!(result, Ok(None)) { return; }
        let mut file = projection.pending_material.take().unwrap();
        let start = projection.primitive_start.take();
        let result = result.and_then(|value| {
            let Some((index, material)) = value else { return Ok(false); };
            if displayed_pair(preview, primitives) != start { return Err("等待期间原图元或材质已改变".into()); }
            self.publish(commands, preview, primitives, index, material, &mut file.mesh)?;
            Ok(true)
        });
        if let Err(error) = &result {
            self.failed(commands, preview, primitives, error);
            projection.failed = Some(file.version.clone());
        }
        let retired = if result == Ok(true) { projection.visible_material.replace(file) } else { Some(file) };
        projection.retired = retired.map(|old| old.retire(registry));
    }

    // 只处理当前选区的失败。新材质无法显示时不能让上一次的球留在画布上冒充新材质。
    pub(super) fn failed(&mut self, commands: &mut Commands, preview: &mut AssetPreviewState,
        primitives: &Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>, error: &str) {
        if preview.model.as_ref().is_some_and(|m| m.material_return.is_some()) {
            let current = preview.mounted_material().is_some();
            self.restore(commands, preview, primitives);
            // 原实体已被接管时保留恢复流程的重选提示，不能覆盖另一工具的画面。
            if !current || matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }) { return; }
        }
        preview.status = format!("材质球未更新：{error}");
    }

    fn publish(&mut self, commands: &mut Commands, preview: &mut AssetPreviewState,
        primitives: &Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>, index: usize,
        material: StandardMaterial, mesh: &mut Option<Mesh>) -> Result<(), String> {
        let owned = self.owned_sphere(preview, primitives);
        let materials = self.materials.as_deref_mut().ok_or("预览材质服务不可用")?;
        let model = preview.model.as_mut().ok_or("当前模型已关闭")?;
        let AssetPreviewContent::Model { root, phase, .. } = &mut preview.content else { return Err("当前模型已关闭".into()); };
        if let Some(previous) = &mut model.material_return {
            let entity = owned.ok_or("展示球已退出或被其他工具接管")?;
            // 连续点材质只换最终的材质句柄，保留网格和已经调好的观察角度。
            let handle = materials.add(material);
            previous.index = index;
            previous.installed.1 = handle.id();
            commands.entity(entity).try_insert(MeshMaterial3d(handle));
        } else {
            let navigation = self.navigation.as_deref_mut().ok_or("预览导航不可用")?;
            let meshes = self.meshes.as_deref_mut().ok_or("预览网格服务不可用")?;
            let previous = match model.target {
                AssetPreviewModelTarget::Primitive(id) => {
                    let choice = model.selected_primitive.filter(|c| c.id == id).ok_or("原图元已失效")?;
                    let entity = model.primitive_root.filter(|e| self.roots.contains(*e)).ok_or("原图元已退出")?;
                    let (mesh, material) = primitives.get(entity).map_err(|_| "原图元已退出")?;
                    Some((choice, mesh.0.clone(), material.0.clone()))
                }
                AssetPreviewModelTarget::Scene0 if model.primitive_root.is_none() && model.selected_primitive.is_none() => None,
                _ => return Err("原图元已失效".into()),
            };
            let owner = ModelEditOwner { tab: preview.selected_tab.ok_or("当前模型已关闭")?,
                root: *root, generation: model.generation };
            let bounds = AssetPreviewModelBounds { minimum: -Vec3::ONE, maximum: Vec3::ONE };
            let mesh = meshes.add(mesh.take().ok_or("缺少展示球")?);
            let material = materials.add(material);
            let installed = (mesh.id(), material.id());
            let bundle = subassets::single_preview(None, mesh, material, Aabb::from_min_max(bounds.minimum, bounds.maximum));
            let sphere = if let Some(single) = model.primitive_root {
                commands.entity(single).try_insert(bundle);
                single
            } else {
                commands.entity(*root).try_insert(Visibility::Hidden);
                commands.spawn(bundle).id()
            };
            model.primitive_root = Some(sphere);
            model.material_return = Some(MaterialPreviewReturn {
                owner, index, sphere, installed,
                navigation: *navigation, bounds: preview.model_bounds.replace(bounds), phase: *phase,
                primitive: previous, status: std::mem::take(&mut preview.status),
            });
            model.selected_primitive = None;
            navigation.reset_for_model_target();
            *phase = AssetPreviewPhase::RevealPending;
        }
        model.target = AssetPreviewModelTarget::Material(index);
        preview.status = "材质球仅供预览，不写入 GLB".into();
        Ok(())
    }

    pub(super) fn restore(&mut self, commands: &mut Commands, preview: &mut AssetPreviewState,
        primitives: &Query<(&mut Mesh3d, &mut MeshMaterial3d<StandardMaterial>)>) {
        let mounted = preview.mounted_material();
        if mounted.is_some_and(|previous| previous.primitive.is_none()) {
            subassets::retire_single_preview(commands, preview);
        }
        let current = mounted.is_some();
        let owned = self.owned_sphere(preview, primitives);
        let Some(model) = preview.model.as_mut() else { return; };
        let Some(previous) = model.material_return.take() else { return; };
        if !current { return; } // 新目标与新视角均由接管者维护。
        let AssetPreviewContent::Model { root, phase, .. } = &mut preview.content else { return; };
        if let Some(navigation) = self.navigation.as_deref_mut() {
            *navigation = AssetPreviewNavigation { view: previous.navigation.view, framed: previous.navigation.framed, ..default() };
        }
        preview.model_bounds = previous.bounds;
        preview.status = previous.status;
        *phase = previous.phase;
        if let Some((choice, mesh, material)) = previous.primitive {
            model.target = AssetPreviewModelTarget::Primitive(choice.id);
            model.selected_primitive = Some(choice);
            // 保留接管者的两份组件，不把未知画面当成原图元开放摆放。显式重选仍走公共加载。
            let (Some(entity), Some(bounds)) = (owned, previous.bounds) else {
                // 之后再选 Scene0 或其他图元时，不能把已被接管的实体当作普通图元删除。
                if owned.is_none() { model.primitive_root = None; }
                *phase = AssetPreviewPhase::Failed;
                preview.model_bounds = None;
                preview.status = "原图元预览已变化，请重新选择图元或完整场景".into();
                return;
            };
            commands.entity(entity).try_insert(subassets::single_preview(Some(choice.id), mesh, material,
                Aabb::from_min_max(bounds.minimum, bounds.maximum)));
            *phase = AssetPreviewPhase::RevealPending;
        } else {
            model.primitive_root = None;
            model.target = AssetPreviewModelTarget::Scene0;
            // 纯资源库只恢复目录状态，不能将无场景的空根冒充三维模型。
            if model.scene_ready && *phase == AssetPreviewPhase::Ready {
                commands.entity(*root).try_insert(Visibility::Inherited);
            }
        }
    }
}

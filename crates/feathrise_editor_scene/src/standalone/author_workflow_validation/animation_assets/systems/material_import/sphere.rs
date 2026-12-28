//! 叠加在材质导入夹具上，真实点击库、未保存草稿和重开文件的行，核对同一画布及原实例。

use super::*;
use bevy::input::{mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase};
use feathrise_editor_animation_model::media::{AssetPreviewCanvas, AssetPreviewModelTarget, AssetPreviewNavigation};

const WHEEL_LINES: f32 = 1.0;
type VisiblePrimitive = (Entity, Handle<Mesh>, Handle<StandardMaterial>);

#[derive(Debug)]
pub(super) enum Stage { Wheel(Entity), Zoomed, Tree(u8), Expand, Click, Inspect, Screenshot, Node, Restore, Slots, Roof }

pub(super) struct Check {
    pub(super) library: bool,
    reopen: bool,
    index: usize,
    pub(super) stage: Stage,
    expanding: bool,
    version: AnimationDocumentVersion,
    history: usize,
    root: Entity,
    camera: Entity,
    output: Handle<Image>,
    pub(super) navigation: AssetPreviewNavigation,
    primitives: Option<[VisiblePrimitive; 4]>,
    single: Option<VisiblePrimitive>,
    proof: Value,
}

impl Check {
    pub(super) fn start(world: &mut World, library: bool, reopen: bool, index: usize) -> Result<Self, String> {
        let preview = world.resource::<AssetPreviewState>();
        let session = world.resource::<AnimationEditorState>().current().ok_or("缺少作者会话")?;
        if library && preview.model.as_ref().is_none_or(|m| m.scene_ready || m.scene_mesh_count != 0) {
            return Err("纯材质库出现了非预期的 Scene0".into());
        }
        let single = if let Some(root) = preview.model.as_ref().and_then(|m| m.primitive_root) {
            Some((root, world.get::<Mesh3d>(root).ok_or("分店网格未发布")?.0.clone(),
                world.get::<MeshMaterial3d<StandardMaterial>>(root).ok_or("分店材质未发布")?.0.clone()))
        } else { None };
        let stage = if library { Stage::Click } else if let Some((root, ..)) = &single {
            Stage::Wheel(*root)
        } else { Stage::Tree(0) };
        Ok(Self {
            library, reopen, index, expanding: false, stage,
            version: AnimationDocumentVersion::capture(session), history: session.history.len(),
            root: preview.scene_root().ok_or("缺少原始预览根")?,
            camera: preview.camera.ok_or("缺少公共画布相机")?,
            output: preview.validation_render_target().ok_or("缺少公共画布纹理")?,
            navigation: *world.resource::<AssetPreviewNavigation>(),
            primitives: if library || single.is_some() { None } else { Some(material_slots::visible_primitives(world, FILE).ok_or("原实例未发布")?) },
            single,
            proof: Value::Null,
        })
    }

    // 渲染可见性在相机和层级更新后才传播，过渡帧不截屏也不发输入。
    fn mesh_visible(&self, world: &World, root: Entity) -> bool {
        world.get::<Camera>(self.camera).is_some_and(|camera| camera.is_active)
            && world.get::<ViewVisibility>(root).is_some_and(|v| v.get())
            && world.get::<InheritedVisibility>(root).is_some_and(|v| v.get())
            && world.resource::<AssetPreviewNavigation>().framed
    }

    pub(super) fn advance(&mut self, world: &mut World, fixture: &mut Fixture, paths: &Paths,
        pending: &mut Option<evidence::CaptureTask>) -> Result<Option<Value>, String> {
        let preview = world.resource::<AssetPreviewState>();
        let session = world.resource::<AnimationEditorState>().current().ok_or("查看材质时作者会话丢失")?;
        if !self.version.matches(session) || self.history != session.history.len()
            || session.dirty() != (!self.library && !self.reopen)
            || preview.scene_root() != Some(self.root) || preview.camera != Some(self.camera)
            || preview.validation_render_target().as_ref() != Some(&self.output)
        { return Err("查看材质改变了草稿、历史、原实例、公共相机或画布纹理".into()); }
        match self.stage {
            // 只在分店首次进球前滚动。再次进球后直接切签，两次恢复都对照这份非默认视角。
            Stage::Wheel(root) if preview.render_visible && self.mesh_visible(world, root) => {
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
                let Ok((layout, transform)) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
                    .single(world) else { return Ok(None); };
                if layout.is_empty() { return Ok(None); }
                let center = transform.translation.as_dvec2();
                if !ui::canvas_sampled_cursor::<AssetPreviewCanvas>(world, window, center) {
                    crate::ui::file_manager_validation::move_cursor(world, window, center);
                    return Ok(None);
                }
                self.navigation = *world.resource::<AssetPreviewNavigation>();
                if !self.navigation.wheel_captured { return Ok(None); }
                ui::window_event(world, MouseWheel {
                    window, unit: MouseScrollUnit::Line, x: 0.0, y: WHEEL_LINES, phase: TouchPhase::Moved,
                });
                self.stage = Stage::Zoomed;
            }
            Stage::Zoomed => {
                let navigation = *world.resource::<AssetPreviewNavigation>();
                let before = self.navigation.view.extent;
                let after = navigation.view.extent;
                if after == before { return Ok(None); }
                let mut expected = self.navigation.view;
                expected.zoom(WHEEL_LINES);
                if !navigation.wheel_captured || !after.is_finite() || after >= before || after != expected.extent {
                    return Err("分店图元没有通过公共画布按一次滚轮输入缩放".into());
                }
                trace(fixture, json!({"kind":"material_sphere_zoom","target":"Mesh0/Primitive1","before":before,"after":after}));
                self.navigation = navigation;
                self.stage = Stage::Tree(0);
            }
            Stage::Tree(frame) if ui::open_scene_tree(world)? => {
                self.stage = ui::scene_tree::set_compact(world, false, frame)?.map_or(Stage::Expand, Stage::Tree);
            }
            Stage::Expand if material_slots::reveal_resource(world, fixture, ContentKind::Material, self.index)? => self.stage = Stage::Click,
            Stage::Click if click_tree_item(world, fixture, ContentKind::Material, self.index)? => self.stage = Stage::Inspect,
            Stage::Inspect | Stage::Screenshot => {
                let preview = world.resource::<AssetPreviewState>();
                let Some(model) = preview.model.as_ref() else { return Ok(None); };
                if model.target != AssetPreviewModelTarget::Material(self.index) || !preview.render_visible
                    || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
                { return Ok(None); }
                let root = preview.current_model_root().ok_or("材质球未采用")?;
                if !self.mesh_visible(world, root) { return Ok(None); }
                let notice = &world.resource::<SceneEditorState>().status;
                if notice.contains("正在加载网格") || notice.contains("embedded://feathrise/glb-draft/") {
                    return Err(format!("材质球已显示，底栏仍有旧图元加载提示：{notice}"));
                }
                if root == self.root || self.single.as_ref().is_some_and(|(old, ..)| root != *old)
                    || world.get::<InheritedVisibility>(self.root).is_some_and(|v| v.get())
                    || preview.placement_target_for(if self.library { LIBRARY } else { FILE }).is_ok()
                { return Err("材质球可被摆放或未独占公共画布".into()); }
                // 核对业务实际安装的实体与双句柄。借用分店实体时，旧组件也可能仍然可见。
                let mesh = &world.get::<Mesh3d>(root).ok_or("材质球网格缺失")?.0;
                let material = &world.get::<MeshMaterial3d<StandardMaterial>>(root).ok_or("材质球材质缺失")?.0;
                if model.material_return.as_ref().is_none_or(|parked| parked.sphere != root
                    || parked.installed != (mesh.id(), material.id()))
                { return Err("当前球体和预览接管的实体、网格或材质不一致".into()); }
                let mesh = world.resource::<Assets<Mesh>>().get(mesh).ok_or("材质球网格未就绪")?;
                if ![Mesh::ATTRIBUTE_UV_0, Mesh::ATTRIBUTE_UV_1, Mesh::ATTRIBUTE_NORMAL, Mesh::ATTRIBUTE_TANGENT]
                    .into_iter().all(|a| mesh.contains_attribute(a))
                { return Err("材质球没有完整 UV、法线和切线".into()); }
                let material = world.resource::<Assets<StandardMaterial>>().get(material).ok_or("材质球实际材质缺失")?;
                let proof = inspect_images(material, world.resource::<Assets<Image>>())?;
                if self.proof.is_null() {
                    self.proof = proof;
                    self.stage = Stage::Screenshot;
                    return Ok(None); // 等新目标的相机姿态和可见性都传播后，才允许请求第一张图。
                }
                if self.proof != proof { return Err("回读或再次打开材质球时贴图改变".into()); }
                if matches!(self.stage, Stage::Inspect) { return Ok(Some(proof)); } // 再次从分店进球只验证切签。
                let name = if self.library { "material-sphere-library.png" }
                    else if self.single.is_some() { "material-sphere-single.png" }
                    else if self.reopen { "material-sphere-reopen.png" } else { "material-sphere-draft.png" };
                // 取单位球朝向相机的右上侧亮部，避开轮廓、中心高光和切换前画布左侧的青瓦屋顶。
                let camera = world.get::<GlobalTransform>(self.camera).ok_or("公共相机姿态缺失")?;
                let center = world.get::<GlobalTransform>(root).ok_or("材质球变换缺失")?.translation();
                let point = center + camera.rotation() * Vec3::new(0.38, 0.32, 0.86).normalize();
                let Some(pixel) = project_point(world, point) else { return Ok(None); };
                let rect = URect::from_corners((pixel - 4.).as_uvec2(), (pixel + 4.).as_uvec2());
                if !capture_material(world, fixture, pending, name, vec![evidence::Region::Material(rect, cyan_tile)])? {
                    return Ok(None);
                }
                if self.library { return Ok(Some(self.proof.take())); }
                self.stage = Stage::Node;
            }
            Stage::Node => {
                let selected = if self.single.is_some() { branch::pick(world, fixture, paths, &mut self.expanding, false)? }
                    else { click_tree_item(world, fixture, ContentKind::Node, 0)? };
                if selected { self.stage = Stage::Restore; }
            }
            Stage::Restore if self.single.is_some() && branch::unchanged(world, paths, self.index)? => {
                let (root, mesh, material) = self.single.as_ref().unwrap();
                if world.resource::<AssetPreviewState>().current_model_root() != Some(*root)
                    || world.get::<Mesh3d>(*root).map(|m| &m.0) != Some(mesh)
                    || world.get::<MeshMaterial3d<StandardMaterial>>(*root).map(|m| &m.0) != Some(material)
                    || world.resource::<AssetPreviewNavigation>().view != self.navigation.view
                { return Err("退出材质球没有恢复分店的原图元实体、材质、网格和视角".into()); }
                if !self.mesh_visible(world, *root) { return Ok(None); }
                trace(fixture, json!({"kind":"material_sphere_single_restore","target":"Mesh0/Primitive1","extent":self.navigation.view.extent}));
                // 原签进出已验证，再次点材质，保持球体可见，交给外层的原标签点击流程。
                self.stage = Stage::Expand;
            }
            Stage::Restore if self.single.is_none() && target(world, paths) => {
                let Some(primitives) = material_slots::visible_primitives(world, FILE) else { return Ok(None); };
                if Some(&primitives) != self.primitives.as_ref()
                    || world.resource::<AssetPreviewNavigation>().view != self.navigation.view
                { return Err("退出材质球没有恢复原观察角度或四个图元的实体和实际句柄".into()); }
                if self.reopen { return Ok(Some(self.proof.take())); }
                self.stage = if bridge::composition_button(world, "slot-second").is_some() { Stage::Roof } else { Stage::Slots };
            }
            Stage::Slots if click(world, fixture, "slots")? => self.stage = Stage::Roof,
            Stage::Roof if click(world, fixture, "slot-second")? => return Ok(Some(self.proof.take())),
            _ => {}
        }
        Ok(None)
    }
}

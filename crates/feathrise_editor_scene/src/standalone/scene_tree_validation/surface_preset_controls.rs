//! 实窗通过投影按钮和活动文件窗口修改地表草稿，核对三个通道和正式材质样面。

use super::super::super::{StartupScreenshot, click_control, request_screenshot, ui_visible};
use super::sample::{self, Capture, LayerValues, Readback};
use crate::ui::{
    asset_thumbnails::validation_cached_thumbnail,
    file_manager::{FileAction, FileManagerButton, FileManagerState, FileRow},
    file_manager_validation::fixture_focus,
};
use bevy::{prelude::*, tasks::futures::check_ready, ui::InteractionDisabled};
use feathrise_editor_surface_model::{
    SurfacePresetEditorState,
    components::{SurfacePresetButton, SurfaceTextureThumbnail},
    types::{SurfacePresetAction as Action, SurfaceSection, SurfaceTab, SurfaceTextureField},
};
use feathrise_scene_content::SurfaceProjection::{self, Triplanar, WorldXz};
use serde_json::{Value, json};

const TEXTURES: &str = "surface-preset-texture-previews.png";
const TRIPLANAR: &str = "surface-preset-sample-triplanar.png";
const WORLD_XZ: &str = "surface-preset-sample-world-xz.png";
const REPLACED_SOURCE: &str = "surface-preset-sample-replaced-source.png";

pub(super) struct Validation {
    step: Step,
    original: String,
    candidate: String,
    sources: [Option<String>; 3],
    meters: f32,
    capture: Capture,
    triplanar: Option<Readback>,
    world_xz: Option<Readback>,
    replaced_source: Option<Readback>,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Project(SurfaceProjection, u8),
    Selected(SurfaceProjection),
    Textures(u8),
    Open(bool, u8),
    Pick(bool, u8),
    Confirm(bool, u8),
    Applied(bool),
    Screenshot,
    Mapping(u8),
    MappingReady,
}

impl Validation {
    pub(super) fn new(tab: &SurfaceTab) -> Result<Self, String> {
        let descriptor = &tab.draft.descriptor;
        let original = descriptor.base_color_texture_path.clone().ok_or("验收预设缺少基础色源图")?;
        let candidate = descriptor.arm_height_texture_path.clone().filter(|path| path != &original)
            .ok_or("验收预设缺少可选的另一张源图")?;
        let normal = descriptor.normal_texture_path.clone().ok_or("湿泥验收缺少法线源图")?;
        Ok(Self {
            sources: [Some(original.clone()), Some(normal), Some(candidate.clone())],
            original,
            candidate,
            meters: descriptor.tile_meters,
            step: Step::Project(Triplanar, 0),
            capture: Capture::default(),
            triplanar: None,
            world_xz: None,
            replaced_source: None,
        })
    }

    pub(super) fn stage(&self) -> String { format!("预设控件 {:?}", self.step) }

    pub(super) fn proof(&self) -> Value {
        let triplanar = self.triplanar.as_ref().expect("已完成三平面截图");
        let world_xz = self.world_xz.as_ref().expect("已完成世界 XZ 截图");
        let replaced = self.replaced_source.as_ref().expect("已完成更换源图截图");
        json!({ "projection_buttons": ["三平面", "世界 XZ"],
            "chosen_texture": self.candidate, "restored_texture": self.original,
            "texture_preview_screenshot": TEXTURES,
            "material_sample": {
                "sources": self.sources, "tile_meters": self.meters,
                "triplanar": triplanar.proof(), "world_xz": world_xz.proof(),
                "changed_base_color": replaced.proof(),
                "projection_rgb_delta_flat_slope": triplanar.difference(world_xz),
                "source_rgb_delta_flat_slope": world_xz.difference(replaced),
            } })
    }

    pub(super) fn advance(&mut self, world: &mut World, tab_id: u64) -> Result<bool, String> {
        // 自动验收以夹具窗口的焦点事件驱动公共文件窗口，方便原生窗口在后台完成选图。
        fixture_focus(world);
        self.step = match self.step {
            Step::Project(mode, frame) => {
                let Some(button) = surface_button(world, Action::SetProjection(mode)) else { return Ok(false); };
                click(world, button, frame)?.map_or(Step::Selected(mode), |next| Step::Project(mode, next))
            }
            Step::Selected(mode) => {
                let Some(button) = surface_button(world, Action::SetProjection(mode)) else { return Ok(false); };
                let other = if mode == Triplanar { WorldXz } else { Triplanar };
                let Some(other_button) = surface_button(world, Action::SetProjection(other)) else { return Ok(false); };
                let selected_border = BorderColor::all(feathrise_editor_ui::colors::COPPER_BORDER);
                if !world.get::<BorderColor>(button).is_some_and(|border| *border == selected_border)
                    || world.get::<BorderColor>(other_button) == Some(&selected_border)
                {
                    return Ok(false);
                }
                let layer = LayerValues { tile_meters: self.meters, projection: mode.code() as f32 };
                let filename = if mode == Triplanar { TRIPLANAR } else { WORLD_XZ };
                // 两种投影都等湿泥覆盖平地和陡坡，再用前一张湿泥截图比较坡面像素。
                let candidate = sample::Candidate::WetSoil(Some(&self.sources), self.triplanar.as_ref());
                let Some(readback) = self.capture.drive(world, tab_id, layer, candidate, filename)?
                else { return Ok(false); };
                if mode == Triplanar {
                    self.triplanar = Some(readback);
                    Step::Project(WorldXz, 0)
                } else {
                    self.world_xz = Some(readback);
                    Step::Textures(0)
                }
            }
            Step::Textures(frame) => {
                let Some(button) = surface_button(world, Action::Section(SurfaceSection::Textures)) else { return Ok(false); };
                click(world, button, frame)?.map_or(Step::Open(false, 0), Step::Textures)
            }
            Step::Open(restore, frame) => {
                let Some(button) = surface_button(world, Action::ChooseTexture(SurfaceTextureField::BaseColor)) else { return Ok(false); };
                click(world, button, frame)?.map_or(Step::Pick(restore, 0), |next| Step::Open(restore, next))
            }
            Step::Pick(restore, frame) => {
                let Some(id) = picker_window(world, tab_id) else { return Ok(false); };
                let expected = if restore { &self.original } else { &self.candidate };
                let row = world.query::<(Entity, &FileRow)>().iter(world).find_map(|(entity, row)| {
                    (row.window == id && row.path.as_ref().is_some_and(|path| path.ends_with(expected))
                        && ui_visible(world, entity)).then_some(entity)
                });
                let Some(row) = row else { return Ok(false); };
                click(world, row, frame)?.map_or(Step::Confirm(restore, 0), |next| Step::Pick(restore, next))
            }
            Step::Confirm(restore, frame) => {
                let Some(id) = picker_window(world, tab_id) else {
                    if frame > 0 { self.step = Step::Applied(restore); }
                    return Ok(false);
                };
                let button = world.query_filtered::<(Entity, &FileManagerButton), Without<InteractionDisabled>>()
                    .iter(world).find_map(|(entity, button)| {
                        (button.window == Some(id) && button.action == FileAction::ChooseClip
                            && ui_visible(world, entity)).then_some(entity)
                    });
                let Some(button) = button else { return Ok(false); };
                click(world, button, frame)?.map_or(Step::Applied(restore), |next| Step::Confirm(restore, next))
            }
            Step::Applied(restore) => {
                let expected = if restore { &self.original } else { &self.candidate };
                let state = world.resource::<SurfacePresetEditorState>();
                let tab = state.tabs.iter().find(|tab| tab.id == tab_id).ok_or("选图后预设标签意外关闭")?;
                if tab.draft.descriptor.base_color_texture_path.as_ref() != Some(expected) { return Ok(false); }
                // 两个阶段都确认三处为实际烘焙结果；恢复原素材之后再保存截图。
                let count = world.query::<(Entity, &SurfaceTextureThumbnail, &ImageNode)>()
                    .iter(world).filter(|(entity, thumbnail, node)| {
                        ui_visible(world, *entity)
                            && validation_cached_thumbnail(world, &thumbnail.path)
                                .is_some_and(|(handle, _, _)| handle == node.image)
                    }).count();
                if count != 3 { return Ok(false); }
                if restore {
                    if !sample::sources_current(world, tab_id, &self.sources) { return Ok(false); }
                    request_screenshot(world, TEXTURES)?;
                    Step::Screenshot
                } else {
                    // 源图只通过正式选择窗切换。另两个通道须仍为湿泥，并从正式 GPU 图像观察变化。
                    let mut sources = self.sources.clone();
                    sources[0] = Some(self.candidate.clone());
                    let layer = LayerValues { tile_meters: self.meters, projection: WorldXz.code() as f32 };
                    let Some(readback) = self.capture.drive(
                        world, tab_id, layer, sample::Candidate::Bound(&sources, self.world_xz.as_ref()), REPLACED_SOURCE,
                    )?
                    else { return Ok(false); };
                    self.replaced_source = Some(readback);
                    Step::Open(true, 0)
                }
            }
            Step::Screenshot => {
                let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                    .and_then(|mut capture| check_ready(&mut capture.0)) else { return Ok(false); };
                result?;
                world.remove_resource::<StartupScreenshot>();
                Step::Mapping(0)
            }
            Step::Mapping(frame) => {
                let Some(button) = surface_button(world, Action::Section(SurfaceSection::Mapping)) else { return Ok(false); };
                click(world, button, frame)?.map_or(Step::MappingReady, Step::Mapping)
            }
            Step::MappingReady => return Ok(surface_button(world, Action::SetProjection(WorldXz)).is_some()),
        };
        Ok(false)
    }
}

fn surface_button(world: &mut World, action: Action) -> Option<Entity> {
    world.query_filtered::<(Entity, &SurfacePresetButton), Without<InteractionDisabled>>()
        .iter(world).find_map(|(entity, button)| (button.0 == action && ui_visible(world, entity)).then_some(entity))
}

fn picker_window(world: &World, tab: u64) -> Option<u64> {
    let files = world.resource::<FileManagerState>();
    files.windows.iter().find(|window| !window.loading && files.focused == Some(window.id)
        && window.surface_texture_target().is_some_and(|target| target.tab == tab)).map(|window| window.id)
}

fn click(world: &mut World, entity: Entity, frame: u8) -> Result<Option<u8>, String> {
    Ok(click_control(world, entity, frame)?.filter(|next| *next < 3))
}

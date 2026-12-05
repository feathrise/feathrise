//! 分镜只取当前场景的机位构图。离屏相机串行拍摄，真实回读完成后才更新镜头轨。
use super::{preview, *};
use crate::{
    authoring::EditorAuthoringSession,
    components::SceneEditorCamera,
    resources::SceneEditorViewportState,
    ui::asset_thumbnails::{RenderReceipt, ThumbnailViewProbe},
    viewport::{SCENE_EDITOR_BRUSH_RENDER_LAYER, instances},
};
use bevy::{
    camera::{Projection, visibility::RenderLayers},
    render::{
        RenderApp,
        gpu_readback::{ReadbackComplete, ReadbackOnce},
        render_resource::TextureUsages,
    },
    ui::FocusPolicy,
};
use feathrise_cinematic::CameraPose;
use feathrise_editor_ui::animation_timeline::panel::{self, Host, Marker, PanelPresentation, RowId};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

const CARD_WIDTH: f32 = 56.;
// 128 个 BGRA8 像素的行宽是 512 字节，GPU 回读无需去除行填充。
const IMAGE_SIZE: UVec2 = UVec2::new(128, 72);
const CAPTURE_TIMEOUT: f64 = 5.;

#[derive(Component)]
struct StoryboardCard;

#[derive(Component)]
struct StoryboardMarker;

/// 机位移动到其他时刻仍是同一构图，共享一次 GPU 拍摄及纹理。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Shot([u32; 11]);

impl From<CameraPose> for Shot {
    fn from(camera: CameraPose) -> Self {
        let [x, y, z] = camera.pose.translation;
        let [qx, qy, qz, qw] = camera.pose.rotation;
        let [sx, sy, sz] = camera.pose.scale;
        Self([x, y, z, qx, qy, qz, qw, sx, sy, sz, camera.fov_y_degrees].map(f32::to_bits))
    }
}

struct Capture {
    epoch: u64,
    shot: Shot,
    started: f64,
    receipt: Arc<RenderReceipt>,
    request: Option<Entity>,
    pixels: Option<Vec<u8>>,
}

#[derive(Resource, Default)]
struct Storyboard {
    // 场景 ID、实际视口实体、演出代次、场景作者修订共同标识构图来源。
    source: Option<(SceneId, Entity, u64, u64)>,
    epoch: u64,
    camera: Option<(Entity, Handle<Image>)>,
    pending: Option<Capture>,
    // 缓存仅覆盖公共时间轴当前展示的固定行池。None 记录本次失败，避免逐帧重拍。
    images: HashMap<Shot, Option<Handle<Image>>>,
}

fn card() -> impl Bundle {
    (
        StoryboardCard,
        ImageNode::default(),
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            top: px(18),
            ..default()
        },
        FocusPolicy::Pass,
        Pickable { is_hoverable: true, should_block_lower: false },
    )
}

pub(super) fn install(app: &mut App) {
    if app.get_sub_app(RenderApp).is_some() {
        app.init_resource::<Storyboard>().add_systems(
            Update,
            (mount_cards, sync).chain().after(PanelPresentation)
                .after(preview::apply)
                .in_set(crate::SceneEditorSystemSet::Presentation),
        );
    }
}

fn mount_cards(
    mut commands: Commands,
    markers: Query<(Entity, &Host, &Marker), (Changed<Marker>, Without<StoryboardMarker>)>,
) {
    for (entity, host, marker) in &markers {
        if *host == Host::Cinematic && marker.row_id == Some(RowId::Track(Lane::Camera.index())) {
            commands.entity(entity).insert((StoryboardMarker, ZIndex(0))).with_child(card());
        }
    }
}

fn captured(event: On<ReadbackComplete>, mut state: ResMut<Storyboard>) {
    if let Some(work) = state
        .pending
        .as_mut()
        .filter(|work| work.request == Some(event.entity))
    {
        work.pixels = Some(event.data.clone());
    }
}

fn sync(
    mut commands: Commands,
    mut state: ResMut<Storyboard>,
    mut images: ResMut<Assets<Image>>,
    time: Res<Time<Real>>,
    studio: Res<Studio>,
    documents: Res<DocumentState>,
    editor: Res<SceneEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    session: Option<Res<EditorAuthoringSession>>,
    viewport: Option<Res<SceneEditorViewportState>>,
    cameras: Query<(&Camera, &RenderLayers, &Projection), With<SceneEditorCamera>>,
    mut capture_cameras: Query<&mut Camera, Without<SceneEditorCamera>>,
    lanes: Query<&ComputedNode, With<panel::Lane>>,
    mut markers: Query<(&Marker, &Node, &ChildOf, &mut ZIndex), With<StoryboardMarker>>,
    mut cards: Query<(&ChildOf, &mut ImageNode, &mut Node), (With<StoryboardCard>, Without<StoryboardMarker>)>,
    mut visible: Local<HashSet<Shot>>,
) {
    let document = documents
        .current()
        .filter(|_| documents.cinematic_in_scene(&editor, workspace.active_tab));
    let source = document
        .zip(viewport.as_deref())
        .and_then(|(doc, viewport)| {
            let (camera, layers, projection) = cameras.get(viewport.camera).ok()?;
            let scene = current_scene(&editor).filter(|_| camera.is_active)?;
            let revision = session.as_deref().map_or(0, |session| session.revision);
            Some((
                (scene, viewport.camera, doc.generation, revision),
                layers,
                projection,
            ))
        });
    let identity = source.map(|(identity, _, _)| identity);
    let source_changed = state
        .source
        .as_ref()
        .map(|(scene, camera, generation, revision)| (scene, *camera, *generation, *revision))
        != identity;
    if source_changed {
        state.source = identity.map(|(scene, camera, generation, revision)| {
            (scene.clone(), camera, generation, revision)
        });
        state.epoch = state.epoch.wrapping_add(1);
        state.images.clear();
    }
    if state
        .camera
        .as_ref()
        .is_some_and(|(camera, _)| capture_cameras.get(*camera).is_err())
    {
        // 场景清理可以先回收辅助相机。旧回读只结清自己的票据，下一张会重新取得相机。
        state.camera = None;
        state.epoch = state.epoch.wrapping_add(1);
    }
    let now = time.elapsed_secs_f64();
    if let Some(work) = &state.pending {
        let current = work.epoch == state.epoch;
        let expired = now - work.started > CAPTURE_TIMEOUT;
        let readback = work.request.is_none()
            && current
            && !expired
            && work.receipt.ready.load(Ordering::Acquire);
        if (readback || !current || expired)
            && let Some((camera, _)) = &state.camera
            && let Ok(mut view) = capture_cameras.get_mut(*camera)
            && view.is_active
        {
            // 已确认画面提交，冻结目标后再异步回读。相机的计算投影可在下一张复用。
            view.is_active = false;
            commands.entity(*camera).try_remove::<ThumbnailViewProbe>();
        }
        if work.pixels.is_some() || expired || !current && work.request.is_none() {
            let work = state.pending.take().unwrap();
            if let Some(request) = work.request {
                commands.entity(request).try_despawn();
            }
            if current {
                let handle = work.pixels.and_then(|pixels| {
                    if pixels.len() != (IMAGE_SIZE.x * IMAGE_SIZE.y * 4) as usize {
                        return None;
                    }
                    let (_, target) = state.camera.as_ref()?;
                    let mut image = images.get(target)?.clone();
                    image.data = Some(pixels);
                    image.texture_descriptor.usage =
                        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
                    Some(images.add(image))
                });
                state.images.insert(work.shot, handle);
            }
        } else if readback && let Some((_, target)) = &state.camera {
            let entity = commands
                .spawn(ReadbackOnce::texture(target.clone()))
                .observe(captured)
                .id();
            state.pending.as_mut().unwrap().request = Some(entity);
        }
    }
    if source.is_none()
        && state.pending.is_none()
        && let Some((camera, _)) = state.camera.take()
    {
        commands.entity(camera).try_despawn();
    }
    if source.is_none() && !source_changed {
        return;
    }

    let timeline = studio.timeline.as_ref().filter(|_| {
        source.is_some()
            && document.is_some_and(|doc| studio.key.as_ref().is_some_and(|key| key.matches(doc)))
    });
    let selected = studio
        .draft
        .selection
        .filter(|item| matches!(item, Item::Camera(_)));
    visible.clear();
    let mut next = None;
    for (parent, mut image, mut node) in &mut cards {
        let Ok((marker, marker_node, lane, mut order)) = markers.get_mut(parent.parent()) else {
            continue;
        };
        let key = timeline.and_then(|timeline| {
            (marker.row_id == Some(RowId::Track(Lane::Camera.index()))).then_some(())?;
            let marker = timeline.lanes[Lane::Camera.index()].get(marker.index?)?;
            let Item::Camera(index) = marker.item else {
                return None;
            };
            timeline.film.camera.get(index).map(|key| {
                (
                    index,
                    CameraPose {
                        pose: key.pose,
                        fov_y_degrees: key.fov_y_degrees,
                    },
                )
            })
        });
        let handle = key.and_then(|(index, pose)| {
            let shot = Shot::from(pose);
            visible.insert(shot);
            // 密集切点保持原标记命中。缩略图可以重叠，当前选中的构图始终在上方。
            let focused = selected == Some(Item::Camera(index));
            order.set_if_neq(ZIndex(i32::from(focused)));
            match state.images.get(&shot) {
                Some(handle) => handle.as_ref(),
                None => {
                    if focused || next.is_none() {
                        next = Some((shot, pose));
                    }
                    None
                }
            }
        });
        let lane_width = lanes
            .get(lane.parent())
            .ok()
            .map_or(0., |lane| lane.size().x * lane.inverse_scale_factor());
        let display = if handle.is_some() && lane_width > 0. {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let handle = handle.cloned().unwrap_or_default();
        if image.image != handle {
            image.image = handle;
        }
        if display == Display::Flex
            && let Val::Percent(position) = marker_node.left
        {
            // 按镜头时间对齐，首尾靠边向画布内平移，保持完整构图。
            let width = CARD_WIDTH.min(lane_width);
            let x = lane_width * position / 100.;
            let margin = match marker_node.margin.left { Val::Px(value) => value, _ => 0.0 };
            let left = px((x - width * 0.5).clamp(0., lane_width - width) - x - margin);
            if node.left != left {
                node.left = left;
            }
            let height = px(width * 9. / 16.);
            if node.height != height {
                node.height = height;
            }
            if node.width != px(width) {
                node.width = px(width);
            }
        }
    }
    if timeline.is_some() {
        state.images.retain(|shot, _| visible.contains(shot));
    }

    if state.pending.is_none()
        && !studio.previewing
        && let (Some((shot, pose)), Some((_, layers, projection))) = (next, source)
    {
        let layers = layers.clone().without(SCENE_EDITOR_BRUSH_RENDER_LAYER);
        let (camera, target) = state.camera.get_or_insert_with(|| {
            let (camera, target) = instances::spawn_offscreen_camera(
                &mut commands,
                &mut images,
                IMAGE_SIZE,
                layers.clone(),
                true,
            );
            images.get_mut(&target).unwrap().texture_descriptor.usage |= TextureUsages::COPY_SRC;
            (camera, target)
        });
        if let Ok(mut view) = capture_cameras.get_mut(*camera) {
            view.is_active = true;
        }
        let receipt = Arc::new(RenderReceipt::default());
        let (mut transform, mut projection) = (Transform::default(), projection.clone());
        preview::apply_camera(pose, &mut transform, &mut projection);
        commands.entity(*camera).try_insert((
            Name::new("剧情演出分镜相机"),
            ThumbnailViewProbe {
                target: target.clone(),
                receipt: receipt.clone(),
            },
            transform,
            projection,
            layers,
        ));
        state.pending = Some(Capture {
            epoch: state.epoch,
            shot,
            started: now,
            receipt,
            request: None,
            pixels: None,
        });
    }
}

#[cfg(feature = "validation")]
pub(super) fn storyboard_thumbnails(world: &mut World) -> Vec<(usize, Handle<Image>)> {
    let mut cards = world
        .query_filtered::<(&ChildOf, &Node, &ComputedNode, &ImageNode), With<StoryboardCard>>();
    cards
        .iter(world)
        .filter_map(|(parent, node, computed, image)| {
            (node.display != Display::None && !computed.is_empty()).then_some(())?;
            // 验收从当前时间轴 UI 读取实际展示的图片，槽序号只用来标识镜头轨时间顺序。
            let marker = world.get::<Marker>(parent.parent())?;
            Some((marker.index?, image.image.clone()))
        })
        .collect()
}

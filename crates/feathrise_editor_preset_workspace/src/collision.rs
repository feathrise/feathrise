//! 碰撞配置与场景共用的选择器挂载点、删除保护与分帧摆放引用。
//! 场景只借出一个游标访问的记录，磁盘结果与面板状态均由碰撞编辑器持有。
use crate::references::{CHECKS_PER_FRAME, PlacementStep, ReferenceDocuments, ReferenceSession};
use bevy::prelude::*;
use feathrise_editor_scene_model::collision::mesh_collision_enabled;
use feathrise_editor_ui::InteractionButton;
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId, SceneId, ScenePlacementRecord};
use std::{collections::BTreeSet, sync::Arc};

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub enum CollisionStage {
    Input,
    Sources,
    Selector,
    Poll,
}

#[derive(Component, Clone, Copy, Default)]
pub struct OpenCollisionSettings;
#[derive(Component)]
pub struct CloseCollisionSettings;
#[derive(Component)]
pub struct MatrixHorizontalScroll;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ReferenceScope {
    #[default]
    Current,
    All,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub active_scene: Option<SceneId>,
    pub revision: u64,
    pub parked: Arc<()>,
}

impl Snapshot {
    pub fn matches(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.active_scene == other.active_scene
            && Arc::ptr_eq(&self.parked, &other.parked)
    }
}

#[derive(Resource, Default)]
pub struct CollisionWork {
    pub source: Snapshot,
    pub scan: Option<Scan>,
    pub deleting: Option<CollisionLayerId>,
    pub disk_busy: bool,
}

impl CollisionWork {
    pub fn writing(&self) -> bool {
        self.disk_busy || self.scan.is_some()
    }
}

/// 创建与检查器在采用动作时复核，防止正在删除的层通过其他入口重新写入草稿。
#[derive(bevy::ecs::system::SystemParam)]
pub struct LayerSelection<'w> {
    catalog: Option<Res<'w, CollisionCatalog>>,
    work: Option<Res<'w, CollisionWork>>,
}

impl LayerSelection<'_> {
    pub fn available(&self, id: CollisionLayerId) -> bool {
        self.catalog
            .as_ref()
            .map_or(id.is_world(), |c| c.layer(id).is_some())
            && !self
                .work
                .as_ref()
                .is_some_and(|work| work.deleting == Some(id))
    }
}

pub fn reference(record: &ScenePlacementRecord, id: CollisionLayerId) -> bool {
    record.collision_layer == id
        && (!id.is_world()
            || mesh_collision_enabled(&record.asset_target) == Some(true)
            || record.terrain_patch.is_some()
            || record.building_preset_id.is_some())
}

/// 同一对象可在已保存、草稿和历史中分别出现，来源参与排序及去重。
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ReferenceRow {
    pub scene: String,
    /// 未命名摆放和院落成员直接以稳定 ID 作为显示名称。
    pub object: String,
    pub object_id: Option<String>,
    pub source: &'static str,
}

pub fn row(scene: &str, record: &ScenePlacementRecord, source: &'static str) -> ReferenceRow {
    ReferenceRow {
        scene: scene.into(),
        object: record.editor.name.trim().into(),
        object_id: Some(record.id.clone()),
        source,
    }
}

pub struct Scan {
    pub id: CollisionLayerId,
    pub delete: bool,
    pub scope: ReferenceScope,
    pub source: Snapshot,
    pub rows: BTreeSet<ReferenceRow>,
    pub result: Option<Result<(), String>>,
    parked: Option<SceneId>,
    index: usize,
    snapshot: usize,
}

impl Scan {
    pub fn new(
        id: CollisionLayerId,
        scope: ReferenceScope,
        delete: bool,
        source: &Snapshot,
    ) -> Self {
        Self {
            id,
            delete,
            // 删除必须核对所有场景，包括停放的草稿和可撤销的历史。
            scope: if delete { ReferenceScope::All } else { scope },
            source: source.clone(),
            rows: default(),
            result: None,
            parked: None,
            index: 0,
            snapshot: 0,
        }
    }

    pub fn advance(
        &mut self,
        active: &dyn ReferenceSession,
        docs: &dyn ReferenceDocuments,
        current: &Snapshot,
    ) -> Result<bool, String> {
        if !self.source.matches(current) || docs.changing() {
            return Err("场景草稿已变化，请重新检查引用".into());
        }
        for _ in 0..CHECKS_PER_FRAME {
            let session = match &self.parked {
                None => active,
                Some(id) => docs.session(id).ok_or("场景标签已变化，请重新检查引用")?,
            };
            let step = session.placement(self.index, self.snapshot, !self.id.is_world());
            match step {
                PlacementStep::Draft(record) | PlacementStep::History(record) => {
                    let history = matches!(step, PlacementStep::History(_));
                    if reference(record, self.id) {
                        let (scene, _) = session.scene().ok_or("场景草稿已关闭，请重新检查引用")?;
                        self.rows.insert(row(
                            scene,
                            record,
                            if history {
                                "撤销历史"
                            } else {
                                "打开的草稿"
                            },
                        ));
                    }
                    if history {
                        self.snapshot += 1;
                    } else {
                        self.index += 1;
                    }
                }
                PlacementStep::NextCommand => {
                    self.index += 1;
                    self.snapshot = 0;
                }
                PlacementStep::End => {
                    if self.scope == ReferenceScope::Current {
                        return Ok(true);
                    }
                    self.parked = docs.next_scene(self.parked.as_ref());
                    if self.parked.is_none() {
                        return Ok(true);
                    }
                    self.index = 0;
                    self.snapshot = 0;
                }
            }
        }
        Ok(false)
    }
}

#[derive(Resource, Default)]
pub struct LayerTargets {
    pub creation: Option<CollisionLayerId>,
    pub inspector: Option<CollisionLayerId>,
}

#[derive(Component, Clone, Copy, Default, Eq, PartialEq)]
pub enum Location {
    #[default]
    Creation,
    Inspector,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Menu {
    Layer(Location),
    Response(CollisionLayerId, CollisionLayerId),
}
#[derive(Component, Clone, Copy)]
pub struct ToggleMenu(pub Menu);
#[derive(Component, Clone, Copy)]
pub struct DismissMenu;
#[derive(Component, Clone, Copy)]
pub struct Choose(pub Location, pub CollisionLayerId);
#[derive(Component, Clone, Copy)]
pub struct Choices(pub Location);
#[derive(Component, Clone, Copy)]
pub struct Caption(pub Location);
/// 创建和属性面板都让开关与层选择共用一行。展开的选项留在下拉按钮下方。
pub fn selector_row(location: Location, toggle: impl Scene) -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), align_items: AlignItems::FlexStart,
            column_gap: px(4), flex_shrink: 0.0 }
        Children [
            Node { width: px(74), flex_shrink: 0.0 } Children [@toggle]--
            @control(location)
        ]
    }
}

fn control(location: Location) -> impl Scene {
    bsn! { ~{location} Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0),
        flex_direction: FlexDirection::Column, row_gap: px(2) }
    Children [
        InteractionButton ~{ToggleMenu(Menu::Layer(location))} Node { height: px(26), align_items: AlignItems::Center,
            column_gap: px(4), padding: UiRect::horizontal(px(6)) }
        BackgroundColor(feathrise_editor_ui::colors::BUTTON_DEV_SMALL_NORMAL)
        Children [
            ~{Caption(location)} Text("碰撞层") TextLayout::no_wrap() Pickable::IGNORE
            TextFont { font: bevy::text::FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)), font_size: px(13) }
            Node { flex_shrink: 1.0, min_width: px(0), overflow: Overflow::clip() }--
            Text("▼") TextLayout::no_wrap() Pickable::IGNORE
            TextFont { font: bevy::text::FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(feathrise_editor_core::FONT_PATH)), font_size: px(11) }
            Node { flex_shrink: 0.0 }
        ]--
        ~{Choices(location)} Node { display: Display::None, flex_direction: FlexDirection::Column, row_gap: px(2) }
    ] }
}

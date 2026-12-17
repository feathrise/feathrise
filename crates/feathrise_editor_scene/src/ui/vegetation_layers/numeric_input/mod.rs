//! 植被作者图层连续参数的公共数值框接线。
//!
//! 【功能设计】左键拖动只更新当前草稿中的轻量参数与面板文字，松开时才压入一条
//! `VegetationAuthoringChanged`并启动一次single-flight编译；右键只修改本字段灵敏度，
//! 左键单击进入精确输入。拖动目标始终冻结场景、图层和组的稳定ID。

use bevy::prelude::*; // 业务marker、资源和BSN槽位使用Bevy ECS类型。
use feathrise_scene_content::SceneVegetationAuthorGroupMode; // 组容量和覆盖阈值按正式组规则决定可用性。
use feathrise_editor_core::SceneEditorScrubField; // 强类型键保证五份持久倍率不串槽。
use feathrise_editor_ui::{
    NumericInputScrubConfig, NumericInputSpec, NumericProperty, NumericValue,
}; // 公共控件负责手势、规范化、精确输入和灵敏度消息。

mod scene; // 固定槽位与开箱即用公共控件子树。
mod systems; // 精确输入、拖动事务、灵敏度和Presentation同步。
mod transaction; // 稳定目标解析与完整前后快照收口。

pub(crate) use scene::vegetation_numeric_slots; // 静态植被面板嵌入五行槽位。
pub(crate) use systems::{
    apply_vegetation_numeric_scrub, handle_vegetation_numeric_input,
    setup_vegetation_numeric_inputs, sync_vegetation_numeric_inputs,
}; // 插件分别挂到Input与Presentation阶段。

/// 五个字段共享一套输入基础设施，但业务值域、显示单位和规则相关性保持独立。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum VegetationNumericKind {
    #[default]
    Priority, // 有符号整数优先级。
    Weight,                // 正数竞争权重。
    OpacityPercent,        // 图层归一化透明度的百分比显示。
    GroupCapacityPercent,  // 共享容量组的百分比总容量。
    ClaimThresholdPercent, // 高优先级覆盖组的百分比认领阈值。
}

impl VegetationNumericKind {
    /// 公共字段左侧的稳定短标签。
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Priority => "优先级",
            Self::Weight => "权重",
            Self::OpacityPercent => "透明度",
            Self::GroupCapacityPercent => "组容量",
            Self::ClaimThresholdPercent => "覆盖阈值",
        }
    }

    /// 优先级保留完整有符号整数精度；其他字段的键盘和拖动共用一份范围与步长。
    fn property(self) -> NumericProperty<'static> {
        match self {
            Self::Priority => NumericProperty::new(
                self.label(), "",
                NumericInputSpec::i32().with_min(NumericValue::I32(i32::MIN))
                    .with_max(NumericValue::I32(i32::MAX)).with_step_buttons(false)
                    .with_replace_on_first_key(true),
                NumericInputScrubConfig::linear(0.25, 1.0, i32::MIN as f32, i32::MAX as f32, 1.0),
            ),
            Self::Weight => NumericProperty::exponential(self.label(), "", 2, (0.05, 16.0), 0.05),
            Self::OpacityPercent | Self::GroupCapacityPercent | Self::ClaimThresholdPercent =>
                NumericProperty::linear(self.label(), "%", 0, (0.0, 100.0), 1.0, 1.0),
        }
    }

    fn initial_value(self) -> NumericValue {
        match self {
            Self::Priority => NumericValue::I32(0),
            Self::Weight => NumericValue::F32(1.0),
            Self::OpacityPercent | Self::GroupCapacityPercent | Self::ClaimThresholdPercent => NumericValue::F32(0.0),
        }
    }

    /// 返回统一设置表中的稳定字段键。
    const fn scrub_field(self) -> SceneEditorScrubField {
        match self {
            Self::Priority => SceneEditorScrubField::VegetationPriority,
            Self::Weight => SceneEditorScrubField::VegetationWeight,
            Self::OpacityPercent => SceneEditorScrubField::VegetationOpacity,
            Self::GroupCapacityPercent => SceneEditorScrubField::VegetationGroupCapacity,
            Self::ClaimThresholdPercent => SceneEditorScrubField::VegetationClaimThreshold,
        }
    }

    /// 只有与当前组规则直接相关的共享参数才允许编辑。
    pub(super) const fn relevant_for_group(self, mode: SceneVegetationAuthorGroupMode) -> bool {
        match self {
            Self::GroupCapacityPercent => {
                matches!(mode, SceneVegetationAuthorGroupMode::WeightedPartition)
            }
            Self::ClaimThresholdPercent => {
                matches!(mode, SceneVegetationAuthorGroupMode::PriorityOverride)
            }
            Self::Priority | Self::Weight | Self::OpacityPercent => true,
        }
    }
}

/// 每个动态公共输入根携带稳定字段身份，消息无需按实体名称反查。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VegetationNumericInput(pub(crate) VegetationNumericKind);

/// BSN只创建固定空槽，公共控件在Added帧一次生成完整子树。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct VegetationNumericInputSlot(pub(crate) VegetationNumericKind);

/// 字符焦点与唯一左拖事务共享一个业务资源，稳定帧不分配。
#[derive(Resource, Default)]
pub(crate) struct VegetationNumericInputState {
    focus: Option<transaction::VegetationNumericFocus>, // 左键单击精确输入冻结的作者身份。
    scrub: Option<transaction::VegetationNumericScrub>, // 左拖第一次真实变化后建立的前后快照。
    aborted_scrub: Option<(Entity, VegetationNumericKind)>, // 异常回滚后拒绝同一次物理拖动的后续Changed直到松键。
}

impl VegetationNumericInputState {
    /// 异常回滚已结束作者事务，但共享 UI 控件仍可能继续发布同一次按住期间的Changed。
    fn abort_scrub_until_release(
        &mut self,                   // 唯一植被专业输入状态。
        entity: Entity,              // 当前仍被物理捕获的公共根。
        kind: VegetationNumericKind, // 五个字段的松键不能互相清除拒绝门。
    ) {
        self.aborted_scrub = Some((entity, kind)); // 只冻结Copy身份，不保留作者快照或R8 Arc。
    }

    /// 共享 UI 控件全局只有一个专业拖动，拒绝门存在时所有后续Changed都应丢弃。
    const fn scrub_is_aborted(&self) -> bool {
        self.aborted_scrub.is_some() // 防止回滚后的下一帧重新begin并覆盖外部作者结果。
    }

    /// 对应Scrub Committed只释放拒绝门，旧作者事务已经完成回滚。
    fn release_aborted_scrub(
        &mut self,                   // 唯一植被专业输入状态。
        entity: Entity,              // 必须与异常时物理捕获根一致。
        kind: VegetationNumericKind, // 稳定字段身份也必须一致。
    ) -> bool {
        if self.aborted_scrub != Some((entity, kind)) {
            return false; // 其他字段或根的提交继续走自己的正常路径。
        }
        self.aborted_scrub = None; // 当前按住周期结束，下一次独立按下可以建立新事务。
        true
    }
}

#[cfg(test)]
mod sensitivity_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_editor_core::EditorSettings;

    #[test]
    fn unchanged_vegetation_sensitivities_do_not_request_a_settings_write() {
        let mut world = World::new();
        world.init_resource::<EditorSettings>();
        world.run_system_once(|mut settings: ResMut<EditorSettings>| {
            for kind in [
                VegetationNumericKind::Priority, VegetationNumericKind::Weight, VegetationNumericKind::OpacityPercent,
                VegetationNumericKind::GroupCapacityPercent, VegetationNumericKind::ClaimThresholdPercent,
            ] {
                let key = kind.scrub_field();
                assert!(!NumericProperty::commit_sensitivity(&mut settings, key, 1.0));
                assert!(NumericProperty::commit_sensitivity(&mut settings, key, 2.0));
                assert_eq!(kind.property().with_sensitivity(&settings, key).scrub.sensitivity, 2.0);
            }
        }).unwrap();
    }
}

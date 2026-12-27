//! 双手剑的主握把来自来源动作，副握把来自目标角色本帧限位后的实际持剑姿势。
use super::*;

pub(super) struct Hands {
    source: Limb,
    primary: Limb,
    secondary: Option<Limb>,
    grip: Grip,
}

impl Hands {
    pub(super) fn bind(
        mapping: &Mapping,
        roles: [&Roles; 2],
        weapon: &AnimationDocument,
        grip_node: usize,
    ) -> Result<Self, String> {
        // 作者选中的具体节点必须属于实际装配场景，不能误用另一场景的同名握把。
        let scene = weapon.scene_node_indices();
        if !scene.contains(&grip_node)
            || weapon
                .nodes
                .get(grip_node)
                .is_none_or(|n| n.name != sockets::GRIP)
        {
            return Err("请在武器的 Scene0 中选择 Socket_Grip".into());
        }
        let rest = RestFrame::new(&weapon.nodes);
        let grip = Grip::read(
            scene
                .into_iter()
                .map(|i| (weapon.nodes[i].name.as_str(), rest.world[i])),
        )?;
        let right = |rig: &Skeleton, names: &Roles| {
            Limb::bind(
                rig,
                [names["RightArm"], names["RightForeArm"], names["RightHand"]],
                Some(sockets::RIGHT_HAND),
            )
        };
        let source = right(&mapping.source, roles[0])?;
        let primary = right(&mapping.target, roles[1])?;
        let secondary = if grip.off_hand(Mat4::IDENTITY)?.is_some() {
            let names = roles[1];
            Some(Limb::bind(
                &mapping.target,
                [names["LeftArm"], names["LeftForeArm"], names["LeftHand"]],
                Some(sockets::LEFT_HAND),
            )?)
        } else {
            None
        };
        Ok(Self {
            source,
            primary,
            secondary,
            grip,
        })
    }

    pub(super) fn tips(&self, source: bool) -> [Option<usize>; 2] {
        if source {
            [Some(self.source.tip), None]
        } else {
            [
                Some(self.primary.tip),
                self.secondary.as_ref().map(|arm| arm.tip),
            ]
        }
    }

    pub(super) fn apply(
        &self,
        original: &RestFrame,
        axes: &MotionAxes,
        work: &mut Work,
    ) -> Result<Vec3, String> {
        let current = axes
            .target
            .model_at(|i| work.pose.local[i])?
            .w_axis
            .truncate();
        let relative = original.position(self.source.tip) - original.position(axes.source.hips);
        // 脚底校正会改变髋高。两版分别以当时的髋为原点，避免把整身位移误计为手掌偏差。
        let offset = axes.facing * relative * axes.scale_ratio;
        let desired = current + offset;
        let before = work.pose.world[self.primary.tip];
        // 双端都有显式掌心才互传该坐标系。旧角色沿用 P14 校正后的腕轴。
        let orientation = if self.source.tip != self.source.joints[2]
            && self.primary.tip != self.primary.joints[2]
        {
            axes.facing * rotation_of(original.world[self.source.tip])?
        } else {
            rotation_of(before)?
        };
        let goal = Transform::from_translation(desired).with_rotation(orientation.normalize());
        let primary = work.solve(&self.primary, goal, Some("主手"))?;
        if let Some(secondary) = &self.secondary {
            let target = self.grip.off_hand(primary.after)?.ok_or("副握把已失效")?;
            work.solve(secondary, target, Some("副手"))?;
        }
        Ok(offset)
    }

    /// 弹簧可能移动腕骨或其祖先。两版分别按各自的最终髋、主掌和剑位复量。
    pub(super) fn observe(
        &self,
        sample: &mut Measured,
        axes: &MotionAxes,
        offset: Vec3,
    ) -> Result<(), String> {
        let hips = axes.target.model_at(|i| sample.after[i])?.w_axis.truncate();
        let before = sample.before[self.primary.tip];
        let after = self.primary.mount(sample.after)?;
        let baseline = sample.before[axes.target.hips].w_axis.truncate() + offset;
        let residual = after.w_axis.truncate().distance(hips + offset);
        sample.residual(self.primary.tip, residual);
        sample
            .report
            .primary
            .get_or_insert_default()
            .observe(before.w_axis.truncate().distance(baseline), residual);
        if let Some(secondary) = &self.secondary {
            let grip = |p| -> Result<Vec3, String> {
                Ok(self.grip.off_hand(p)?.ok_or("副握把已失效")?.translation)
            };
            let before = sample.before[secondary.tip]
                .w_axis
                .truncate()
                .distance(grip(before)?);
            let residual = secondary
                .mount(sample.after)?
                .w_axis
                .truncate()
                .distance(grip(after)?);
            sample.residual(secondary.tip, residual);
            sample
                .report
                .secondary
                .get_or_insert_default()
                .observe(before, residual);
        }
        Ok(())
    }
}

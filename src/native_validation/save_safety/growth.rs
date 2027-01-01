//! 同一作者会话反复撤回、重做第二个立方体。首个立方体一直未保存，不能在循环中退役草稿。
//! 只在新修订已落副本、原相机再获两次提交后取稳定段。系统进程与显存样本由外部按时间对照。
use bevy::prelude::*;
use feathrise_editor_scene::{
    recovery::validation::{self as drafts, Checkpoint},
    standalone::{self, embedded_validation as author, validation_fixture::save_drafts},
};
use feathrise_editor_scene_model::viewport::SceneEditorViewportState;
use feathrise_runtime::project::poll_camera_readiness;
use serde_json::{Value, json};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// 20 秒空闲对照两次、持续跨越 30 秒写入周期、10 轮各等两秒静止并取 6 秒稳定段，另留异步收口时间。
pub(super) const TIMEOUT: Duration = Duration::from_secs(360);
const ROUNDS: u64 = 10;
const SECOND: [f32; 3] = [-5., 1., -2.];

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Section { Warm, Before, Continuous, Round(u64), After }

#[derive(Debug)]
pub(super) struct Run {
    pub windows: Vec<Value>,
    section: Section,
    base: Value,
    extra: Option<String>,
    revision: u64,
    button: Option<Entity>,
    pending: bool,
    added: bool,
    actions: usize,
    gap: Duration,
    last_edit: Instant,
    started: Instant,
    start_ms: u64,
    stable: Option<(Instant, u64, Checkpoint)>,
    previous: Checkpoint,
    periodic: Option<(Checkpoint, usize, u64)>,
}

impl Run {
    pub fn start(world: &mut World, base: Value) -> Result<Option<Self>, String> {
        let Some(previous) = drafts::checkpoint(world)?.filter(|p| p.current) else { return Ok(None) };
        if standalone::saved_play_blocker(world).is_some() { return Ok(None); }
        let revision = author::probe(world)?.revision;
        author::request_cuboid(world, SECOND)?;
        let started = Instant::now();
        Ok(Some(Self {
            windows: Vec::new(), section: Section::Warm, base, extra: None, revision, button: None,
            pending: true, added: false, actions: 0, gap: Duration::ZERO, last_edit: started, started,
            start_ms: now_ms(), stable: None, previous, periodic: None,
        }))
    }

    // 一次点击只接受一次有版本变化的真实历史交接，不以时间替代采用回执。
    fn observe_edit(&mut self, world: &World) -> Result<bool, String> {
        let current = author::probe(world)?;
        if current.revision == self.revision { return Ok(!self.pending); }
        let initial = &self.base["scene"];
        let add = !self.added;
        let split = current.placements.len().checked_sub(usize::from(add)).ok_or("丢失原摆放")?;
        if !self.pending || !current.dirty || initial["save_sequence"] != current.save_sequence
            || current.undo_len != 1 + usize::from(add) || current.redo_len != usize::from(!add)
            || json!(&current.placements[..split]) != initial["placements"] {
            return Err(format!("连续操作意外改动文档、历史或保存点：{current:?}"));
        }
        if add {
            let item = &current.placements[split];
            if item.translation != SECOND || current.last_added_id.as_ref() != Some(&item.id)
                || self.extra.get_or_insert_with(|| item.id.clone()) != &item.id {
                return Err("重做未找回同一试验摆放".into());
            }
        }
        self.pending = false;
        self.added = add;
        self.revision = current.revision;
        self.actions += 1;
        self.gap = self.gap.max(self.last_edit.elapsed());
        self.last_edit = Instant::now();
        Ok(true)
    }

    pub fn advance(&mut self, world: &mut World) -> Result<bool, String> {
        if let Some(button) = self.button.take() { author::release_pulse(world, button); }
        if !self.observe_edit(world)? || !standalone::preview_ready_for(world, "M1-SAMPLE") {
            self.stable = None;
            return Ok(false);
        }
        let checkpoint = drafts::checkpoint(world)?;
        let cycle = match self.section {
            Section::Warm => self.actions < 6,
            Section::Before | Section::After => false,
            Section::Continuous => {
                if self.gap >= Duration::from_secs(2) {
                    return Err("持续编辑中断超过静止阈值，不能作为周期写入证据".into());
                }
                if let Some(p) = checkpoint && p.captured != self.previous.captured && self.periodic.is_none() {
                    if self.last_edit.elapsed() >= Duration::from_secs(2) {
                        return Err("长时间无新动作，不能把静止写入当成持续编辑的进度点".into());
                    }
                    self.periodic = Some((p, self.actions, now_ms()));
                }
                // 必须在观察到周期进度点后继续实际操作，再等末次修订独立落盘。
                self.started.elapsed() < Duration::from_secs(33)
                    || self.periodic.is_none_or(|(_, count, _)| self.actions <= count)
            }
            Section::Round(_) => self.actions < 6,
        };
        if cycle || self.added {
            if self.last_edit.elapsed() >= Duration::from_millis(220) && standalone::saved_play_blocker(world).is_none() {
                self.button = save_drafts::pulse_scene_history(world, !self.added)?;
                self.pending = self.button.is_some();
            }
            return Ok(false);
        }
        let Some(point) = checkpoint.filter(|p| p.current) else {
            self.stable = None;
            return Ok(false);
        };
        let idle = matches!(self.section, Section::Before | Section::After);
        if (point.captured == self.previous.captured) != idle || point.glb != self.previous.glb || point.text != self.previous.text {
            return Err(format!("同状态对照期间副本未换代或发生额外写入：{:?} → {point:?}", self.previous));
        }
        let camera = world.resource::<SceneEditorViewportState>().camera;
        let (ready, render) = poll_camera_readiness(world, 100 + self.windows.len() as u64, camera);
        if !ready { self.stable = None; return Ok(false); }
        let (stable, start, frozen) = *self.stable.get_or_insert_with(|| (Instant::now(), now_ms(), point));
        if frozen != point { return Err("静止窗口内同一作者修订重复写入".into()); }
        let secs = if idle { 20 } else if self.section == Section::Continuous { 0 } else { 6 };
        if stable.elapsed() < Duration::from_secs(secs) { return Ok(false); }
        let current = save_drafts::observe(world)?;
        if current["glb"] != self.base["glb"] || current["text"] != self.base["text"]
            || current["scene"]["same_session"] != true
            || current["scene"]["recovery"]["author"]["placements"] != self.base["scene"]["recovery"]["author"]["placements"] {
            return Err("稳定段未返回同一套摆放、模型或文本草稿".into());
        }
        let (phase, next) = match self.section {
            Section::Warm => ("warmup", Section::Before),
            Section::Before => ("idle-before", Section::Continuous),
            Section::Continuous => ("continuous", Section::Round(1)),
            Section::Round(i) => ("round", if i < ROUNDS { Section::Round(i + 1) } else { Section::After }),
            Section::After => ("idle-after", Section::After),
        };
        let mut row = json!({
            "phase":phase, "start_ms":if idle || phase == "round" { start } else { self.start_ms },
            "end_ms":now_ms(), "actions":self.actions, "max_gap_ms":self.gap.as_millis() as u64,
            "revision":self.revision, "checkpoint":point, "render":render,
            "assets":{"mesh":world.resource::<Assets<Mesh>>().len(),"image":world.resource::<Assets<Image>>().len(),
                "material":world.resource::<Assets<StandardMaterial>>().len()}
        });
        if let Section::Round(i) = self.section { row["round"] = json!(i); }
        if let Some((periodic, actions, observed)) = self.periodic.take() {
            // 停笔后等待最后一份副本与相机的时间不属于持续输入样本。
            row["end_ms"] = json!(self.start_ms + self.last_edit.duration_since(self.started).as_millis() as u64);
            row["periodic_ms"] = json!(observed);
            row["periodic"] = json!(periodic);
            row["periodic_actions"] = json!(actions);
        }
        self.windows.push(row);
        if self.section == Section::After { return Ok(true); }
        self.section = next;
        self.previous = point;
        self.stable = None;
        self.actions = 0;
        self.started = Instant::now();
        self.start_ms = now_ms();
        self.gap = Duration::ZERO;
        self.last_edit = self.started;
        Ok(false)
    }
}

pub(super) fn verify(proof: &Value, first: &Value) -> Result<(), String> {
    let rows = proof["windows"].as_array().ok_or("缺少本轮资源观测窗口")?;
    if proof["launch"] != first["launch"] || first["launch"]["steady"] != true || rows.len() != ROUNDS as usize + 4
        || rows[2]["periodic"]["captured"].is_null()
        || rows[2]["periodic"]["captured"] == rows[1]["checkpoint"]["captured"]
        || rows[2]["periodic"]["captured"] == rows[2]["checkpoint"]["captured"]
        || rows[2]["max_gap_ms"].as_u64().is_none_or(|ms| ms >= 2000)
        || !matches!((rows[2]["start_ms"].as_u64(), rows[2]["periodic_ms"].as_u64(), rows[2]["end_ms"].as_u64()),
            (Some(start), Some(point), Some(end)) if start < point && point < end && end - start > 30000)
        || !matches!((rows[2]["periodic_actions"].as_u64(), rows[2]["actions"].as_u64()),
            (Some(at), Some(total)) if at > 0 && at < total)
        || rows.last().unwrap()["revision"] != first["current"]["scene"]["revision"] {
        return Err("持续操作报告与作者进程或退出状态不符".into());
    }
    for (i, row) in rows.iter().enumerate() {
        let phase = match i { 0 => "warmup", 1 => "idle-before", 2 => "continuous",
            n if n + 1 == rows.len() => "idle-after", _ => "round" };
        let idle = phase.starts_with("idle");
        if row["phase"] != phase || row["render"]["ready"] != true || row["render"]["ticket"] != 100 + i as u64
            || ["camera", "size", "camera_world", "clip_from_view"].iter()
                .any(|key| row["render"][*key].is_null() || row["render"][*key] != rows[0]["render"][*key])
            || row["checkpoint"]["current"] != true || (row["actions"] == 0) != idle
            || (phase == "round" && (row["round"] != i - 2 || row["actions"] != 6))
            || (i > 0 && (rows[i-1]["checkpoint"]["captured"] == row["checkpoint"]["captured"]) != idle)
        { return Err(format!("连续操作第 {} 段缺少对应的编辑或空闲对照", i+1)); }
    }
    Ok(())
}

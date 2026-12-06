//! 在独占窗口操作顶部构建菜单，验证当前工程保存源码时的自动编译。

use super::{driver, evidence, resources::Plan};
use crate::{
    code_iteration::{CodeIterationPhase, CodeIterationState, resources::CodeIterationRuntime},
    viewport_mode::{AutoCompileOnSave, auto_compile_menu_option, auto_compile_menu_toggle},
};
use bevy::{prelude::*, tasks::{IoTaskPool, Task, futures::check_ready}};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) const SOURCE: &str = "src/auto_compile_probe.rs";
pub(super) const SOURCE_INITIAL: &str = "// 自动编译验收初始版本\n";
const SOURCE_OFF: &str = "// 未勾选时保存\n";
pub(super) const SOURCE_ON: &str = "// 开启后再次保存\n";

pub(super) fn selected() -> bool {
    std::env::var_os("FEATHRISE_CODE_ITERATION_AUTO_COMPILE").is_some_and(|value| value == "1")
}

#[derive(Debug, Default)]
enum Step { #[default] Open, Menu, Paused, Checked, Building, Complete }

#[derive(Default)]
pub(super) struct Check {
    step: Step,
    pub reopening: bool,
    generation: u64,
    task: Option<Task<Result<(), String>>>,
    quiet_since: Option<Instant>,
}

impl Check {
    pub(super) fn new(reopening: bool) -> Self { Self { reopening, ..Default::default() } }
    pub(super) fn report(&self) -> Value { json!({"step":format!("{:?}", self.step),"reopening":self.reopening}) }

    pub(super) fn advance(&mut self, world: &mut World, plan: &mut Plan) -> Result<bool, String> {
        use Step::{Open, Menu, Paused, Checked, Building, Complete};
        let game = world.resource::<crate::embedded_viewport::EmbeddedStatus>();
        if game.starts != 0 || game.active { return Err("自动编译开关验收应始终留在编辑器3D".into()); }
        let enabled = world.resource::<AutoCompileOnSave>().0;
        let code = world.resource::<CodeIterationState>();
        let phase = code.phase;
        let active = code.generation;
        let backend = world.non_send::<CodeIterationRuntime>().backend.as_ref().ok_or("缺少原源码监听后台")?;
        let current = backend.current_generation();
        let building = crate::build_process::project_build_active();
        match self.step {
            Open => {
                if !driver::primary_window_focused(world) { return Ok(false); }
                let Some(button) = auto_compile_menu_toggle(world) else { return Ok(false); };
                if enabled != self.reopening {
                    return Err(format!("窗口打开时自动编译状态错误，期望 {}，实际 {enabled}", self.reopening));
                }
                driver::pulse(world, plan, button);
                self.step = Menu;
            }
            Menu if enabled == self.reopening && auto_compile_menu_option(world, enabled).is_some() => {
                if phase != CodeIterationPhase::Watching || building {
                    return Err("打开工程或展示构建菜单时意外启动自动编译".into());
                }
                let image = if self.reopening { "auto-compile-reopened.png" } else { "auto-compile-off.png" };
                // 等实际窗口着色和源码监听去抖完成，再采菜单和重开状态。
                if !self.settled() || !evidence::screenshot(world, plan, image)? { return Ok(false); }
                if self.reopening {
                    record(plan, "reopened_project_menu_still_checked", current);
                    self.step = Complete;
                    return Ok(true);
                }
                record(plan, "build_menu_default_unchecked", current);
                self.quiet_since = None;
                self.generation = current;
                self.task = Some(save(plan, SOURCE_OFF));
                self.step = Paused;
            }
            Paused => {
                if enabled || phase != CodeIterationPhase::Watching || building {
                    return Err(format!("默认关闭期间保存源码意外触发代码状态 {phase:?}"));
                }
                if !self.task_ready()? || current <= self.generation || active != current { return Ok(false); }
                if !self.settled() || !driver::primary_window_focused(world) { return Ok(false); }
                if crate::code_iteration::export_blocker(world).is_some() {
                    return Err("自动编译关闭时导出源码租约失效".into());
                }
                let Some(button) = auto_compile_menu_option(world, false) else { return Ok(false); };
                record(plan, "saved_while_unchecked_without_build", current);
                driver::pulse(world, plan, button);
                self.quiet_since = None;
                self.step = Checked;
            }
            Checked => {
                if phase != CodeIterationPhase::Watching || building {
                    return Err("勾选时意外补编译关闭期间的源码".into());
                }
                // 同一菜单保持展开，并由生产代码把已完成布局的选项更新为勾选。
                if !self.settled() { return Ok(false); }
                if !enabled || auto_compile_menu_option(world, true).is_none() {
                    return Err("勾选后顶部菜单未保持展开或未显示已勾选".into());
                }
                if !evidence::screenshot(world, plan, "auto-compile-on.png")? { return Ok(false); }
                record(plan, "enabled_without_replaying_previous_save", current);
                self.generation = current;
                self.task = Some(save(plan, SOURCE_ON));
                self.step = Building;
            }
            Building => {
                if !self.task_ready()? || active <= self.generation { return Ok(false); }
                if phase == CodeIterationPhase::Failed {
                    return Err(world.resource::<CodeIterationState>().status.clone());
                }
                if phase == CodeIterationPhase::Ready || phase == CodeIterationPhase::Building && building {
                    record(plan, "next_save_started_actual_compiler", active);
                    self.step = Complete;
                    return Ok(true);
                }
            }
            _ => (),
        }
        Ok(false)
    }

    fn settled(&mut self) -> bool {
        self.quiet_since.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(1100)
    }

    fn task_ready(&mut self) -> Result<bool, String> {
        let Some(task) = self.task.as_mut() else { return Ok(true); };
        let Some(result) = check_ready(task) else { return Ok(false); };
        self.task = None;
        result?;
        Ok(true)
    }
}

fn save(plan: &Plan, content: &'static str) -> Task<Result<(), String>> {
    let file = plan.project.root.join(SOURCE);
    IoTaskPool::get().spawn(async move {
        std::fs::write(file, content).map_err(|error| error.to_string())
    })
}

fn record(plan: &mut Plan, stage: &str, generation: u64) {
    plan.steps.push(json!({"stage":stage,"generation":generation}));
    println!("FEATHRISE_CODE_ITERATION_VALIDATION_STEP {stage}");
}

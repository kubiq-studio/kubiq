//! The new-mission dialog's own state.
//!
//! One draft, one composed action: `Message::CreateMission` carrying a
//! [`kubiq_proto::mission::NewMission`]. Nothing here sends a message; that is
//! `AppState::start_new_mission`'s job, in `app/new_mission.rs`. This module only holds what was
//! typed and turns it into the message body.
//!
//! **The host does everything else** — creating the parent task, writing the brief onto it, saving
//! the initial plan as revision one and launching the planner. The dialog collects.

use kubiq_proto::ids::{ProjectId, TaskId};
use kubiq_proto::mission::{Driver, InitialPlan, MissionSettings, MissionWorkspace, NewMission};

/// Where the initial plan comes from: nothing, a file picked through the attachment picker, or
/// text pasted straight in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PlanSource {
    #[default]
    None,
    /// An attachment target: a project-relative path or `kb:{source}:{path}`.
    File(String),
    /// The text typed or pasted into the dialog's plan textarea.
    Paste,
}

/// Every answer the dialog holds, while it is up.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NewMissionForm {
    /// The project the mission is created in, where the dialog draws its **Project** row: opened
    /// on the Control screen, or with no active project. `None` is the active project, and no row.
    pub project: Option<ProjectId>,
    pub title: String,
    /// The **requirements**, in markdown — the parent task's `description`.
    pub description: String,
    /// Project paths and `kb:` addresses, exactly as a task's own attachment list holds them.
    pub attachments: Vec<String>,
    /// Existing tasks that become the mission's subtasks.
    pub include: Vec<TaskId>,
    pub plan_source: PlanSource,
    /// The pasted plan text, mirrored from the dialog's textarea.
    pub plan_text: String,
    pub driver: Driver,
    /// Planner and worker, by agent-definition id. `None` is the project's default.
    pub planner: Option<String>,
    pub worker: Option<String>,
    /// The coordinator's definition, for [`Driver::Coordinator`]. `None` is the project's
    /// default.
    pub coordinator: Option<String>,
    pub parallel: usize,
    pub approve: bool,
    /// Where the mission's agents run (D252). Sent only when [`Self::workspace_offered`].
    pub workspace: MissionWorkspace,
    /// Whether the project can have linked workspaces: a local git project. The Workspace row is
    /// drawn only then, and a mission on any other project runs in the main workspace.
    pub workspace_offered: bool,
    /// What is typed into the include-tasks picker's own filter field.
    pub task_query: String,
    pub planner_open: bool,
    pub worker_open: bool,
    pub coordinator_open: bool,
    pub tasks_open: bool,
    pub project_open: bool,
    /// Whether the *More* group is unfolded.
    pub more_open: bool,
}

impl NewMissionForm {
    pub fn new() -> Self {
        Self {
            parallel: 1,
            ..Self::default()
        }
    }

    /// The dialog for a project that can have linked workspaces or not. One that can is offered
    /// one workspace for the mission (D252).
    pub fn for_project(workspace_offered: bool) -> Self {
        Self {
            workspace_offered,
            workspace: match workspace_offered {
                true => MissionWorkspace::PerMission,
                false => MissionWorkspace::Main,
            },
            ..Self::new()
        }
    }

    /// Whether one workspace per task may be picked: only when more than one worker runs at once.
    pub fn per_task_allowed(&self) -> bool {
        self.parallel > 1
    }

    /// The workspace setting the mission is saved with.
    pub fn effective_workspace(&self) -> MissionWorkspace {
        match self.workspace {
            _ if !self.workspace_offered => MissionWorkspace::Main,
            MissionWorkspace::PerTask if !self.per_task_allowed() => MissionWorkspace::PerMission,
            workspace => workspace,
        }
    }

    /// Whether any of the dialog's pickers is down.
    pub fn picker_open(&self) -> bool {
        self.planner_open
            || self.worker_open
            || self.coordinator_open
            || self.tasks_open
            || self.project_open
    }

    /// Shut every picker.
    pub fn shut_pickers(&mut self) {
        self.planner_open = false;
        self.worker_open = false;
        self.coordinator_open = false;
        self.tasks_open = false;
        self.project_open = false;
    }

    /// Aim the dialog at another project. What was typed stays. What named the old project's
    /// things goes: its tasks, its files, its definitions and its workspace setting.
    pub fn retarget(&mut self, project: ProjectId, workspace_offered: bool) {
        let fresh = Self::for_project(workspace_offered);
        self.project = Some(project);
        self.include.clear();
        self.task_query.clear();
        self.attachments.clear();
        if matches!(self.plan_source, PlanSource::File(_)) {
            self.plan_source = PlanSource::None;
        }
        self.planner = None;
        self.worker = None;
        self.coordinator = None;
        self.workspace_offered = fresh.workspace_offered;
        self.workspace = fresh.workspace;
        self.shut_pickers();
    }

    /// Whether Start may be pressed: something to call the mission by.
    pub fn ready(&self) -> bool {
        !self.effective_title().is_empty()
    }

    /// What the mission is called: what was typed, or the description's first line when nothing
    /// was — a card is never called nothing.
    pub fn effective_title(&self) -> String {
        let typed = self.title.trim();
        if !typed.is_empty() {
            return typed.to_string();
        }
        self.description
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| line.trim_start_matches('#').trim().to_string())
            .unwrap_or_default()
    }

    /// The message body. A paste with nothing pasted is no plan.
    pub fn to_new_mission(&self) -> NewMission {
        let initial_plan = match &self.plan_source {
            PlanSource::None => InitialPlan::None,
            PlanSource::File(target) => InitialPlan::File {
                target: target.clone(),
            },
            PlanSource::Paste if self.plan_text.trim().is_empty() => InitialPlan::None,
            PlanSource::Paste => InitialPlan::Paste {
                body: self.plan_text.clone(),
            },
        };
        NewMission {
            title: self.effective_title(),
            description: self.description.clone(),
            attachments: self.attachments.clone(),
            include: self.include.clone(),
            initial_plan,
            settings: MissionSettings {
                driver: self.driver,
                planner: self.planner.clone(),
                worker: self.worker.clone(),
                parallel: self.parallel.max(1),
                approve: self.approve,
                coordinator: self.coordinator.clone(),
                workspace: self.effective_workspace(),
                ..MissionSettings::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_needs_a_name() {
        let mut form = NewMissionForm::new();
        assert!(!form.ready());
        form.title = "Ship v2".to_string();
        assert!(form.ready());
        form.title = "   ".to_string();
        assert!(!form.ready());
    }

    #[test]
    fn per_task_needs_parallel_workers_and_a_git_project() {
        let mut form = NewMissionForm::for_project(true);
        assert_eq!(form.effective_workspace(), MissionWorkspace::PerMission);
        form.workspace = MissionWorkspace::PerTask;
        assert_eq!(form.effective_workspace(), MissionWorkspace::PerMission);
        form.parallel = 2;
        assert_eq!(form.effective_workspace(), MissionWorkspace::PerTask);
        let plain = NewMissionForm::for_project(false);
        assert_eq!(
            plain.to_new_mission().settings.workspace,
            MissionWorkspace::Main
        );
    }

    #[test]
    fn a_new_project_drops_what_named_the_old_one() {
        let mut form = NewMissionForm::for_project(true);
        form.title = "Ship v2".into();
        form.include.push(TaskId::generate());
        form.attachments.push("wip/a.md".into());
        form.plan_source = PlanSource::File("wip/plan.md".into());
        form.planner = Some("planner".into());
        form.project_open = true;
        let project = ProjectId::generate();
        form.retarget(project, false);
        assert_eq!(form.project, Some(project));
        assert_eq!(form.title, "Ship v2");
        assert!(form.include.is_empty() && form.attachments.is_empty());
        assert_eq!(form.plan_source, PlanSource::None);
        assert_eq!(form.planner, None);
        assert_eq!(form.effective_workspace(), MissionWorkspace::Main);
        assert!(!form.picker_open());
    }

    #[test]
    fn a_blank_title_is_taken_from_the_requirements() {
        let mut form = NewMissionForm::new();
        form.description = "\n# Payment retries\n\nThey fail twice.".to_string();
        assert_eq!(form.effective_title(), "Payment retries");
    }

    #[test]
    fn the_plan_source_picks_the_initial_plan() {
        let mut form = NewMissionForm::new();
        form.title = "x".into();
        assert_eq!(form.to_new_mission().initial_plan, InitialPlan::None);
        form.plan_source = PlanSource::Paste;
        assert_eq!(form.to_new_mission().initial_plan, InitialPlan::None);
        form.plan_text = "# Plan".into();
        assert!(matches!(
            form.to_new_mission().initial_plan,
            InitialPlan::Paste { .. }
        ));
        form.plan_source = PlanSource::File("wip/a.md".into());
        assert!(matches!(
            form.to_new_mission().initial_plan,
            InitialPlan::File { .. }
        ));
    }
}

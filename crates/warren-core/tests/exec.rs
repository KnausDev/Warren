use std::collections::{BTreeMap, BTreeSet};

use warren_core::config::parse_project;
use warren_core::exec::{Outcome, Place, Platform, execute, reconcile};
use warren_core::model::{Action, ActionIndex, ActionKind, Host, ProjectId};
use warren_core::plan::{Catalog, UndoReason, plan_stop, plan_switch};
use warren_core::state::{ActionState, ProcessIdentity, ProjectStatus, Resource, State, World};

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct FakeError(String);

/// Records calls; fails any app whose program is "broken".
#[derive(Default)]
struct Fake {
    calls: Vec<String>,
    next_pid: u32,
    desktops: BTreeSet<String>,
    alive: BTreeSet<u32>,
}

impl Platform for Fake {
    type Error = FakeError;

    fn ensure_desktop(&mut self, name: &str, existing: Option<&str>) -> Result<String, FakeError> {
        if let Some(id) = existing.filter(|id| self.desktops.contains(*id)) {
            return Ok(id.to_owned());
        }
        let id = format!("desk-{name}");
        self.desktops.insert(id.clone());
        self.calls.push(format!("create {name}"));
        Ok(id)
    }

    fn go_to_desktop(&mut self, desktop: &str) -> Result<(), FakeError> {
        self.calls.push(format!("go {desktop}"));
        Ok(())
    }

    fn remove_desktop(&mut self, desktop: &str) -> Result<(), FakeError> {
        self.desktops.remove(desktop);
        self.calls.push(format!("remove {desktop}"));
        Ok(())
    }

    fn apply(&mut self, action: &Action, place: &Place<'_>) -> Result<Vec<Resource>, FakeError> {
        let desktop = place.desktop;
        if let ActionKind::App { program, .. } = &action.kind
            && program == "broken"
        {
            return Err(FakeError("cannot start broken".into()));
        }
        self.next_pid += 1;
        self.alive.insert(self.next_pid);
        self.calls
            .push(format!("apply {} on {desktop:?}", action.kind.label()));
        Ok(vec![Resource::Window {
            process: ProcessIdentity {
                pid: self.next_pid,
                started: 1,
            },
            window: u64::from(self.next_pid),
            adopted: false,
        }])
    }

    fn undo(
        &mut self,
        action: &Action,
        resources: &[Resource],
        reason: &UndoReason,
    ) -> Result<(), FakeError> {
        for r in resources {
            if let Resource::Window { process, .. } = r {
                self.alive.remove(&process.pid);
            }
        }
        self.calls
            .push(format!("undo {} ({reason:?})", action.kind.label()));
        Ok(())
    }

    fn is_alive(&mut self, resource: &Resource) -> bool {
        match resource {
            Resource::Window { process, .. } | Resource::Process { process, .. } => {
                self.alive.contains(&process.pid)
            }
            _ => true,
        }
    }

    fn snapshot(&mut self, _hosts: &BTreeSet<Host>) -> Result<World, FakeError> {
        Ok(World::default())
    }
}

fn id(s: &str) -> ProjectId {
    ProjectId::new(s).expect("valid id")
}

fn catalog() -> Catalog {
    [
        ("work", "name = \"Work\"\n[[actions]]\nkind = \"app\"\nprogram = \"editor\"\n[[actions]]\nkind = \"website\"\nurl = \"https://example.dev\"\nwhen_leaving = \"close\""),
        ("play", "name = \"Play\"\n[[actions]]\nkind = \"app\"\nprogram = \"game\"\nwhen_leaving = \"close\""),
        ("bad", "name = \"Bad\"\n[[actions]]\nkind = \"app\"\nprogram = \"broken\"\n[[actions]]\nkind = \"app\"\nprogram = \"fine\""),
    ]
    .into_iter()
    .map(|(k, t)| (id(k), parse_project(k, t).expect("valid config")))
    .collect()
}

fn switch(target: &str, state: &mut State, fake: &mut Fake) -> warren_core::exec::Report {
    let catalog = catalog();
    let plan = plan_switch(&id(target), &catalog, state, &World::default()).expect("plan");
    execute(&plan, &catalog, state, fake, |_, _| {})
}

#[test]
fn switching_back_and_forth_keeps_and_closes_the_right_things() {
    let mut state = State::default();
    let mut fake = Fake::default();

    let report = switch("work", &mut state, &mut fake);
    assert!(!report.has_problems());
    assert_eq!(state.current, Some(id("work")));
    assert!(
        state
            .project(&id("work"))
            .and_then(|p| p.desktop.clone())
            .is_some()
    );

    switch("play", &mut state, &mut fake);
    // The website closed when leaving, the editor stayed.
    let work = state.project(&id("work")).expect("work is still open");
    assert!(work.applied(ActionIndex(0)).is_some());
    assert!(work.applied(ActionIndex(1)).is_none());

    // Back to work: the editor is still open and stays as it is; the
    // website that closed on leaving opens again, on the same desktop.
    fake.calls.clear();
    switch("work", &mut state, &mut fake);
    assert_eq!(
        fake.calls,
        vec![
            "undo app game (Leaving)".to_owned(),
            "go desk-Work".to_owned(),
            "apply website https://example.dev on Some(\"desk-Work\")".to_owned(),
        ]
    );
}

#[test]
fn a_failed_action_is_recorded_and_the_rest_still_opens() {
    let mut state = State::default();
    let mut fake = Fake::default();
    let report = switch("bad", &mut state, &mut fake);
    assert!(report.has_problems());
    let record = state.project(&id("bad")).expect("recorded");
    assert!(matches!(
        record.actions.get(&ActionIndex(0)),
        Some(ActionState::Failed { .. })
    ));
    assert!(record.applied(ActionIndex(1)).is_some());
    assert!(
        report
            .steps
            .iter()
            .any(|s| matches!(&s.outcome, Outcome::Failed(t) if t.contains("broken")))
    );
}

#[test]
fn stop_undoes_everything_and_removes_the_desktop() {
    let mut state = State::default();
    let mut fake = Fake::default();
    switch("work", &mut state, &mut fake);
    let catalog = catalog();
    let plan = plan_stop(&id("work"), &catalog, &state).expect("plan");
    execute(&plan, &catalog, &mut state, &mut fake, |_, _| {});
    assert!(fake.desktops.is_empty());
    assert_eq!(state.current, None);
    reconcile(&mut state, &mut fake);
    assert!(state.projects.is_empty());
}

#[test]
fn stopping_a_project_with_a_failure_leaves_it_stopped() {
    let mut state = State::default();
    let mut fake = Fake::default();
    switch("bad", &mut state, &mut fake);
    let catalog = catalog();
    let bad = catalog.get(&id("bad")).expect("in catalog");
    assert_eq!(state.status(bad), ProjectStatus::NeedsAttention);

    let plan = plan_stop(&id("bad"), &catalog, &state).expect("plan");
    execute(&plan, &catalog, &mut state, &mut fake, |_, _| {});
    // Stopped, so it can be edited again; the old failure is gone.
    assert_eq!(state.status(bad), ProjectStatus::Stopped);
    let record = state.project(&id("bad")).map(|p| p.actions.len());
    assert!(matches!(record, None | Some(0)));
}

#[test]
fn state_is_reported_after_every_step() {
    let mut state = State::default();
    let mut fake = Fake::default();
    let catalog = catalog();
    let plan = plan_switch(&id("work"), &catalog, &state, &World::default()).expect("plan");
    let mut seen = Vec::new();
    execute(&plan, &catalog, &mut state, &mut fake, |_, s| {
        seen.push(s.project(&id("work")).map_or(0, |p| p.actions.len()));
    });
    // desktop, go, apply, apply, set current
    assert_eq!(seen, vec![0, 0, 1, 2, 2]);
}

#[test]
fn reconcile_notices_windows_the_user_closed() {
    let mut state = State::default();
    let mut fake = Fake::default();
    switch("work", &mut state, &mut fake);
    fake.alive.clear();
    assert!(reconcile(&mut state, &mut fake));
    let work = state.project(&id("work")).expect("still has a desktop");
    assert_eq!(
        work.actions.get(&ActionIndex(0)),
        Some(&ActionState::ClosedByUser)
    );
    let _ = BTreeMap::<u8, u8>::new();
}

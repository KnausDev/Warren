use std::collections::BTreeMap;

use warren_core::config::parse_project;
use warren_core::model::{ActionIndex, Host, ProjectId};
use warren_core::plan::{Blocker, Catalog, Step, UndoReason, plan_stop, plan_switch};
use warren_core::state::{
    ActionState, Listener, ProcessIdentity, ProjectState, Resource, State, World,
};

fn id(s: &str) -> ProjectId {
    ProjectId::new(s).expect("valid id")
}

fn catalog() -> Catalog {
    let projects = [
        (
            "my-app",
            r#"
            name = "My App"
            [[actions]]
            kind = "compose"
            dir = "~/src/my-app"
            on = "devbox"
            ports = [5432]
            when_leaving = "stop"
            [[actions]]
            kind = "app"
            program = "editor"
            [[actions]]
            kind = "website"
            url = "https://my-app.example.dev"
            when_leaving = "close"
            "#,
        ),
        (
            "other-app",
            r#"
            name = "Other App"
            [[actions]]
            kind = "compose"
            dir = "~/src/other-app"
            on = "devbox"
            ports = [5432]
            when_leaving = "keep"
            "#,
        ),
        (
            "gaming",
            r#"
            name = "Gaming"
            [[actions]]
            kind = "app"
            program = "steam"
            "#,
        ),
    ];
    projects
        .into_iter()
        .map(|(key, text)| (id(key), parse_project(key, text).expect("valid config")))
        .collect()
}

fn applied(actions: &[(usize, Resource)]) -> ProjectState {
    ProjectState {
        desktop: Some("desktop".into()),
        actions: actions
            .iter()
            .map(|(i, r)| {
                (
                    ActionIndex(*i),
                    ActionState::Applied {
                        resources: vec![r.clone()],
                    },
                )
            })
            .collect(),
    }
}

fn compose(project: &str) -> Resource {
    Resource::Compose {
        host: Host::Ssh("devbox".into()),
        compose_project: project.into(),
    }
}

fn window(pid: u32) -> Resource {
    Resource::Window {
        process: ProcessIdentity { pid, started: 1 },
        window: 7,
        adopted: false,
    }
}

fn port_5432(listener: Listener) -> World {
    World {
        ports: BTreeMap::from([(
            Host::Ssh("devbox".into()),
            BTreeMap::from([(5432, listener)]),
        )]),
    }
}

fn compose_listener(project: &str) -> Listener {
    Listener {
        process: ProcessIdentity {
            pid: 99,
            started: 1,
        },
        process_name: "docker-proxy".into(),
        compose_project: Some(project.into()),
        ancestors: Vec::new(),
    }
}

#[test]
fn switch_to_a_stopped_project_opens_everything_on_its_desktop() {
    let plan = plan_switch(
        &id("gaming"),
        &catalog(),
        &State::default(),
        &World::default(),
    )
    .expect("plan");
    assert_eq!(
        plan.steps,
        vec![
            Step::EnsureDesktop {
                project: id("gaming")
            },
            Step::GoToDesktop {
                project: id("gaming")
            },
            Step::Apply {
                project: id("gaming"),
                action: ActionIndex(0)
            },
            Step::SetCurrent {
                project: Some(id("gaming"))
            },
        ]
    );
}

#[test]
fn leaving_undoes_only_close_and_stop_actions_newest_first() {
    let state = State {
        current: Some(id("my-app")),
        projects: BTreeMap::from([(
            id("my-app"),
            applied(&[(0, compose("my-app")), (1, window(10)), (2, window(11))]),
        )]),
    };
    let plan = plan_switch(&id("gaming"), &catalog(), &state, &World::default()).expect("plan");
    let undos: Vec<_> = plan
        .steps
        .iter()
        .filter_map(|s| match s {
            Step::Undo {
                action,
                reason: UndoReason::Leaving,
                ..
            } => Some(action.0),
            _ => None,
        })
        .collect();
    // Website (2) closes, editor (1) is kept, compose (0) stops.
    assert_eq!(undos, vec![2, 0]);
}

#[test]
fn switching_to_a_running_project_reopens_only_what_is_closed() {
    let state = State {
        current: None,
        projects: BTreeMap::from([(id("gaming"), applied(&[(0, window(20))]))]),
    };
    let plan = plan_switch(&id("gaming"), &catalog(), &state, &World::default()).expect("plan");
    assert_eq!(
        plan.steps,
        vec![
            Step::EnsureDesktop {
                project: id("gaming")
            },
            Step::GoToDesktop {
                project: id("gaming")
            },
            Step::SetCurrent {
                project: Some(id("gaming"))
            },
        ]
    );
}

#[test]
fn port_held_by_another_warren_project_stops_that_action() {
    let state = State {
        current: None,
        projects: BTreeMap::from([(id("other-app"), applied(&[(0, compose("other-app"))]))]),
    };
    let world = port_5432(compose_listener("other-app"));
    let plan = plan_switch(&id("my-app"), &catalog(), &state, &world).expect("plan");
    assert!(plan.steps.contains(&Step::Undo {
        project: id("other-app"),
        action: ActionIndex(0),
        reason: UndoReason::PortNeeded {
            port: 5432,
            by: id("my-app")
        },
    }));
    assert!(plan.steps.contains(&Step::Apply {
        project: id("my-app"),
        action: ActionIndex(0)
    }));
    assert!(!plan.is_blocked());
}

#[test]
fn port_freed_by_leaving_is_not_stopped_twice() {
    let state = State {
        current: Some(id("my-app")),
        projects: BTreeMap::from([(id("my-app"), applied(&[(0, compose("my-app"))]))]),
    };
    let world = port_5432(compose_listener("my-app"));
    let plan = plan_switch(&id("other-app"), &catalog(), &state, &world).expect("plan");
    let undos = plan
        .steps
        .iter()
        .filter(|s| matches!(s, Step::Undo { .. }))
        .count();
    assert_eq!(undos, 1);
}

#[test]
fn port_held_by_a_foreign_process_blocks_the_action_and_stops_nothing() {
    let world = port_5432(Listener {
        process: ProcessIdentity {
            pid: 812,
            started: 5,
        },
        process_name: "postgres".into(),
        compose_project: None,
        ancestors: Vec::new(),
    });
    let plan = plan_switch(&id("my-app"), &catalog(), &State::default(), &world).expect("plan");
    assert!(plan.is_blocked());
    assert!(plan.steps.iter().all(|s| !matches!(s, Step::Undo { .. })));
    assert!(!plan.steps.contains(&Step::Apply {
        project: id("my-app"),
        action: ActionIndex(0)
    }));
    // The rest of the project still opens.
    assert!(plan.steps.contains(&Step::Apply {
        project: id("my-app"),
        action: ActionIndex(1)
    }));
    assert!(plan.steps.iter().any(|s| matches!(
        s,
        Step::Blocked {
            blocker: Blocker::PortTaken { pid: 812, .. },
            ..
        }
    )));
}

#[test]
fn reused_pid_is_not_mistaken_for_a_warren_process() {
    let state = State {
        current: None,
        projects: BTreeMap::from([(
            id("other-app"),
            applied(&[(
                0,
                Resource::Process {
                    host: Host::Ssh("devbox".into()),
                    process: ProcessIdentity {
                        pid: 812,
                        started: 1,
                    },
                },
            )]),
        )]),
    };
    // Same PID, different start time: a different process.
    let world = port_5432(Listener {
        process: ProcessIdentity {
            pid: 812,
            started: 2,
        },
        process_name: "postgres".into(),
        compose_project: None,
        ancestors: Vec::new(),
    });
    let plan = plan_switch(&id("my-app"), &catalog(), &state, &world).expect("plan");
    assert!(plan.is_blocked());
    assert!(plan.steps.iter().all(|s| !matches!(s, Step::Undo { .. })));
}

#[test]
fn stop_undoes_everything_and_removes_the_desktop() {
    let state = State {
        current: Some(id("my-app")),
        projects: BTreeMap::from([(
            id("my-app"),
            applied(&[(0, compose("my-app")), (1, window(10))]),
        )]),
    };
    let plan = plan_stop(&id("my-app"), &catalog(), &state).expect("plan");
    assert_eq!(
        plan.steps,
        vec![
            Step::Undo {
                project: id("my-app"),
                action: ActionIndex(1),
                reason: UndoReason::Stopping
            },
            Step::Undo {
                project: id("my-app"),
                action: ActionIndex(0),
                reason: UndoReason::Stopping
            },
            Step::RemoveDesktop {
                project: id("my-app")
            },
            Step::SetCurrent { project: None },
        ]
    );
}

#[test]
fn unknown_project_is_an_error() {
    assert!(
        plan_switch(
            &id("nope"),
            &catalog(),
            &State::default(),
            &World::default()
        )
        .is_err()
    );
}

#[test]
fn state_round_trips_through_json() {
    let state = State {
        current: Some(id("my-app")),
        projects: BTreeMap::from([(id("my-app"), applied(&[(0, compose("my-app"))]))]),
    };
    let json = serde_json::to_string(&state).expect("serialize");
    let back: State = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(state, back);
}

//! Property tests for the rule Warren must never break: it only undoes
//! actions that it applied itself.

use std::collections::BTreeMap;

use proptest::prelude::*;
use warren_core::config::parse_project;
use warren_core::model::{ActionIndex, Host, ProjectId};
use warren_core::plan::{Catalog, Step, plan_stop, plan_switch};
use warren_core::state::{
    ActionState, Listener, ProcessIdentity, ProjectState, Resource, State, World,
};

const IDS: [&str; 3] = ["alpha", "beta", "gamma"];

fn catalog() -> Catalog {
    IDS.iter()
        .map(|key| {
            let text = r#"
                name = "P"
                [[actions]]
                kind = "compose"
                dir = "~/src/p"
                on = "devbox"
                ports = [5432, 8000]
                when_leaving = "stop"
                [[actions]]
                kind = "app"
                program = "editor"
                when_leaving = "close"
                [[actions]]
                kind = "command"
                run = "make serve"
                ports = [3000]
            "#;
            let id = ProjectId::new(*key).expect("valid id");
            (id, parse_project(key, text).expect("valid config"))
        })
        .collect()
}

fn arb_action_state() -> impl Strategy<Value = Option<ActionState>> {
    prop_oneof![
        Just(None),
        (1u32..6).prop_map(|pid| Some(ActionState::Applied {
            resources: vec![Resource::Process {
                host: Host::Ssh("devbox".into()),
                process: ProcessIdentity { pid, started: 1 },
            }],
        })),
        (0usize..3).prop_map(|i| Some(ActionState::Applied {
            resources: vec![Resource::Compose {
                host: Host::Ssh("devbox".into()),
                compose_project: IDS[i].into(),
            }],
        })),
        Just(Some(ActionState::ClosedByUser)),
        Just(Some(ActionState::Failed { reason: "x".into() })),
    ]
}

fn arb_state() -> impl Strategy<Value = State> {
    (
        proptest::option::of(0usize..3),
        proptest::collection::vec(proptest::collection::vec(arb_action_state(), 3), 3),
    )
        .prop_map(|(current, per_project)| State {
            current: current.map(|i| ProjectId::new(IDS[i]).expect("valid id")),
            projects: per_project
                .into_iter()
                .enumerate()
                .map(|(p, actions)| {
                    let record = ProjectState {
                        desktop: None,
                        actions: actions
                            .into_iter()
                            .enumerate()
                            .filter_map(|(a, s)| s.map(|s| (ActionIndex(a), s)))
                            .collect(),
                    };
                    (ProjectId::new(IDS[p]).expect("valid id"), record)
                })
                .collect(),
        })
}

fn arb_world() -> impl Strategy<Value = World> {
    let listener =
        (1u32..8, 1u64..3, proptest::option::of(0usize..4)).prop_map(|(pid, started, compose)| {
            Listener {
                process: ProcessIdentity { pid, started },
                process_name: "proc".into(),
                compose_project: compose.map(|i| ["alpha", "beta", "gamma", "foreign"][i].into()),
                ancestors: Vec::new(),
            }
        });
    proptest::collection::btree_map(
        prop_oneof![Just(5432u16), Just(8000), Just(3000)],
        listener,
        0..3,
    )
    .prop_map(|ports| World {
        ports: BTreeMap::from([(Host::Ssh("devbox".into()), ports)]),
    })
}

fn only_undoes_applied(steps: &[Step], state: &State) -> bool {
    steps.iter().all(|step| match step {
        Step::Undo {
            project, action, ..
        } => state
            .project(project)
            .and_then(|p| p.applied(*action))
            .is_some(),
        _ => true,
    })
}

proptest! {
    #[test]
    fn switch_never_undoes_what_warren_did_not_apply(
        target in 0usize..3,
        state in arb_state(),
        world in arb_world(),
    ) {
        let target = ProjectId::new(IDS[target]).expect("valid id");
        let plan = plan_switch(&target, &catalog(), &state, &world).expect("plan");
        prop_assert!(only_undoes_applied(&plan.steps, &state));
    }

    #[test]
    fn switch_never_undoes_the_same_action_twice(
        target in 0usize..3,
        state in arb_state(),
        world in arb_world(),
    ) {
        let target = ProjectId::new(IDS[target]).expect("valid id");
        let plan = plan_switch(&target, &catalog(), &state, &world).expect("plan");
        let mut seen = std::collections::BTreeSet::new();
        for step in &plan.steps {
            if let Step::Undo { project, action, .. } = step {
                prop_assert!(seen.insert((project.clone(), *action)));
            }
        }
    }

    #[test]
    fn stop_never_undoes_what_warren_did_not_apply(target in 0usize..3, state in arb_state()) {
        let target = ProjectId::new(IDS[target]).expect("valid id");
        let plan = plan_stop(&target, &catalog(), &state).expect("plan");
        prop_assert!(only_undoes_applied(&plan.steps, &state));
    }
}

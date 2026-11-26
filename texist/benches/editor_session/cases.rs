use super::{
    Policy,
    trace::{Case, Session},
};

pub fn cases() -> Vec<Case> {
    use {Policy::*, Session::*};
    let mut cases = vec![
        Case {
            name: "coding_small",
            lines: 801,
            density: 400,
            session: Coding,
            frames: Option::None,
            policy: Persistent,
        },
        Case {
            name: "structural_medium",
            lines: 10_000,
            density: 10_000,
            session: Intensive,
            frames: Option::None,
            policy: Persistent,
        },
        Case {
            name: "steady_state",
            lines: 10_000,
            density: 10_000,
            session: Stable,
            frames: Option::None,
            policy: Persistent,
        },
        Case {
            name: "navigation_large",
            lines: 100_000,
            density: 100_000,
            session: Navigation,
            frames: Option::None,
            policy: Persistent,
        },
    ];
    let coding = Case {
        name: "coding_medium_persistent",
        lines: 10_000,
        density: 1_000,
        session: Coding,
        frames: Option::None,
        policy: Persistent,
    };
    cases.extend([
        coding,
        Case {
            name: "coding_medium_no_reuse",
            policy: None,
            ..coding
        },
        Case {
            name: "coding_medium_frame_local",
            policy: Frame,
            ..coding
        },
    ]);
    for (name, frames) in [
        ("ratio_01", 1),
        ("ratio_02", 2),
        ("ratio_05", 5),
        ("ratio_10", 10),
        ("ratio_30", 30),
    ] {
        cases.push(Case {
            name,
            frames: Some(frames),
            ..coding
        });
    }
    let large = *cases
        .iter()
        .find(|case| case.name == "navigation_large")
        .expect("navigation_large case must exist");
    for (name, density) in [
        ("density_100", 100),
        ("density_1000", 1_000),
        ("density_10000", 10_000),
    ] {
        cases.push(Case {
            name,
            density,
            ..large
        });
    }
    // navigation_large is also the 100,000-anchor control in the density sweep.
    cases
}

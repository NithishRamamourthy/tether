//! Which steps to take, in which order, and back again if one fails.

/// What the user has chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Choices {
    /// Let other devices in on networks that Windows calls public, too.
    pub public: bool,
    pub service: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    StopService,
    Files,
    Shortcut,
    Firewall {
        public: bool,
    },
    AppList,
    /// The agent's folder, with this device's identity and the devices that may come in.
    Keys,
    /// Ctrl+Alt+Del.
    Attention,
    RegisterService,
    StartService,
}

/// `running` and `registered` say how the service is now. An update keeps a service that is
/// there.
pub fn install(choices: Choices, registered: bool, running: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    if running {
        steps.push(Step::StopService);
    }
    steps.extend([
        Step::Files,
        Step::Shortcut,
        Step::Firewall {
            public: choices.public,
        },
        Step::AppList,
    ]);
    if choices.service {
        steps.extend(service());
    } else if registered {
        steps.push(Step::RegisterService);
        if running {
            steps.push(Step::StartService);
        }
    }
    steps
}

/// Only the service, for a copy that is installed.
pub fn service() -> [Step; 4] {
    // The keys first: the agent has nothing to do without them.
    [
        Step::Keys,
        Step::Attention,
        Step::RegisterService,
        Step::StartService,
    ]
}

/// Takes one step back. It cannot do much about an error, so it reports none.
pub type Undo = Box<dyn FnOnce()>;

/// Takes all steps, or none: if one fails, those before it are undone, the last one first.
pub fn run<E>(
    steps: &[Step],
    mut take: impl FnMut(Step) -> Result<Undo, E>,
) -> Result<(), (Step, E)> {
    let mut taken = Vec::new();
    for &step in steps {
        match take(step) {
            Ok(undo) => taken.push(undo),
            Err(error) => {
                for undo in taken.into_iter().rev() {
                    undo();
                }
                return Err((step, error));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    const BOTH: Choices = Choices {
        public: true,
        service: true,
    };

    fn position(steps: &[Step], step: Step) -> usize {
        steps.iter().position(|&s| s == step).unwrap()
    }

    #[test]
    fn a_plain_installation_touches_no_service() {
        assert_eq!(
            install(Choices::default(), false, false),
            [
                Step::Files,
                Step::Shortcut,
                Step::Firewall { public: false },
                Step::AppList
            ]
        );
    }

    #[test]
    fn the_service_starts_last_and_only_with_keys() {
        let steps = install(BOTH, false, false);
        assert_eq!(steps.last(), Some(&Step::StartService));
        assert!(position(&steps, Step::Files) < position(&steps, Step::RegisterService));
        assert!(position(&steps, Step::Keys) < position(&steps, Step::StartService));
        assert!(steps.contains(&Step::Firewall { public: true }));
    }

    #[test]
    fn an_update_stops_the_service_first_and_keeps_it() {
        let steps = install(Choices::default(), true, true);
        assert_eq!(steps.first(), Some(&Step::StopService));
        assert_eq!(steps.last(), Some(&Step::StartService));
        // The keys are there already, and nobody was asked about new devices.
        assert!(!steps.contains(&Step::Keys));
        // Someone stopped it on purpose. It stays that way.
        let steps = install(Choices::default(), true, false);
        assert_eq!(steps.last(), Some(&Step::RegisterService));
    }

    #[test]
    fn a_failure_at_any_step_undoes_all_before_it_in_reverse() {
        let steps = install(BOTH, true, true);
        for fails in 0..=steps.len() {
            let undone = Rc::new(RefCell::new(Vec::new()));
            let result = run(&steps, |step| {
                if steps.get(fails) == Some(&step) {
                    return Err("broken");
                }
                let undone = undone.clone();
                Ok(Box::new(move || undone.borrow_mut().push(step)))
            });
            if fails == steps.len() {
                assert_eq!(result, Ok(()));
                assert!(undone.borrow().is_empty());
            } else {
                assert_eq!(result, Err((steps[fails], "broken")));
                let expected: Vec<_> = steps[..fails].iter().rev().copied().collect();
                assert_eq!(*undone.borrow(), expected);
            }
        }
    }
}

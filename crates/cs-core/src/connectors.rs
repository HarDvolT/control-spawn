//! How many lights hang on a connector: what the user said, and when OpenRGB is told. No I/O and no clock.
//!
//! Every try sets the whole device up again. So there is one after the user gave the number, and one more each time the
//! device comes back and says 0 again, as after a new start of OpenRGB that forgot it. A number that wasn't taken is
//! never tried again, until the user saves one.

use std::collections::{BTreeMap, BTreeSet};

use cs_ipc::core::{Asked, Tried};
use cs_model::{DeviceId, MOST_LIGHTS, PluginId};

/// A device and which of its zones.
pub type At = (DeviceId, u8);

/// A connector as it is now, on a device that answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub lights: u16,
    pub most: u16,
    /// See `tried` in `zones@1`.
    pub tried: Option<u32>,
    /// The lights of all other zones of the device.
    pub others: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Rest,
    /// Let one message through, and tell the plugin to send it.
    Try {
        at: At,
        lights: u16,
        seen: Seen,
        ticket: u32,
    },
    /// The try is over. Take back what wasn't used, and don't tell the plugin again.
    Over(PluginId),
}

#[derive(Debug, Default)]
pub struct Tries {
    /// One at a time: at where, and under which number.
    pending: Option<(At, u32)>,
    last_ticket: u32,
    /// Looked at since their device came. The others are new to us.
    looked: BTreeSet<At>,
}

impl Tries {
    /// What has to happen now. Call it until it says [`Step::Rest`]. `may`: the core sets the lights now. `unused` is
    /// only asked when a try ends, and is true if its message never went out.
    pub fn step(
        &mut self,
        wanted: &mut BTreeMap<At, Asked>,
        see: impl Fn(&At) -> Option<Seen>,
        may: bool,
        unused: impl FnOnce(&PluginId) -> bool,
    ) -> Step {
        self.looked.retain(|at| see(at).is_some());
        if let Some((at, ticket)) = &self.pending {
            let seen = see(at);
            if seen.is_none_or(|seen| seen.tried == Some(*ticket)) {
                let unused = unused(at.0.plugin());
                // A number that was saved in the meantime is Waiting, and this result isn't about it.
                if let Some(asked) = wanted.get_mut(at).filter(|asked| asked.state == Tried::Trying) {
                    asked.state = match seen {
                        Some(seen) if seen.lights == asked.lights => Tried::Taken,
                        // Nothing reached OpenRGB: the device went away, or we stopped setting the lights.
                        None if unused => Tried::Waiting,
                        Some(_) if unused && !may => Tried::Waiting,
                        _ => Tried::Refused,
                    };
                }
                let plugin = at.0.plugin().clone();
                self.pending = None;
                return Step::Over(plugin);
            }
        }
        for (at, asked) in wanted {
            if self.pending.as_ref().is_some_and(|(pending, _)| pending == at) {
                continue;
            }
            // Left behind by a core that ended during a try. Nobody knows how it went.
            if asked.state == Tried::Trying {
                asked.state = Tried::Refused;
            }
            let Some(seen) = see(at) else { continue };
            let wants = if seen.lights == asked.lights {
                asked.state = Tried::Taken;
                false
            } else {
                match asked.state {
                    Tried::Waiting => true,
                    Tried::Taken => seen.lights == 0 && !self.looked.contains(at),
                    Tried::Trying | Tried::Refused => false,
                }
            };
            if !wants {
                self.looked.insert(at.clone());
            } else if asked.lights > seen.most || usize::from(asked.lights) + seen.others > MOST_LIGHTS {
                asked.state = Tried::Refused;
            } else if may && self.pending.is_none() {
                // Until then it stays new.
                self.looked.insert(at.clone());
                self.last_ticket = self.last_ticket.wrapping_add(1);
                self.pending = Some((at.clone(), self.last_ticket));
                asked.state = Tried::Trying;
                return Step::Try { at: at.clone(), lights: asked.lights, seen, ticket: self.last_ticket };
            }
        }
        Step::Rest
    }

    /// The plugin couldn't be told, so nothing happened.
    pub fn not_sent(&mut self, wanted: &mut BTreeMap<At, Asked>) {
        let Some((at, _)) = self.pending.take() else { return };
        self.looked.remove(&at);
        if let Some(asked) = wanted.get_mut(&at).filter(|asked| asked.state == Tried::Trying) {
            asked.state = Tried::Waiting;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> At {
        ("com.example.lights:board".parse().unwrap(), 1)
    }

    fn says(lights: u16, tried: Option<u32>) -> Option<Seen> {
        Some(Seen { lights, most: 120, tried, others: 2 })
    }

    struct World {
        tries: Tries,
        wanted: BTreeMap<At, Asked>,
    }

    impl World {
        fn asked(lights: u16, state: Tried) -> Self {
            Self { tries: Tries::default(), wanted: [(at(), Asked { lights, state })].into() }
        }

        /// One step, with a message that went out.
        fn step(&mut self, seen: Option<Seen>) -> Step {
            self.tries.step(&mut self.wanted, |_| seen, true, |_| false)
        }

        fn state(&self) -> Tried {
            self.wanted[&at()].state
        }

        /// The number of the try that starts now.
        fn starts(&mut self, seen: Option<Seen>) -> u32 {
            match self.step(seen) {
                Step::Try { lights: 30, seen: Seen { most: 120, .. }, ticket, .. } => ticket,
                other => panic!("no try: {other:?}"),
            }
        }

        fn over(&mut self, seen: Option<Seen>) {
            assert_eq!(self.step(seen), Step::Over(at().0.plugin().clone()));
        }
    }

    #[test]
    fn once_for_a_number_and_again_only_for_a_device_that_came_back_empty() {
        let mut world = World::asked(30, Tried::Waiting);
        assert_eq!(world.step(None), Step::Rest, "not there yet");
        let first = world.starts(says(0, None));
        for _ in 0..3 {
            assert_eq!(world.step(says(0, None)), Step::Rest, "one at a time, and only once");
        }
        world.over(says(30, Some(first)));
        assert_eq!(world.state(), Tried::Taken);
        // Somebody set it to 0 while it kept answering. That is left alone.
        assert_eq!(world.step(says(0, None)), Step::Rest);
        // It came back, and remembers.
        assert_eq!((world.step(None), world.step(says(30, None))), (Step::Rest, Step::Rest));
        // It came back, and has forgotten.
        assert_eq!(world.step(None), Step::Rest);
        let second = world.starts(says(0, None));
        assert_ne!(first, second);
        world.over(says(30, Some(second)));
    }

    #[test]
    fn what_was_refused_is_never_tried_again() {
        let mut world = World::asked(30, Tried::Waiting);
        let ticket = world.starts(says(0, None));
        assert_eq!(world.step(says(0, Some(ticket + 1))), Step::Rest, "the number of another try");
        world.over(says(0, Some(ticket)));
        assert_eq!(world.state(), Tried::Refused);
        for seen in [says(0, None), None, says(0, None), says(8, None)] {
            assert_eq!(world.step(seen), Step::Rest);
        }
        // It got there after all, so it counts.
        assert_eq!(world.step(says(30, None)), Step::Rest);
        assert_eq!(world.state(), Tried::Taken);
    }

    #[test]
    fn a_device_that_goes_away_during_a_try_is_not_tried_again() {
        let mut world = World::asked(30, Tried::Waiting);
        world.starts(says(0, None));
        world.over(None);
        assert_eq!((world.state(), world.step(says(0, None))), (Tried::Refused, Step::Rest));
    }

    #[test]
    fn what_never_went_out_waits() {
        let mut world = World::asked(30, Tried::Waiting);
        assert_eq!(world.tries.step(&mut world.wanted, |_| says(0, None), false, |_| true), Step::Rest);
        assert_eq!(world.state(), Tried::Waiting, "somebody else has the lights");
        // The device went before the message did.
        world.starts(says(0, None));
        assert!(matches!(world.tries.step(&mut world.wanted, |_| None, true, |_| true), Step::Over(_)));
        assert_eq!(world.state(), Tried::Waiting);
        // We stopped setting the lights before it did.
        let ticket = world.starts(says(0, None));
        let end = world.tries.step(&mut world.wanted, |_| says(0, Some(ticket)), false, |_| true);
        assert!(matches!(end, Step::Over(_)));
        assert_eq!(world.state(), Tried::Waiting);
        // The plugin couldn't even be told.
        world.starts(says(0, None));
        world.tries.not_sent(&mut world.wanted);
        assert_eq!(world.state(), Tried::Waiting);
        // It was told and didn't send, although it could have: that isn't tried for ever.
        let ticket = world.starts(says(0, None));
        let end = world.tries.step(&mut world.wanted, |_| says(0, Some(ticket)), true, |_| true);
        assert!(matches!(end, Step::Over(_)));
        assert_eq!(world.state(), Tried::Refused);
    }

    #[test]
    fn a_number_saved_during_a_try_comes_after_it() {
        let mut world = World::asked(30, Tried::Waiting);
        let ticket = world.starts(says(0, None));
        world.wanted.insert(at(), Asked { lights: 0, state: Tried::Waiting });
        assert_eq!(world.step(says(0, None)), Step::Rest);
        world.over(says(30, Some(ticket)));
        assert_eq!(world.state(), Tried::Waiting);
        assert!(matches!(world.step(says(30, Some(ticket))), Step::Try { lights: 0, .. }));
    }

    #[test]
    fn what_an_earlier_run_left_and_what_does_not_fit_is_never_sent() {
        let mut left = World::asked(30, Tried::Trying);
        assert_eq!((left.step(says(0, None)), left.state()), (Step::Rest, Tried::Refused));

        // Taken before this run, and the device says 0: once.
        let mut kept = World::asked(30, Tried::Taken);
        kept.starts(says(0, None));

        for (lights, others) in [(121, 2), (100, 1000)] {
            let mut world = World::asked(lights, Tried::Waiting);
            let seen = Some(Seen { lights: 0, most: 120, tried: None, others });
            assert_eq!((world.step(seen), world.state()), (Step::Rest, Tried::Refused), "{lights} {others}");
        }
    }

    #[test]
    fn the_next_connector_waits_for_the_first() {
        let second = (at().0, 2);
        let mut world = World::asked(30, Tried::Waiting);
        world.wanted.insert(second.clone(), Asked { lights: 30, state: Tried::Waiting });
        let ticket = world.starts(says(0, None));
        assert_eq!(world.wanted[&second].state, Tried::Waiting);
        world.over(says(30, Some(ticket)));
        let next = world.tries.step(&mut world.wanted, |_| says(0, None), true, |_| false);
        assert!(matches!(next, Step::Try { at, .. } if at == second));
    }
}

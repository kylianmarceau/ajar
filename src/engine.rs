//! One check of the control loop: read the Mac, decide, then make it so.
//!
//! There is a single loop that works out the state it needs right now and
//! compares it with what macOS says is really set. Nothing here is driven by
//! "start" and "stop" events, so a missed event can't leave the switch wrong.

use crate::rules::{Battery, Heat, Mode, Now, Rules, Verdict};

/// After the switch refuses to move, wait this long before trying again.
const RETRY_SECS: u64 = 30;
/// Plugging in can light the screen under a closed lid. Turn it off again, but not more often than this.
const SCREEN_OFF_EVERY: u64 = 30;

/// The Mac, as far as Ajar cares. The tests use a pretend one.
pub trait Machine {
    /// Seconds, on a clock that keeps running while the Mac is asleep.
    fn time(&self) -> u64;
    fn lid_closed(&self) -> bool;
    fn battery(&self) -> Option<Battery>;
    fn heat(&self) -> Heat;
    fn screens(&self) -> Screens;
    /// Whether macOS says the no-sleep switch is on. None if it can't be read.
    fn switch(&self) -> Option<bool>;
    fn set_switch(&mut self, on: bool) -> Result<(), String>;
    fn screen_off(&mut self);
    fn sleep_now(&mut self);
    /// Names of the Claude Code sessions that are working right now.
    fn working_sessions(&mut self) -> Result<Vec<String>, String>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screens {
    pub builtin_lit: bool,
    pub external: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// What macOS reports, not what Ajar asked for.
    pub awake: bool,
    pub verdict: Verdict,
    pub working: Vec<String>,
    pub problem: Option<String>,
}

/// Something the loop did to the Mac, for the log and the tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    SwitchOn,
    SwitchOff,
    SwitchFailed(String),
    ScreenOff,
    SleepNow,
}

pub struct Engine<M> {
    machine: M,
    rules: Rules,
    switch_problem: Option<String>,
    retry_at: u64,
    screen_off_at: Option<u64>,
}

impl<M: Machine> Engine<M> {
    pub fn new(machine: M) -> Self {
        Engine {
            machine,
            rules: Rules::default(),
            switch_problem: None,
            retry_at: 0,
            screen_off_at: None,
        }
    }

    pub fn check(&mut self, mode: Mode) -> (Status, Vec<Action>) {
        let mut did = Vec::new();
        let time = self.machine.time();
        let lid_closed = self.machine.lid_closed();

        // Only ask Claude when the answer matters.
        let (working, claude_problem) = match mode {
            Mode::WhileWorking => match self.machine.working_sessions() {
                Ok(names) => (names, None),
                Err(problem) => (Vec::new(), Some(problem)),
            },
            Mode::Always | Mode::Never => (Vec::new(), None),
        };

        let verdict = self.rules.decide(&Now {
            time,
            mode,
            claude_working: !working.is_empty(),
            battery: self.machine.battery(),
            heat: self.machine.heat(),
            lid_closed,
        });

        let awake = self.move_switch(verdict.keeps_awake(), time, &mut did);

        if !lid_closed {
            self.screen_off_at = None;
        } else if awake {
            self.keep_screen_off(time, &mut did);
        }

        let status = Status {
            awake,
            verdict,
            working,
            problem: self.switch_problem.clone().or(claude_problem),
        };
        (status, did)
    }

    /// Puts normal sleep back before Ajar quits.
    pub fn stop(&mut self) -> Vec<Action> {
        let mut did = Vec::new();
        self.retry_at = 0;
        self.move_switch(false, self.machine.time(), &mut did);
        did
    }

    /// Makes the switch match `want` and returns whether it's really on.
    fn move_switch(&mut self, want: bool, time: u64, did: &mut Vec<Action>) -> bool {
        let before = self.machine.switch();
        if before == Some(want) {
            self.switch_problem = None;
            return want;
        }
        if time < self.retry_at {
            return before.unwrap_or(false);
        }

        let result = self.machine.set_switch(want);
        let after = self.machine.switch();
        if after == Some(want) {
            self.switch_problem = None;
            did.push(if want {
                Action::SwitchOn
            } else {
                Action::SwitchOff
            });
            if !want {
                self.sleep_if_closed(did);
            }
        } else {
            let problem = match result {
                Err(problem) => problem,
                Ok(()) => "macOS didn't change the sleep switch".to_string(),
            };
            did.push(Action::SwitchFailed(problem.clone()));
            self.switch_problem = Some(problem);
            self.retry_at = time + RETRY_SECS;
        }
        after.unwrap_or(false)
    }

    /// macOS only sleeps at the moment the lid closes. If it was closed while the
    /// switch was on, that moment has passed, so the Mac has to be told to sleep.
    fn sleep_if_closed(&mut self, did: &mut Vec<Action>) {
        if self.machine.lid_closed() && !self.machine.screens().external {
            self.machine.sleep_now();
            did.push(Action::SleepNow);
        }
    }

    /// With the switch on, macOS leaves the screen lit under a closed lid.
    fn keep_screen_off(&mut self, time: u64, did: &mut Vec<Action>) {
        let due = self
            .screen_off_at
            .is_none_or(|last| time.saturating_sub(last) >= SCREEN_OFF_EVERY);
        let screens = self.machine.screens();
        if due && screens.builtin_lit && !screens.external {
            self.machine.screen_off();
            self.screen_off_at = Some(time);
            did.push(Action::ScreenOff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::{GRACE_SECS, HOT_SECS};

    /// A pretend Mac that behaves like the real one did in the lid test.
    struct Fake {
        time: u64,
        lid_closed: bool,
        battery: Battery,
        heat: Heat,
        screens: Screens,
        switch: bool,
        switch_stuck: bool,
        claude: Result<Vec<String>, String>,
        slept: u32,
    }

    impl Machine for Fake {
        fn time(&self) -> u64 {
            self.time
        }
        fn lid_closed(&self) -> bool {
            self.lid_closed
        }
        fn battery(&self) -> Option<Battery> {
            Some(self.battery)
        }
        fn heat(&self) -> Heat {
            self.heat
        }
        fn screens(&self) -> Screens {
            self.screens
        }
        fn switch(&self) -> Option<bool> {
            Some(self.switch)
        }
        fn set_switch(&mut self, on: bool) -> Result<(), String> {
            if self.switch_stuck {
                return Err("no permission".to_string());
            }
            self.switch = on;
            Ok(())
        }
        fn screen_off(&mut self) {
            self.screens.builtin_lit = false;
        }
        fn sleep_now(&mut self) {
            assert!(!self.switch, "asked to sleep with the switch still on");
            self.slept += 1;
        }
        fn working_sessions(&mut self) -> Result<Vec<String>, String> {
            self.claude.clone()
        }
    }

    fn engine() -> Engine<Fake> {
        Engine::new(Fake {
            time: 100_000,
            lid_closed: false,
            battery: Battery {
                percent: 80,
                plugged_in: false,
            },
            heat: Heat::Normal,
            screens: Screens {
                builtin_lit: true,
                external: false,
            },
            switch: false,
            switch_stuck: false,
            claude: Ok(Vec::new()),
            slept: 0,
        })
    }

    impl Engine<Fake> {
        /// Lets `secs` pass, checking every three seconds like the real loop does.
        fn run(&mut self, secs: u64) -> (Status, Vec<Action>) {
            let end = self.machine.time + secs;
            let mut all = Vec::new();
            loop {
                let (status, did) = self.check(Mode::WhileWorking);
                all.extend(did);
                if self.machine.time >= end {
                    return (status, all);
                }
                self.machine.time = (self.machine.time + 3).min(end);
            }
        }
        fn claude_works(&mut self) {
            self.machine.claude = Ok(vec!["Fix the login page".to_string()]);
        }
        fn claude_stops(&mut self) {
            self.machine.claude = Ok(Vec::new());
        }
    }

    #[test]
    fn leaves_the_mac_alone_when_claude_is_not_working() {
        let (status, did) = engine().run(3_600);
        assert!(!status.awake);
        assert_eq!(did, []);
    }

    #[test]
    fn a_whole_evening_with_the_lid_closed() {
        let mut e = engine();
        e.claude_works();
        assert_eq!(e.run(0).1, [Action::SwitchOn]);

        // Lid closes: screen goes off once, and the Mac stays awake for hours.
        e.machine.lid_closed = true;
        let (status, did) = e.run(3 * 3_600);
        assert!(status.awake);
        assert_eq!(did, [Action::ScreenOff]);

        // The charger is what used to break Amphetamine. It can light the screen again.
        e.machine.battery.plugged_in = true;
        e.machine.screens.builtin_lit = true;
        let (status, did) = e.run(60);
        assert!(status.awake);
        assert_eq!(did, [Action::ScreenOff]);

        // Claude finishes: fifteen more minutes, then the Mac is put to sleep.
        e.claude_stops();
        let (status, did) = e.run(GRACE_SECS - 10);
        assert!(status.awake);
        assert_eq!(did, []);
        let (status, did) = e.run(20);
        assert!(!status.awake);
        assert_eq!(did, [Action::SwitchOff, Action::SleepNow]);

        // Briefly awake overnight for maintenance: it isn't sent to sleep again.
        assert_eq!(e.run(60).1, []);
        assert_eq!(e.machine.slept, 1);
    }

    #[test]
    fn never_puts_the_mac_to_sleep_with_the_lid_open() {
        let mut e = engine();
        e.claude_works();
        e.run(60);
        e.claude_stops();
        assert_eq!(e.run(GRACE_SECS + 60).1, [Action::SwitchOff]);
        assert_eq!(e.machine.slept, 0);
    }

    #[test]
    fn leaves_the_screens_alone_when_an_external_one_is_connected() {
        let mut e = engine();
        e.machine.screens.external = true;
        e.claude_works();
        e.machine.lid_closed = true;
        assert_eq!(e.run(120).1, [Action::SwitchOn]);
        e.claude_stops();
        assert_eq!(e.run(GRACE_SECS + 60).1, [Action::SwitchOff]);
    }

    #[test]
    fn low_battery_with_the_lid_closed_puts_it_to_sleep_mid_task() {
        let mut e = engine();
        e.claude_works();
        e.machine.lid_closed = true;
        e.run(60);
        e.machine.battery.percent = 10;
        let (status, did) = e.run(60);
        assert_eq!(status.verdict, Verdict::LowBattery { percent: 10 });
        assert_eq!(did, [Action::SwitchOff, Action::SleepNow]);
    }

    #[test]
    fn heat_with_the_lid_closed_puts_it_to_sleep_and_keeps_it_there() {
        let mut e = engine();
        e.claude_works();
        e.machine.lid_closed = true;
        e.run(60);
        e.machine.heat = Heat::High;
        assert_eq!(e.run(HOT_SECS - 10).1, []);
        assert_eq!(e.run(20).1, [Action::SwitchOff, Action::SleepNow]);

        // Cooled down in the bag: still asleep. Lid opened: carries on.
        e.machine.heat = Heat::Normal;
        assert_eq!(e.run(3_600).1, []);
        e.machine.lid_closed = false;
        assert_eq!(e.run(3).1, [Action::SwitchOn]);
    }

    #[test]
    fn puts_the_switch_back_if_something_else_changes_it() {
        let mut e = engine();
        e.claude_works();
        e.run(60);
        e.machine.switch = false;
        let (status, did) = e.run(3);
        assert!(status.awake);
        assert_eq!(did, [Action::SwitchOn]);
    }

    #[test]
    fn cleans_up_a_switch_left_on_by_a_crash() {
        let mut e = engine();
        e.machine.switch = true;
        assert_eq!(e.run(0).1, [Action::SwitchOff]);
    }

    #[test]
    fn says_so_when_the_switch_will_not_move_and_does_not_hammer_it() {
        let mut e = engine();
        e.machine.switch_stuck = true;
        e.claude_works();
        let (status, did) = e.run(29);
        assert!(!status.awake, "must not claim to be awake");
        assert_eq!(status.problem.as_deref(), Some("no permission"));
        assert_eq!(did, [Action::SwitchFailed("no permission".to_string())]);

        // Fixed (setup has been run): recovers by itself and clears the message.
        e.machine.switch_stuck = false;
        let (status, did) = e.run(6);
        assert!(status.awake);
        assert_eq!(status.problem, None);
        assert_eq!(did, [Action::SwitchOn]);
    }

    #[test]
    fn a_failed_answer_from_claude_uses_the_grace_time_then_lets_go() {
        let mut e = engine();
        e.claude_works();
        e.run(60);
        e.machine.claude = Err("Claude Code didn't answer".to_string());
        let (status, did) = e.run(60);
        assert!(status.awake);
        assert!(status.problem.is_some());
        assert_eq!(did, []);
        assert!(!e.run(GRACE_SECS).0.awake);
    }

    #[test]
    fn quitting_puts_normal_sleep_back() {
        let mut e = engine();
        e.claude_works();
        e.run(60);
        assert_eq!(e.stop(), [Action::SwitchOff]);
        assert!(!e.machine.switch);
    }
}

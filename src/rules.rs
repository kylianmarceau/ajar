//! The one decision Ajar makes: should the Mac be kept awake right now?
//!
//! Plain data in, plain data out, so every rule is tested below without
//! touching the Mac's real sleep settings.

/// Stay awake this long after Claude finishes, so a reply from your phone still gets through.
pub const GRACE_SECS: u64 = 15 * 60;

/// A command Claude left running in the background counts as work, but only until
/// this long after Claude itself finished. A dev server would otherwise keep the
/// Mac awake for as long as it's left on.
pub const BACKGROUND_SECS: u64 = 2 * 60 * 60;

/// On battery, let the Mac sleep at this charge (percent)...
pub const BATTERY_FLOOR: u8 = 10;
/// ...and don't keep it awake again until it's back up to this, so it can't flicker at the edge.
pub const BATTERY_RESUME: u8 = 15;

/// Critical heat stops at once. High heat is normal for a while during a big
/// build, so it only counts once it has lasted this long.
pub const HOT_SECS: u64 = 10 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    WhileWorking,
    Always,
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heat {
    Normal,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub plugged_in: bool,
}

/// Everything the rules look at, read fresh on every check.
#[derive(Clone, Copy, Debug)]
pub struct Now {
    /// Seconds, on a clock that keeps running while the Mac is asleep.
    pub time: u64,
    pub mode: Mode,
    pub claude_working: bool,
    /// None on a Mac without a battery.
    pub battery: Option<Battery>,
    pub heat: Heat,
    pub lid_closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    // Keep the Mac awake.
    Working,
    JustFinished { secs_left: u64 },
    Always,
    // Let it sleep as normal.
    NotWorking,
    Never,
    LowBattery { percent: u8 },
    TooHot,
}

impl Verdict {
    pub fn keeps_awake(self) -> bool {
        matches!(
            self,
            Verdict::Working | Verdict::JustFinished { .. } | Verdict::Always
        )
    }

    /// True when a safety limit overruled something that wanted the Mac awake.
    pub fn is_limit(self) -> bool {
        matches!(self, Verdict::LowBattery { .. } | Verdict::TooHot)
    }
}

/// What has to be remembered from one check to the next.
#[derive(Debug, Default)]
pub struct Rules {
    last_working: Option<u64>,
    hot_since: Option<u64>,
    stopped_for_heat: bool,
    stopped_for_battery: bool,
}

impl Rules {
    pub fn decide(&mut self, now: &Now) -> Verdict {
        if now.claude_working {
            self.last_working = Some(now.time);
        }
        self.check_heat(now);
        self.check_battery(now);

        let wanted = match now.mode {
            Mode::Never => return Verdict::Never,
            Mode::Always => Verdict::Always,
            Mode::WhileWorking if now.claude_working => Verdict::Working,
            Mode::WhileWorking => match self.last_working.map(|t| now.time.saturating_sub(t)) {
                Some(since) if since < GRACE_SECS => Verdict::JustFinished {
                    secs_left: GRACE_SECS - since,
                },
                _ => return Verdict::NotWorking,
            },
        };

        // The limits come last so they overrule everything, "always" included.
        if self.stopped_for_heat {
            return Verdict::TooHot;
        }
        if self.stopped_for_battery
            && let Some(battery) = now.battery
        {
            return Verdict::LowBattery {
                percent: battery.percent,
            };
        }
        wanted
    }

    fn check_heat(&mut self, now: &Now) {
        match now.heat {
            Heat::Normal => self.hot_since = None,
            Heat::High | Heat::Critical => {
                self.hot_since.get_or_insert(now.time);
            }
        }
        let lasted = self.hot_since.map(|t| now.time.saturating_sub(t));
        let too_hot = now.heat == Heat::Critical || lasted.is_some_and(|secs| secs >= HOT_SECS);

        // After stopping for heat with the lid closed, wait until it's opened.
        // Otherwise the Mac would cool down, start again and heat back up, over
        // and over, quite possibly inside a bag.
        self.stopped_for_heat = too_hot || (self.stopped_for_heat && now.lid_closed);
    }

    fn check_battery(&mut self, now: &Now) {
        self.stopped_for_battery = match now.battery {
            Some(b) if !b.plugged_in => {
                b.percent <= BATTERY_FLOOR
                    || (self.stopped_for_battery && b.percent < BATTERY_RESUME)
            }
            _ => false,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 100_000;

    fn now(time: u64) -> Now {
        Now {
            time: START + time,
            mode: Mode::WhileWorking,
            claude_working: false,
            battery: Some(Battery {
                percent: 80,
                plugged_in: false,
            }),
            heat: Heat::Normal,
            lid_closed: false,
        }
    }

    fn working(time: u64) -> Now {
        Now {
            claude_working: true,
            ..now(time)
        }
    }

    fn on_battery(percent: u8, base: Now) -> Now {
        Now {
            battery: Some(Battery {
                percent,
                plugged_in: false,
            }),
            ..base
        }
    }

    #[test]
    fn normal_sleep_when_claude_has_not_worked() {
        assert_eq!(Rules::default().decide(&now(0)), Verdict::NotWorking);
    }

    #[test]
    fn awake_while_working_then_fifteen_minutes_then_normal() {
        let mut rules = Rules::default();
        assert_eq!(rules.decide(&working(0)), Verdict::Working);
        assert_eq!(rules.decide(&working(5_000)), Verdict::Working);
        assert_eq!(
            rules.decide(&now(5_003)),
            Verdict::JustFinished {
                secs_left: GRACE_SECS - 3
            }
        );
        assert!(rules.decide(&now(5_000 + GRACE_SECS - 1)).keeps_awake());
        assert_eq!(rules.decide(&now(5_000 + GRACE_SECS)), Verdict::NotWorking);
    }

    #[test]
    fn working_again_restarts_the_fifteen_minutes() {
        let mut rules = Rules::default();
        rules.decide(&working(0));
        rules.decide(&now(800));
        rules.decide(&working(850));
        assert!(rules.decide(&now(850 + GRACE_SECS - 1)).keeps_awake());
    }

    #[test]
    fn a_long_sleep_uses_up_the_fifteen_minutes() {
        let mut rules = Rules::default();
        rules.decide(&working(0));
        assert_eq!(rules.decide(&now(8 * 3600)), Verdict::NotWorking);
    }

    #[test]
    fn always_and_never_ignore_claude() {
        let mut rules = Rules::default();
        let always = Now {
            mode: Mode::Always,
            ..now(0)
        };
        let never = Now {
            mode: Mode::Never,
            ..working(0)
        };
        assert_eq!(rules.decide(&always), Verdict::Always);
        assert_eq!(rules.decide(&never), Verdict::Never);
    }

    #[test]
    fn low_battery_overrules_working_and_always() {
        let mut rules = Rules::default();
        assert_eq!(
            rules.decide(&on_battery(11, working(0))),
            Verdict::Working,
            "one percent above the floor is fine"
        );
        assert_eq!(
            rules.decide(&on_battery(10, working(3))),
            Verdict::LowBattery { percent: 10 }
        );
        let always = Now {
            mode: Mode::Always,
            ..on_battery(4, now(6))
        };
        assert_eq!(rules.decide(&always), Verdict::LowBattery { percent: 4 });
    }

    #[test]
    fn low_battery_does_not_flicker_at_the_edge() {
        let mut rules = Rules::default();
        rules.decide(&on_battery(10, working(0)));
        assert!(!rules.decide(&on_battery(11, working(3))).keeps_awake());
        assert!(!rules.decide(&on_battery(14, working(6))).keeps_awake());
        assert!(rules.decide(&on_battery(15, working(9))).keeps_awake());
    }

    #[test]
    fn plugging_in_lifts_the_battery_limit_at_once() {
        let mut rules = Rules::default();
        rules.decide(&on_battery(5, working(0)));
        let plugged_in = Now {
            battery: Some(Battery {
                percent: 5,
                plugged_in: true,
            }),
            ..working(3)
        };
        assert_eq!(rules.decide(&plugged_in), Verdict::Working);
    }

    #[test]
    fn low_battery_is_not_reported_when_nothing_wanted_it_awake() {
        assert_eq!(
            Rules::default().decide(&on_battery(5, now(0))),
            Verdict::NotWorking
        );
    }

    #[test]
    fn critical_heat_stops_at_once_but_high_heat_has_to_last() {
        let hot = |heat, time| Now {
            heat,
            ..working(time)
        };
        assert_eq!(
            Rules::default().decide(&hot(Heat::Critical, 0)),
            Verdict::TooHot
        );

        let mut rules = Rules::default();
        assert_eq!(rules.decide(&hot(Heat::High, 0)), Verdict::Working);
        assert_eq!(
            rules.decide(&hot(Heat::High, HOT_SECS - 1)),
            Verdict::Working
        );
        assert_eq!(rules.decide(&hot(Heat::High, HOT_SECS)), Verdict::TooHot);

        let mut brief = Rules::default();
        brief.decide(&hot(Heat::High, 0));
        brief.decide(&working(60));
        assert_eq!(
            brief.decide(&hot(Heat::High, HOT_SECS + 30)),
            Verdict::Working,
            "cooling down in between starts the count again"
        );
    }

    #[test]
    fn heat_stop_waits_for_the_lid_to_open() {
        let mut rules = Rules::default();
        let closed = |heat, time| Now {
            heat,
            lid_closed: true,
            ..working(time)
        };
        assert_eq!(rules.decide(&closed(Heat::Critical, 0)), Verdict::TooHot);
        assert_eq!(
            rules.decide(&closed(Heat::Normal, 3_600)),
            Verdict::TooHot,
            "cooled down, but still closed"
        );
        assert_eq!(
            rules.decide(&working(3_603)),
            Verdict::Working,
            "lid opened"
        );
    }

    #[test]
    fn a_mac_without_a_battery_has_no_battery_limit() {
        let desktop = Now {
            battery: None,
            ..working(0)
        };
        assert_eq!(Rules::default().decide(&desktop), Verdict::Working);
    }
}

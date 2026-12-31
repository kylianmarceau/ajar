//! The real Mac: reads its state from macOS and flips the no-sleep switch.

use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayIsAsleep, CGDisplayIsBuiltin, CGError, CGGetOnlineDisplayList,
};
use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState};
use objc2_io_kit::{
    IOPSCopyPowerSourcesInfo, IOPSCopyPowerSourcesList, IOPSGetPowerSourceDescription,
    IORegistryEntryCreateCFProperty, IOServiceGetMatchingService, IOServiceMatching, io_service_t,
    kIOMainPortDefault,
};

use crate::claude::Claude;
use crate::engine::{Machine, Screens};
use crate::rules::{Battery, Heat};
use crate::run::run;

const PMSET: &str = "/usr/bin/pmset";
const TIME_LIMIT: Duration = Duration::from_secs(10);

pub struct Mac {
    /// macOS's power manager, which knows about the lid and the switch.
    power: io_service_t,
    claude: Claude,
}

impl Mac {
    pub fn new(home: PathBuf) -> Self {
        let power = unsafe {
            let name = IOServiceMatching(c"IOPMrootDomain".as_ptr());
            let name = name.map(|n| CFRetained::cast_unchecked::<CFDictionary>(n));
            IOServiceGetMatchingService(kIOMainPortDefault, name)
        };
        Mac {
            power,
            claude: Claude::new(home),
        }
    }

    fn power_flag(&self, name: &str) -> Option<bool> {
        let name = CFString::from_str(name);
        let value = unsafe { IORegistryEntryCreateCFProperty(self.power, Some(&name), None, 0) }?;
        Some(value.downcast_ref::<CFBoolean>()?.as_bool())
    }
}

impl Machine for Mac {
    fn time(&self) -> u64 {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // On macOS this clock includes time spent asleep.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC_RAW, &mut now) };
        now.tv_sec as u64
    }

    fn lid_closed(&self) -> bool {
        self.power_flag("AppleClamshellState").unwrap_or(false)
    }

    fn battery(&self) -> Option<Battery> {
        let info = IOPSCopyPowerSourcesInfo()?;
        let sources = unsafe { IOPSCopyPowerSourcesList(Some(&info)) }?;
        let sources = unsafe { sources.cast_unchecked::<CFType>() };
        for source in sources.iter() {
            let details = unsafe { IOPSGetPowerSourceDescription(Some(&info), Some(&source)) }?;
            let details = unsafe { details.cast_unchecked::<CFString, CFType>() };
            let text = |key: &str| {
                let value = details.get(&CFString::from_str(key))?;
                Some(value.downcast_ref::<CFString>()?.to_string())
            };
            let number = |key: &str| {
                let value = details.get(&CFString::from_str(key))?;
                value.downcast_ref::<CFNumber>()?.as_i64()
            };
            if text("Type").as_deref() != Some("InternalBattery") {
                continue;
            }
            let full = number("Max Capacity").filter(|&n| n > 0)?;
            return Some(Battery {
                percent: (number("Current Capacity")? * 100 / full).clamp(0, 100) as u8,
                plugged_in: text("Power Source State").as_deref() != Some("Battery Power"),
            });
        }
        None
    }

    fn heat(&self) -> Heat {
        match NSProcessInfo::processInfo().thermalState() {
            NSProcessInfoThermalState::Critical => Heat::Critical,
            NSProcessInfoThermalState::Serious => Heat::High,
            _ => Heat::Normal,
        }
    }

    fn screens(&self) -> Screens {
        let mut ids: [CGDirectDisplayID; 16] = [0; 16];
        let mut count = 0;
        let result = unsafe { CGGetOnlineDisplayList(16, ids.as_mut_ptr(), &mut count) };
        let ids = match result {
            CGError::Success => &ids[..count as usize],
            _ => &[],
        };
        Screens {
            builtin_lit: ids
                .iter()
                .any(|&id| CGDisplayIsBuiltin(id) && !CGDisplayIsAsleep(id)),
            external: ids.iter().any(|&id| !CGDisplayIsBuiltin(id)),
        }
    }

    fn switch(&self) -> Option<bool> {
        self.power_flag("SleepDisabled")
    }

    /// Needs the permission from packaging/permission.sh.
    fn set_switch(&mut self, on: bool) -> Result<(), String> {
        let value = if on { "1" } else { "0" };
        run(
            Command::new("/usr/bin/sudo").args(["-n", PMSET, "-a", "disablesleep", value]),
            TIME_LIMIT,
        )
        .map_err(|_| {
            "Ajar isn't allowed to change sleep. Quit it and open it again to fix that".to_string()
        })?;

        // macOS takes a moment to act on it.
        let started = Instant::now();
        while self.switch() != Some(on) && started.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    fn screen_off(&mut self) {
        let _ = run(Command::new(PMSET).arg("displaysleepnow"), TIME_LIMIT);
    }

    fn sleep_now(&mut self) {
        let _ = run(Command::new(PMSET).arg("sleepnow"), TIME_LIMIT);
    }

    fn working_sessions(&mut self) -> Result<Vec<String>, String> {
        let time = self.time();
        self.claude.working_sessions(time)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the real Mac without changing anything, and checks it against Apple's own tools.
    #[test]
    fn reads_match_what_macos_says() {
        let mac = Mac::new(PathBuf::from("/"));
        let said = |program: &str, args: &[&str]| {
            let output = run(Command::new(program).args(args), TIME_LIMIT).unwrap();
            String::from_utf8_lossy(&output).into_owned()
        };

        let registry = said("/usr/sbin/ioreg", &["-r", "-k", "SleepDisabled", "-d", "1"]);
        assert_eq!(
            mac.switch(),
            Some(registry.contains("\"SleepDisabled\" = Yes"))
        );
        assert_eq!(
            mac.lid_closed(),
            registry.contains("\"AppleClamshellState\" = Yes")
        );

        let power = said(PMSET, &["-g", "batt"]);
        match mac.battery() {
            Some(battery) => {
                let percent = format!("\t{}%;", battery.percent);
                assert!(power.contains(&percent), "{percent:?} not in {power}");
                assert_eq!(battery.plugged_in, power.contains("'AC Power'"));
            }
            None => assert!(!power.contains("InternalBattery")),
        }
    }

    #[test]
    fn the_clock_moves() {
        let mac = Mac::new(PathBuf::from("/"));
        let start = mac.time();
        thread::sleep(Duration::from_millis(1_100));
        assert!(mac.time() > start);
    }
}

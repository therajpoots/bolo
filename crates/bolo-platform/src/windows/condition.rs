//! How the computer is: its battery, and whether somebody uses it.

use std::time::Duration;

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use crate::Battery;

/// Windows' number for "there is none" and for "unknown".
const NO_BATTERY: u8 = 128;
const UNKNOWN: u8 = 255;

pub fn battery() -> Option<Battery> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: a plain query into a structure of the right size.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    let is_there = status.BatteryFlag != UNKNOWN && status.BatteryFlag & NO_BATTERY == 0;
    (is_there && status.BatteryLifePercent <= 100).then_some(Battery {
        percent: status.BatteryLifePercent,
        is_plugged_in: status.ACLineStatus == 1,
    })
}

pub fn unused_for() -> Option<Duration> {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..LASTINPUTINFO::default()
    };
    // SAFETY: a plain query; the structure says how large it is.
    unsafe {
        GetLastInputInfo(&mut last).ok().ok()?;
        // Both begin again at zero after 49 days.
        let passed = GetTickCount().wrapping_sub(last.dwTime);
        Some(Duration::from_millis(u64::from(passed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_values_make_sense() {
        if let Some(battery) = battery() {
            assert!(battery.percent <= 100);
        }
        assert!(unused_for().is_none_or(|time| time < Duration::from_secs(50 * 24 * 3_600)));
    }
}

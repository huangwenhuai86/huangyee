//! Auto dark mode: switches the Windows light and dark theme by a fixed
//! schedule or by sunrise and sunset. Brightness is not touched.
//!
//! A worker thread wakes every [`CHECK_SECS`] seconds, reloads the config
//! when `config.toml` changes, and applies the theme for the current slot.
//! A manual switch (Command::LightMode) is respected until the schedule
//! calls for that same slot again.

use std::sync::Mutex;
use std::time::Duration;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, RRF_RT_REG_DWORD, REG_DWORD,
};
use windows::Win32::System::SystemInformation::{
    GetLocalTime,
};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
};

/// How often the worker re-checks the clock and the config.
pub const CHECK_SECS: u64 = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Light,
    Dark,
}

impl Slot {
    pub fn from_light(light: bool) -> Slot {
        if light {
            Slot::Light
        } else {
            Slot::Dark
        }
    }
}

/// The slot the user forced by hand, if any. Cleared when the schedule
/// agrees with the current theme, so nothing is left to respect.
static MANUAL: Mutex<Option<Slot>> = Mutex::new(None);

/// Remember that the user switched the theme by hand.
pub fn note_manual(slot: Slot) {
    if let Ok(mut manual) = MANUAL.lock() {
        *manual = Some(slot);
    }
}

/// Parse "HH:MM" (24-hour) into minutes since midnight.
pub fn parse_hhmm(text: &str) -> Option<u16> {
    let (hour, minute) = text.trim().split_once(':')?;
    let hour: i32 = hour.trim().parse().ok()?;
    let minute: i32 = minute.trim().parse().ok()?;
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) {
        return None;
    }
    Some((hour * 60 + minute) as u16)
}

/// Whether a latitude or longitude field is empty or a number in range.
pub fn coordinate_ok(key: &str, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return true;
    }
    let Ok(value) = text.parse::<f64>() else {
        return false;
    };
    let limit = if key == "dark_mode_lat" { 90.0 } else { 180.0 };
    value.abs() <= limit
}

/// The slot for `now` (minutes since midnight) between `light_at` and
/// `dark_at`. Equal times mean light all day. `light_at < dark_at` is a
/// normal day; `light_at > dark_at` wraps past midnight.
pub fn slot_for(now: u16, light_at: u16, dark_at: u16) -> Slot {
    if light_at == dark_at {
        return Slot::Light;
    }
    let light = if light_at < dark_at {
        now >= light_at && now < dark_at
    } else {
        now >= light_at || now < dark_at
    };
    Slot::from_light(light)
}

/// Effective light and dark start times in minutes, after the schedule
/// type and the sunrise/sunset offsets. None when a time is unreadable or
/// the sun schedule has no sun times yet.
pub fn effective_times(
    schedule: &str,
    light_at: &str,
    dark_at: &str,
    sunrise_offset: i64,
    sunset_offset: i64,
    sun: Option<(u16, u16)>,
) -> Option<(u16, u16)> {
    match schedule {
        "sun" => {
            let (sunrise, sunset) = sun?;
            Some((
                (i32::from(sunrise) + sunrise_offset as i32).rem_euclid(1440) as u16,
                (i32::from(sunset) + sunset_offset as i32).rem_euclid(1440) as u16,
            ))
        }
        _ => {
            let light = parse_hhmm(light_at)?;
            let dark = parse_hhmm(dark_at)?;
            Some((light, dark))
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    Apply,
    Hold,
    Idle,
}

/// What to do with a desired slot: apply it, hold for a manual switch, or
/// stay idle. Returns the action and the manual record that survives.
fn decide(desired: Slot, current: Slot, manual: Option<Slot>) -> (Action, Option<Slot>) {
    if desired == current {
        return (Action::Idle, None);
    }
    match manual {
        None => (Action::Apply, None),
        Some(slot) if slot == desired => (Action::Apply, None),
        Some(slot) => (Action::Hold, Some(slot)),
    }
}

fn day_of_year(year: i32, month: i32, day: i32) -> i32 {
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    let cumulative = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let month = month.clamp(1, 12) as usize - 1;
    cumulative[month] + day + if leap && month > 1 { 1 } else { 0 }
}

/// NOAA solar calculation for sunrise and sunset in local minutes since
/// midnight (accuracy about one to two minutes), as in AutoLumi's sun.rs.
pub fn calc_sunrise_sunset(
    year: i32,
    month: i32,
    day: i32,
    lat_deg: f64,
    lon_deg: f64,
    tz_offset_min: i32,
) -> (u16, u16) {
    let doy = day_of_year(year, month, day) as f64;
    let pi = std::f64::consts::PI;
    let deg2rad = pi / 180.0;
    let rad2deg = 180.0 / pi;
    let gamma = (2.0 * pi / 365.0) * (doy - 1.0);
    let eqtime = 229.18
        * (0.000075
            + 0.001868 * gamma.cos()
            - 0.032077 * gamma.sin()
            - 0.014615 * (2.0 * gamma).cos()
            - 0.040849 * (2.0 * gamma).sin());
    let decl = 0.006918
        - 0.399912 * gamma.cos()
        + 0.070257 * gamma.sin()
        - 0.006758 * (2.0 * gamma).cos()
        + 0.000907 * (2.0 * gamma).sin()
        - 0.002697 * (3.0 * gamma).cos()
        + 0.00148 * (3.0 * gamma).sin();
    let lat = lat_deg.clamp(-89.0, 89.0) * deg2rad;
    let zenith = 90.833 * deg2rad;
    let cos_ha = (zenith.cos() / (lat.cos() * decl.cos())) - lat.tan() * decl.tan();
    let ha_deg = cos_ha.clamp(-0.999, 0.999).acos() * rad2deg;
    let sunrise_utc = 720.0 - 4.0 * (lon_deg + ha_deg) - eqtime;
    let sunset_utc = 720.0 - 4.0 * (lon_deg - ha_deg) - eqtime;
    let to_local = |utc_min: f64| -> u16 {
        ((utc_min + f64::from(tz_offset_min)).round() as i32).rem_euclid(1440) as u16
    };
    (to_local(sunrise_utc), to_local(sunset_utc))
}

/// Local offset from UTC in minutes (UTC+8 becomes 480), from the Windows
/// time zone information.
pub fn local_utc_offset_minutes() -> i32 {
    unsafe {
        let mut tzi = TIME_ZONE_INFORMATION::default();
        let mode = GetTimeZoneInformation(&mut tzi);
        let extra = match mode {
            2 => tzi.StandardBias,
            3 => tzi.DaylightBias,
            _ => 0,
        };
        -(tzi.Bias + extra)
    }
}

/// Configured latitude and longitude, or an estimate from the time zone:
/// latitude 35 (the middle of the populated latitudes) and longitude from
/// the zone, as AutoLumi does when no coordinates are saved.
fn location(lat_text: &str, lon_text: &str, tz_offset_min: i32) -> (f64, f64) {
    let lat = lat_text.trim().parse::<f64>().ok();
    let lon = lon_text.trim().parse::<f64>().ok();
    match (lat, lon) {
        (Some(lat), Some(lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
            (lat.clamp(-89.0, 89.0), lon)
        }
        _ => (35.0, (f64::from(tz_offset_min) / 4.0).clamp(-180.0, 180.0)),
    }
}

const PERSONALIZE: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
const PREVAILANCE: PCWSTR = w!("ColorPrevalence");
const PREVAILANCE_SAVED: PCWSTR = w!("ColorPrevalenceAutoSaved");

unsafe fn read_dword(key: HKEY, name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = 4u32;
    unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    Some(value)
}

/// Windows 11 may reset ColorPrevalence when the theme flips. Save it
/// before switching to light; restore it after switching to dark.
fn save_prevalence() {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PERSONALIZE,
            None,
            KEY_READ | KEY_WRITE,
            &mut key,
        )
        .is_err()
        {
            return;
        }
        if read_dword(key, PREVAILANCE_SAVED).is_none() {
            if let Some(value) = read_dword(key, PREVAILANCE) {
                let _ = RegSetValueExW(
                    key,
                    PREVAILANCE_SAVED,
                    None,
                    REG_DWORD,
                    Some(&value.to_le_bytes()),
                );
            }
        }
        let _ = RegCloseKey(key);
    }
}

fn restore_prevalence() {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PERSONALIZE,
            None,
            KEY_READ | KEY_WRITE,
            &mut key,
        )
        .is_err()
        {
            return;
        }
        if let Some(value) = read_dword(key, PREVAILANCE_SAVED) {
            let _ = RegSetValueExW(key, PREVAILANCE, None, REG_DWORD, Some(&value.to_le_bytes()));
            let _ = RegDeleteValueW(key, PREVAILANCE_SAVED);
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("ImmersiveColorSet").0 as isize),
                SMTO_ABORTIFHUNG,
                200,
                None,
            );
        }
        let _ = RegCloseKey(key);
    }
}

fn apply(slot: Slot) {
    let light = slot == Slot::Light;
    if light {
        save_prevalence();
    }
    if let Err(error) = crate::commands::appearance::set(light) {
        eprintln!("auto dark mode: {error}");
    }
    if !light {
        restore_prevalence();
    }
}

/// Start the auto dark mode worker. It runs until the process exits.
pub fn spawn_worker() {
    std::thread::spawn(run_worker);
}

fn run_worker() {
    let mut mtime = crate::config::Config::modified();
    let mut config = crate::config::Config::load().0;
    let mut sun_cache: Option<((i32, u16, u16), (u16, u16))> = None;
    loop {
        std::thread::sleep(Duration::from_secs(CHECK_SECS));
        let modified = crate::config::Config::modified();
        if modified != mtime {
            mtime = modified;
            config = crate::config::Config::load().0;
            sun_cache = None;
        }
        if !config.dark_mode_auto {
            continue;
        }
        let Some((light_at, dark_at)) = effective_times(
            &config.dark_mode_schedule,
            &config.dark_mode_light_at,
            &config.dark_mode_dark_at,
            config.dark_mode_sunrise_offset,
            config.dark_mode_sunset_offset,
            sun_times(&config, &mut sun_cache),
        ) else {
            continue;
        };
        let now = local_minutes();
        let desired = slot_for(now, light_at, dark_at);
        let current = match crate::commands::appearance::read() {
            Some([light, _]) => Slot::from_light(light),
            _ => Slot::Dark,
        };
        let action = if let Ok(mut manual) = MANUAL.lock() {
            let (action, next) = decide(desired, current, *manual);
            *manual = next;
            action
        } else {
            decide(desired, current, None).0
        };
        if action == Action::Apply {
            apply(desired);
        }
    }
}

fn local_minutes() -> u16 {
    let local = unsafe { GetLocalTime() };
    u16::from(local.wHour) * 60 + u16::from(local.wMinute)
}

/// Today's sunrise and sunset in local minutes, cached per calendar day.
fn sun_times(
    config: &crate::config::Config,
    cache: &mut Option<((i32, u16, u16), (u16, u16))>,
) -> Option<(u16, u16)> {
    let local = unsafe { GetLocalTime() };
    let today = (i32::from(local.wYear), local.wMonth, local.wDay);
    if let Some((day, times)) = cache {
        if *day == today {
            return Some(*times);
        }
    }
    let tz = local_utc_offset_minutes();
    let (lat, lon) = location(&config.dark_mode_lat, &config.dark_mode_lon, tz);
    let times = calc_sunrise_sunset(
        today.0,
        i32::from(today.1),
        i32::from(today.2),
        lat,
        lon,
        tz,
    );
    *cache = Some((today, times));
    Some(times)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_24_hour_times() {
        assert_eq!(parse_hhmm("07:00"), Some(420));
        assert_eq!(parse_hhmm("19:30"), Some(1170));
        assert_eq!(parse_hhmm("0:00"), Some(0));
        assert_eq!(parse_hhmm("23:59"), Some(1439));
        assert_eq!(parse_hhmm("24:00"), None);
        assert_eq!(parse_hhmm("07:60"), None);
        assert_eq!(parse_hhmm("noon"), None);
        assert_eq!(parse_hhmm(""), None);
    }

    #[test]
    fn slot_between_two_times() {
        // Light 07:00, dark 19:00.
        assert_eq!(slot_for(419, 420, 1140), Slot::Dark);
        assert_eq!(slot_for(420, 420, 1140), Slot::Light);
        assert_eq!(slot_for(1139, 420, 1140), Slot::Light);
        assert_eq!(slot_for(1140, 420, 1140), Slot::Dark);
    }

    #[test]
    fn slot_wraps_past_midnight() {
        // Light 19:00, dark 07:00.
        assert_eq!(slot_for(1140, 1140, 420), Slot::Light);
        assert_eq!(slot_for(0, 1140, 420), Slot::Light);
        assert_eq!(slot_for(419, 1140, 420), Slot::Light);
        assert_eq!(slot_for(420, 1140, 420), Slot::Dark);
        assert_eq!(slot_for(1139, 1140, 420), Slot::Dark);
    }

    #[test]
    fn equal_times_mean_light_all_day() {
        assert_eq!(slot_for(0, 600, 600), Slot::Light);
        assert_eq!(slot_for(1439, 600, 600), Slot::Light);
    }

    #[test]
    fn effective_times_apply_offsets_and_wrap() {
        // A fixed schedule ignores the sun.
        let fixed = effective_times("fixed", "07:00", "19:00", 30, -30, Some((100, 1300)));
        assert_eq!(fixed, Some((420, 1140)));
        // Sun schedule with offsets.
        let sun = effective_times("sun", "07:00", "19:00", 30, -60, Some((330, 1230)));
        assert_eq!(sun, Some((360, 1170)));
        // Offsets can wrap past midnight.
        let wrap = effective_times("sun", "", "", -30, -30, Some((10, 20)));
        assert_eq!(wrap, Some((1420, 1430)));
        // No sun times yet.
        assert_eq!(effective_times("sun", "07:00", "19:00", 0, 0, None), None);
        // Unreadable fixed text.
        assert_eq!(effective_times("fixed", "7", "19:00", 0, 0, None), None);
    }

    #[test]
    fn manual_switch_is_respected_until_the_schedule_catches_up() {
        assert_eq!(decide(Slot::Dark, Slot::Light, None), (Action::Apply, None));
        assert_eq!(
            decide(Slot::Dark, Slot::Light, Some(Slot::Dark)),
            (Action::Apply, None)
        );
        assert_eq!(
            decide(Slot::Dark, Slot::Light, Some(Slot::Light)),
            (Action::Hold, Some(Slot::Light))
        );
        // The schedule agrees with the theme: nothing to respect.
        assert_eq!(
            decide(Slot::Light, Slot::Light, Some(Slot::Dark)),
            (Action::Idle, None)
        );
        assert_eq!(decide(Slot::Dark, Slot::Dark, None), (Action::Idle, None));
    }

    #[test]
    fn day_of_year_counts_leap_days() {
        assert_eq!(day_of_year(2024, 1, 1), 1);
        assert_eq!(day_of_year(2024, 3, 1), 61);
        assert_eq!(day_of_year(2023, 3, 1), 60);
        assert_eq!(day_of_year(2024, 2, 29), 60);
        assert_eq!(day_of_year(2024, 12, 31), 366);
    }

    #[test]
    fn sunrise_and_sunset_match_noaa_references() {
        // New York, 2024-06-21: sunrise about 05:25 EDT, sunset about 20:31.
        let (sunrise, sunset) = calc_sunrise_sunset(2024, 6, 21, 40.0, -74.0, -240);
        assert!((318..=332).contains(&sunrise), "sunrise {sunrise}");
        assert!((1224..=1238).contains(&sunset), "sunset {sunset}");
        assert!(sunrise < sunset);
    }

    #[test]
    fn location_falls_back_to_the_time_zone() {
        assert_eq!(location("40.0", "-74.0", -240), (40.0, -74.0));
        assert_eq!(location("", "", -480), (35.0, -120.0));
        // An out-of-range latitude falls back to the estimate.
        assert_eq!(location("95.0", "0.0", 0), (35.0, 0.0));
    }

    #[test]
    fn coordinate_validation() {
        assert!(coordinate_ok("dark_mode_lat", ""));
        assert!(coordinate_ok("dark_mode_lat", " 40.0 "));
        assert!(!coordinate_ok("dark_mode_lat", "95.0"));
        assert!(!coordinate_ok("dark_mode_lon", "abc"));
        assert!(coordinate_ok("dark_mode_lon", "-180"));
        assert!(!coordinate_ok("dark_mode_lon", "180.5"));
    }

    #[test]
    fn new_keys_default_through_the_fallbacks() {
        let config = crate::config::Config::parse("").expect("default config parses");
        assert!(!config.dark_mode_auto);
        assert_eq!(config.dark_mode_schedule, "fixed");
        assert_eq!(config.dark_mode_light_at, "07:00");
        assert_eq!(config.dark_mode_dark_at, "19:00");
        assert_eq!(config.dark_mode_sunrise_offset, 0);
        assert_eq!(config.dark_mode_sunset_offset, 0);
        assert_eq!(config.dark_mode_lat, "");
        assert_eq!(config.dark_mode_lon, "");
    }
}

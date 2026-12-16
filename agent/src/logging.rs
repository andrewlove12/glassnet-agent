//! Logging: one line per event to stdout (journald captures it under systemd) and, when set, an append-only file
//! (the Windows service has no console, so its log lives in ProgramData). The file is rotated once it passes 5 MB.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;

static FILE: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// Log to a file as well as stdout. Only the Windows service uses this; Linux logs to journald via stdout.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn set_file(path: Option<PathBuf>) {
    if let Some(p) = &path {
        if fs::metadata(p)
            .map(|m| m.len() > MAX_FILE_BYTES)
            .unwrap_or(false)
        {
            let _ = fs::rename(p, p.with_extension("log.1"));
        }
    }
    let slot = FILE.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = slot.lock() {
        *g = path;
    }
}

pub fn log(level: &str, msg: &str) {
    let line = format!("{} {:<5} {}", timestamp(unix_now()), level, msg);
    // Ignore write errors: a service without a console has no usable stdout.
    let _ = writeln!(io::stdout(), "{line}");
    if let Some(slot) = FILE.get() {
        if let Ok(g) = slot.lock() {
            if let Some(p) = g.as_ref() {
                if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(p) {
                    let _ = writeln!(f, "{line}");
                }
            }
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "YYYY-MM-DD HH:MM:SS" in UTC.
pub fn timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's algorithm, proleptic Gregorian calendar.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[macro_export]
macro_rules! info {
    ($($arg:tt)*) => { $crate::logging::log("INFO", &format!($($arg)*)) };
}

#[macro_export]
macro_rules! warn_log {
    ($($arg:tt)*) => { $crate::logging::log("WARN", &format!($($arg)*)) };
}

#[macro_export]
macro_rules! error_log {
    ($($arg:tt)*) => { $crate::logging::log("ERROR", &format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29)); // leap day
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    #[test]
    fn timestamp_format() {
        assert_eq!(timestamp(0), "1970-01-01 00:00:00");
        assert_eq!(timestamp(19_723 * 86_400 + 3661), "2024-01-01 01:01:01");
    }
}

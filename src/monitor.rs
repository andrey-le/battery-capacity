//! Periodic battery sampling into a CSV file.
//!
//! `--monitor <seconds>` prints the battery report and then samples
//! `BatteryStatus` once per second until the measurement window expires or the
//! user presses Ctrl-C. Every sample is appended to a CSV file named after the
//! local start time.
//!
//! Sign convention: current and power are positive while the battery is
//! discharging (the laptop runs from the battery) and negative while it is
//! charging. The direction is taken from the `Charging`/`Discharging` flags of
//! `BatteryStatus`, so the driver decides it, not the sign of the raw rate.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::battery::{Instance, Wmi};
use crate::error::AppError;

/// Set by the console control handler when the user presses Ctrl-C.
static STOP: AtomicBool = AtomicBool::new(false);

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const STOP_POLL: Duration = Duration::from_millis(100);

const STATUS_PROPERTIES: &[&str] = &[
    "Voltage",
    "ChargeRate",
    "DischargeRate",
    "Charging",
    "Discharging",
];

const CSV_HEADER: &str = "timestamp,voltage_mv,current_ma,power_mw\r\n";

/// Placeholder for a value the driver did not provide.
const DASH: &str = "—";

/// Win32 `SYSTEMTIME`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct WinSystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetLocalTime(time: *mut WinSystemTime);
    fn SetConsoleCtrlHandler(
        handler: Option<unsafe extern "system" fn(u32) -> i32>,
        add: i32,
    ) -> i32;
}

unsafe extern "system" fn handle_ctrl(_ctrl_type: u32) -> i32 {
    STOP.store(true, Ordering::SeqCst);
    // TRUE: the event is handled, do not terminate the process.
    1
}

/// One row of the CSV file.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Sample {
    voltage_mv: Option<u32>,
    current_ma: Option<f64>,
    power_mw: Option<i64>,
}

/// What a finished monitoring session produced.
pub struct MonitorOutcome {
    pub path: PathBuf,
    pub rows: u64,
    pub elapsed: Duration,
    pub interrupted: bool,
}

/// Samples the battery until the window expires or Ctrl-C is pressed.
pub fn run(wmi: &Wmi, seconds: Option<u64>) -> Result<MonitorOutcome, AppError> {
    STOP.store(false, Ordering::SeqCst);
    let handler_registered = unsafe { SetConsoleCtrlHandler(Some(handle_ctrl), 1) } != 0;

    let result = (|| {
        // Without BatteryStatus there is nothing to sample, so fail before the
        // user waits for an empty file.
        if wmi.instances("BatteryStatus", STATUS_PROPERTIES)?.is_empty() {
            return Err(AppError::Monitor(
                "WMI-класс BatteryStatus не вернул ни одного экземпляра".to_string(),
            ));
        }
        run_inner(seconds, Path::new("."), || read_sample(wmi))
    })();

    if handler_registered {
        unsafe {
            SetConsoleCtrlHandler(Some(handle_ctrl), 0);
        }
    }
    result
}

fn run_inner<F>(
    seconds: Option<u64>,
    directory: &Path,
    mut sampler: F,
) -> Result<MonitorOutcome, AppError>
where
    F: FnMut() -> Result<Sample, AppError>,
{
    let started_at = local_time();
    let path = unique_path(directory, &file_stem(&started_at));
    let file = File::create(&path).map_err(|error| {
        AppError::Monitor(format!("не удалось создать {}: {error}", path.display()))
    })?;
    let mut writer = BufWriter::new(file);
    writer
        .write_all(CSV_HEADER.as_bytes())
        .map_err(write_error)?;

    match seconds {
        Some(seconds) => println!(
            "Мониторинг: {} ({seconds} с, Ctrl-C — остановить)",
            path.display()
        ),
        None => println!("Мониторинг: {} (до Ctrl-C)", path.display()),
    }
    println!(
        "{:<19}  {:>10}  {:>10}  {:>9}",
        "Время", "Напряжение", "Ток", "Мощность"
    );
    let _ = std::io::stdout().flush();

    let limit = seconds.map(Duration::from_secs);
    let start = Instant::now();
    let mut next = start;
    let mut rows = 0u64;
    let mut interrupted = false;

    loop {
        if STOP.load(Ordering::SeqCst) {
            interrupted = true;
            break;
        }
        if limit.is_some_and(|limit| start.elapsed() >= limit) {
            break;
        }

        let sample = sampler()?;
        let timestamp = format_timestamp(&local_time());
        writer
            .write_all(format_row(&timestamp, &sample).as_bytes())
            .map_err(write_error)?;
        writer.flush().map_err(write_error)?;
        println!("{}", format_console_row(&timestamp, &sample));
        let _ = std::io::stdout().flush();
        rows += 1;

        next += SAMPLE_INTERVAL;
        let now = Instant::now();
        if next <= now {
            // The sample took longer than the interval; resynchronise instead
            // of writing a burst of catch-up rows.
            next = now + SAMPLE_INTERVAL;
        }
        while Instant::now() < next {
            if STOP.load(Ordering::SeqCst) {
                break;
            }
            let remaining = next.saturating_duration_since(Instant::now());
            std::thread::sleep(remaining.min(STOP_POLL));
        }
    }

    writer.flush().map_err(write_error)?;

    Ok(MonitorOutcome {
        path,
        rows,
        elapsed: start.elapsed(),
        interrupted,
    })
}

fn read_sample(wmi: &Wmi) -> Result<Sample, AppError> {
    let instances = wmi.instances("BatteryStatus", STATUS_PROPERTIES)?;
    Ok(instances.first().map_or_else(Sample::default, sample_from))
}

fn sample_from(instance: &Instance) -> Sample {
    compute(
        instance.u32("Voltage").filter(|voltage| *voltage != 0),
        instance.bool("Charging").unwrap_or(false),
        instance.bool("Discharging").unwrap_or(false),
        instance.i64("ChargeRate"),
        instance.i64("DischargeRate"),
    )
}

/// Builds a sample from raw `BatteryStatus` values.
fn compute(
    voltage_mv: Option<u32>,
    charging: bool,
    discharging: bool,
    charge_rate: Option<i64>,
    discharge_rate: Option<i64>,
) -> Sample {
    let (rate, sign) = direction(charging, discharging, charge_rate, discharge_rate);
    let power_mw = rate.map(|rate| rate * sign);
    let current_ma = match (power_mw, voltage_mv) {
        (Some(power), Some(voltage)) if voltage > 0 => {
            Some(power as f64 / voltage as f64 * 1000.0)
        }
        _ => None,
    };

    Sample {
        voltage_mv,
        current_ma,
        power_mw,
    }
}

/// Returns the active rate in mW and the sign to apply to it.
///
/// `+1` means the battery is discharging, `-1` means it is charging.
fn direction(
    charging: bool,
    discharging: bool,
    charge_rate: Option<i64>,
    discharge_rate: Option<i64>,
) -> (Option<i64>, i64) {
    if discharging {
        (discharge_rate, 1)
    } else if charging {
        (charge_rate, -1)
    } else if discharge_rate.is_some_and(|rate| rate > 0) {
        (discharge_rate, 1)
    } else if charge_rate.is_some_and(|rate| rate > 0) {
        (charge_rate, -1)
    } else {
        (charge_rate.or(discharge_rate), 1)
    }
}

fn format_row(timestamp: &str, sample: &Sample) -> String {
    let voltage = sample
        .voltage_mv
        .map_or_else(String::new, |value| value.to_string());
    let current = sample
        .current_ma
        .map_or_else(String::new, |value| format!("{value:.1}"));
    let power = sample
        .power_mw
        .map_or_else(String::new, |value| value.to_string());

    format!("{timestamp},{voltage},{current},{power}\r\n")
}

/// Formats one measurement for the console, aligned with the header.
fn format_console_row(timestamp: &str, sample: &Sample) -> String {
    let voltage = sample
        .voltage_mv
        .map_or_else(|| DASH.to_string(), |value| format!("{value} mV"));
    let current = sample
        .current_ma
        .map_or_else(|| DASH.to_string(), |value| format!("{value:.1} mA"));
    let power = sample
        .power_mw
        .map_or_else(|| DASH.to_string(), |value| format!("{value} mW"));

    format!("{timestamp:<19}  {voltage:>10}  {current:>10}  {power:>9}")
}

fn local_time() -> WinSystemTime {
    let mut time = WinSystemTime::default();
    unsafe {
        GetLocalTime(&mut time);
    }
    time
}

fn format_timestamp(time: &WinSystemTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

fn file_stem(time: &WinSystemTime) -> String {
    format!(
        "battery-{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        time.year, time.month, time.day, time.hour, time.minute, time.second
    )
}

/// Adds a numeric suffix when a file with the same second already exists.
fn unique_path(directory: &Path, stem: &str) -> PathBuf {
    let mut path = directory.join(format!("{stem}.csv"));
    let mut counter = 1;
    while path.exists() {
        path = directory.join(format!("{stem}-{counter}.csv"));
        counter += 1;
    }
    path
}

fn write_error(error: std::io::Error) -> AppError {
    AppError::Monitor(format!("не удалось записать CSV: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discharging_is_positive() {
        let sample = compute(Some(12_000), false, true, Some(0), Some(12_000));
        assert_eq!(sample.power_mw, Some(12_000));
        assert_eq!(sample.current_ma, Some(1_000.0));
    }

    #[test]
    fn charging_is_negative() {
        let sample = compute(Some(12_000), true, false, Some(6_000), Some(0));
        assert_eq!(sample.power_mw, Some(-6_000));
        assert_eq!(sample.current_ma, Some(-500.0));
    }

    #[test]
    fn idle_has_no_power() {
        let sample = compute(Some(12_000), false, false, None, None);
        assert_eq!(sample.power_mw, None);
        assert_eq!(sample.current_ma, None);
    }

    #[test]
    fn zero_voltage_has_no_current() {
        let sample = compute(Some(0), false, true, Some(0), Some(5_000));
        assert_eq!(sample.power_mw, Some(5_000));
        assert_eq!(sample.current_ma, None);
    }

    #[test]
    fn falls_back_to_positive_rate_without_flags() {
        let sample = compute(Some(10_000), false, false, Some(0), Some(2_000));
        assert_eq!(sample.power_mw, Some(2_000));
        assert_eq!(sample.current_ma, Some(200.0));
    }

    #[test]
    fn falls_back_to_negative_rate_without_flags() {
        let sample = compute(Some(10_000), false, false, Some(2_000), Some(0));
        assert_eq!(sample.power_mw, Some(-2_000));
        assert_eq!(sample.current_ma, Some(-200.0));
    }

    #[test]
    fn formats_csv_row() {
        let sample = Sample {
            voltage_mv: Some(12_400),
            current_ma: Some(1_008.06),
            power_mw: Some(12_500),
        };
        assert_eq!(
            format_row("2026-12-24 12:00:00", &sample),
            "2026-12-24 12:00:00,12400,1008.1,12500\r\n"
        );
    }

    #[test]
    fn formats_empty_csv_row() {
        assert_eq!(
            format_row("2026-12-24 12:00:00", &Sample::default()),
            "2026-12-24 12:00:00,,,\r\n"
        );
    }

    #[test]
    fn formats_console_row() {
        let sample = Sample {
            voltage_mv: Some(12_400),
            current_ma: Some(1_008.06),
            power_mw: Some(12_500),
        };
        assert_eq!(
            format_console_row("2026-12-24 12:00:00", &sample),
            "2026-12-24 12:00:00    12400 mV   1008.1 mA   12500 mW"
        );
    }

    #[test]
    fn console_row_marks_missing_values() {
        let row = format_console_row("2026-12-24 12:00:00", &Sample::default());
        assert_eq!(row.matches('—').count(), 3);
    }

    #[test]
    fn formats_timestamp_and_file_stem() {
        let time = WinSystemTime {
            year: 2026,
            month: 12,
            day: 24,
            hour: 9,
            minute: 5,
            second: 3,
            ..WinSystemTime::default()
        };
        assert_eq!(format_timestamp(&time), "2026-12-24 09:05:03");
        assert_eq!(file_stem(&time), "battery-2026-12-24_09-05-03");
    }

    fn temp_directory(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // `target/` is writable and ignored by git, unlike the system temp
        // directory, which may be locked down on hardened machines.
        let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-tmp")
            .join(format!("{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    #[test]
    fn writes_header_and_one_row_per_second() {
        let directory = temp_directory("rows");

        let outcome = run_inner(Some(1), &directory, || {
            Ok(Sample {
                voltage_mv: Some(12_000),
                current_ma: Some(1_000.0),
                power_mw: Some(12_000),
            })
        })
        .unwrap();

        assert_eq!(outcome.rows, 1);
        assert!(!outcome.interrupted);
        assert!(outcome.path.starts_with(&directory));

        let text = std::fs::read_to_string(&outcome.path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "timestamp,voltage_mv,current_ma,power_mw");
        assert_eq!(lines.len(), 2);
        assert!(lines[1].ends_with(",12000,1000.0,12000"));

        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn avoids_overwriting_an_existing_file() {
        let directory = temp_directory("unique");

        let first = unique_path(&directory, "battery-test");
        std::fs::write(&first, b"x").unwrap();
        let second = unique_path(&directory, "battery-test");

        assert_ne!(first, second);
        assert!(second.ends_with("battery-test-1.csv"));

        std::fs::remove_dir_all(&directory).ok();
    }
}

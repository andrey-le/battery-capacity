//! Periodic battery sampling into a CSV file.
//!
//! `--monitor [seconds]` prints the battery report and then samples
//! `BatteryStatus` once per second until the measurement window expires or the
//! user presses Ctrl-C. Every sample is printed to the console and appended to
//! a CSV file named after the local start time.
//!
//! Sign convention: current and power are positive while the battery is
//! discharging (the laptop runs from the battery) and negative while it is
//! charging. The direction is taken from the `Charging`/`Discharging` flags of
//! `BatteryStatus`, so the driver decides it, not the sign of the raw rate.
//!
//! ACPI reports "unknown" as `0x80000000` for rates and `0xFFFFFFFF` for
//! capacities and voltages. Those sentinels used to leak into the CSV as
//! `-2147483648 mW` and absurd currents such as `-189958748.2 mA`. Samples are
//! now classified before any arithmetic:
//!
//! * [`SampleState::Invalid`] — a sentinel, a missing value, or a value outside
//!   the plausible range;
//! * [`SampleState::Transient`] — the flags contradict each other while the
//!   power source is switching (for example `PowerOnline` is still true but the
//!   battery already reports `Discharging`).
//!
//! Rejected samples keep their timestamp in the CSV with empty value fields, so
//! the time axis stays continuous, and the raw values are written to stderr
//! whenever the state changes.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::battery::{Instance, Wmi, UNKNOWN_RATE, UNKNOWN_VALUE};
use crate::error::AppError;

/// Set by the console control handler when the user presses Ctrl-C.
static STOP: AtomicBool = AtomicBool::new(false);

const SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const STOP_POLL: Duration = Duration::from_millis(100);

/// Plausible voltage window for a laptop battery, mV.
const MIN_VOLTAGE_MV: u32 = 1_000;
const MAX_VOLTAGE_MV: u32 = 30_000;

/// Plausible absolute rate for a laptop battery, mW (1 kW).
const MAX_RATE_MW: i64 = 1_000_000;

const STATUS_PROPERTIES: &[&str] = &[
    "Voltage",
    "ChargeRate",
    "DischargeRate",
    "Charging",
    "Discharging",
    "PowerOnline",
];

/// Properties read by `--debug`; the extra `InstanceName` identifies the pack.
pub(crate) const DEBUG_PROPERTIES: &[&str] = &[
    "InstanceName",
    "Voltage",
    "ChargeRate",
    "DischargeRate",
    "Charging",
    "Discharging",
    "PowerOnline",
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

/// Why a sample was accepted or rejected.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum SampleState {
    /// All values are present and consistent.
    #[default]
    Valid,
    /// The driver reported a sentinel, a missing value, or an implausible one.
    Invalid,
    /// The flags contradict each other while the power source is switching.
    Transient,
}

impl SampleState {
    fn label(self) -> &'static str {
        match self {
            Self::Valid => "норма",
            Self::Invalid => "невалидно",
            Self::Transient => "переход",
        }
    }
}

/// Raw `BatteryStatus` values, kept unfiltered for diagnostics.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct RawStatus {
    pub voltage_mv: Option<u32>,
    pub charge_rate_mw: Option<i64>,
    pub discharge_rate_mw: Option<i64>,
    pub charging: Option<bool>,
    pub discharging: Option<bool>,
    pub power_online: Option<bool>,
}

impl RawStatus {
    fn describe(&self) -> String {
        format!(
            "Voltage={} mV, ChargeRate={} mW, DischargeRate={} mW, \
             Charging={}, Discharging={}, PowerOnline={}",
            number(self.voltage_mv),
            number(self.charge_rate_mw),
            number(self.discharge_rate_mw),
            flag(self.charging),
            flag(self.discharging),
            flag(self.power_online),
        )
    }
}

/// One row of the CSV file.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    state: SampleState,
    voltage_mv: Option<u32>,
    current_ma: Option<f64>,
    power_mw: Option<i64>,
    raw: RawStatus,
}

/// What a finished monitoring session produced.
pub struct MonitorOutcome {
    pub path: PathBuf,
    pub rows: u64,
    pub invalid: u64,
    pub transient: u64,
    pub elapsed: Duration,
    pub interrupted: bool,
}

/// Options for a monitoring session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorOptions {
    /// Measurement window; `None` means "until Ctrl-C".
    pub seconds: Option<u64>,
    /// Print the raw `BatteryStatus` values after every sample.
    pub debug: bool,
}

/// Samples the battery until the window expires or Ctrl-C is pressed.
pub fn run(wmi: &Wmi, options: MonitorOptions) -> Result<MonitorOutcome, AppError> {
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
        run_inner(options, Path::new("."), || read_sample(wmi))
    })();

    if handler_registered {
        unsafe {
            SetConsoleCtrlHandler(Some(handle_ctrl), 0);
        }
    }
    result
}

fn run_inner<F>(
    options: MonitorOptions,
    directory: &Path,
    mut sampler: F,
) -> Result<MonitorOutcome, AppError>
where
    F: FnMut() -> Result<Sample, AppError>,
{
    let seconds = options.seconds;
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
        "{:<19}  {:>10}  {:>10}  {:>9}  Состояние",
        "Время", "Напряжение", "Ток", "Мощность"
    );
    let _ = std::io::stdout().flush();

    let limit = seconds.map(Duration::from_secs);
    let start = Instant::now();
    let mut next = start;
    let mut rows = 0u64;
    let mut invalid = 0u64;
    let mut transient = 0u64;
    let mut interrupted = false;
    let mut last_state = SampleState::Valid;

    loop {
        if STOP.load(Ordering::SeqCst) {
            interrupted = true;
            break;
        }
        if limit.is_some_and(|limit| start.elapsed() >= limit) {
            break;
        }

        let sample = sampler()?;
        match sample.state {
            SampleState::Valid => {}
            SampleState::Invalid => invalid += 1,
            SampleState::Transient => transient += 1,
        }
        if !options.debug && sample.state != last_state {
            if sample.state == SampleState::Valid {
                eprintln!("battery: телеметрия восстановлена");
            } else {
                eprintln!(
                    "battery: {} — {}",
                    sample.state.label(),
                    sample.raw.describe()
                );
            }
            last_state = sample.state;
        }

        let timestamp = format_timestamp(&local_time());
        writer
            .write_all(format_row(&timestamp, &sample).as_bytes())
            .map_err(write_error)?;
        writer.flush().map_err(write_error)?;
        println!("{}", format_console_row(&timestamp, &sample));
        if options.debug {
            println!("    raw: {}", sample.raw.describe());
        }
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
        invalid,
        transient,
        elapsed: start.elapsed(),
        interrupted,
    })
}

fn read_sample(wmi: &Wmi) -> Result<Sample, AppError> {
    let instances = wmi.instances("BatteryStatus", STATUS_PROPERTIES)?;
    Ok(match instances.first() {
        Some(instance) => sample_from(instance),
        None => Sample {
            state: SampleState::Invalid,
            voltage_mv: None,
            current_ma: None,
            power_mw: None,
            raw: RawStatus::default(),
        },
    })
}

/// Reads the raw `BatteryStatus` fields without filtering sentinels.
pub(crate) fn raw_from(instance: &Instance) -> RawStatus {
    RawStatus {
        voltage_mv: instance.u32("Voltage"),
        charge_rate_mw: instance.i64("ChargeRate"),
        discharge_rate_mw: instance.i64("DischargeRate"),
        charging: instance.bool("Charging"),
        discharging: instance.bool("Discharging"),
        power_online: instance.bool("PowerOnline"),
    }
}

fn sample_from(instance: &Instance) -> Sample {
    classify(raw_from(instance))
}

/// Validates raw values and derives current and power.
fn classify(raw: RawStatus) -> Sample {
    if is_transient(&raw) {
        return Sample {
            state: SampleState::Transient,
            voltage_mv: None,
            current_ma: None,
            power_mw: None,
            raw,
        };
    }

    let voltage = raw
        .voltage_mv
        .filter(|value| *value != UNKNOWN_VALUE)
        .filter(|value| (MIN_VOLTAGE_MV..=MAX_VOLTAGE_MV).contains(value));
    let charge_rate = raw
        .charge_rate_mw
        .filter(|rate| *rate != UNKNOWN_RATE)
        .filter(|rate| rate.abs() <= MAX_RATE_MW);
    let discharge_rate = raw
        .discharge_rate_mw
        .filter(|rate| *rate != UNKNOWN_RATE)
        .filter(|rate| rate.abs() <= MAX_RATE_MW);

    let (rate, sign) = direction(&raw, charge_rate, discharge_rate);
    let power_mw = rate.map(|rate| rate * sign);
    let current_ma = match (power_mw, voltage) {
        (Some(power), Some(voltage)) => Some(power as f64 / voltage as f64 * 1000.0),
        _ => None,
    };

    let state = if power_mw.is_some() && voltage.is_some() {
        SampleState::Valid
    } else {
        SampleState::Invalid
    };

    Sample {
        state,
        voltage_mv: voltage,
        current_ma,
        power_mw,
        raw,
    }
}

/// Detects the contradictory flag combinations seen while the power source
/// switches.
fn is_transient(raw: &RawStatus) -> bool {
    let charging = raw.charging == Some(true);
    let discharging = raw.discharging == Some(true);

    if charging && discharging {
        return true;
    }
    match raw.power_online {
        Some(true) => discharging,
        Some(false) => charging,
        None => false,
    }
}

/// Returns the active rate in mW and the sign to apply to it.
///
/// `+1` means the battery is discharging, `-1` means it is charging.
fn direction(
    raw: &RawStatus,
    charge_rate: Option<i64>,
    discharge_rate: Option<i64>,
) -> (Option<i64>, i64) {
    let charging = raw.charging == Some(true);
    let discharging = raw.discharging == Some(true);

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

    format!(
        "{timestamp:<19}  {voltage:>10}  {current:>10}  {power:>9}  {}",
        sample.state.label()
    )
}

fn number<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| DASH.to_string(), |value| value.to_string())
}

fn flag(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "true",
        Some(false) => "false",
        None => DASH,
    }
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

    fn raw(
        voltage_mv: Option<u32>,
        charge_rate_mw: Option<i64>,
        discharge_rate_mw: Option<i64>,
        charging: Option<bool>,
        discharging: Option<bool>,
        power_online: Option<bool>,
    ) -> RawStatus {
        RawStatus {
            voltage_mv,
            charge_rate_mw,
            discharge_rate_mw,
            charging,
            discharging,
            power_online,
        }
    }

    fn valid_discharge() -> Sample {
        classify(raw(
            Some(12_000),
            Some(0),
            Some(12_000),
            Some(false),
            Some(true),
            Some(false),
        ))
    }

    #[test]
    fn valid_discharge_is_positive() {
        let sample = valid_discharge();
        assert_eq!(sample.state, SampleState::Valid);
        assert_eq!(sample.power_mw, Some(12_000));
        assert_eq!(sample.current_ma, Some(1_000.0));
    }

    #[test]
    fn valid_charge_is_negative() {
        let sample = classify(raw(
            Some(12_000),
            Some(6_000),
            Some(0),
            Some(true),
            Some(false),
            Some(true),
        ));
        assert_eq!(sample.state, SampleState::Valid);
        assert_eq!(sample.power_mw, Some(-6_000));
        assert_eq!(sample.current_ma, Some(-500.0));
    }

    #[test]
    fn unknown_rate_sentinel_is_invalid() {
        let sample = classify(raw(
            Some(11_300),
            Some(0),
            Some(i32::MIN as i64),
            Some(false),
            Some(true),
            Some(false),
        ));
        assert_eq!(sample.state, SampleState::Invalid);
        assert_eq!(sample.power_mw, None);
        assert_eq!(sample.current_ma, None);
    }

    #[test]
    fn unknown_rate_never_produces_wild_current() {
        let sample = classify(raw(
            Some(11_300),
            Some(i32::MIN as i64),
            Some(i32::MIN as i64),
            Some(false),
            Some(true),
            Some(false),
        ));
        assert!(sample.current_ma.is_none());
        assert!(sample.power_mw.is_none());
    }

    #[test]
    fn unknown_voltage_sentinel_is_invalid() {
        let sample = classify(raw(
            Some(u32::MAX),
            Some(0),
            Some(12_000),
            Some(false),
            Some(true),
            Some(false),
        ));
        assert_eq!(sample.state, SampleState::Invalid);
        assert_eq!(sample.voltage_mv, None);
        assert_eq!(sample.power_mw, Some(12_000));
        assert_eq!(sample.current_ma, None);
    }

    #[test]
    fn out_of_range_voltage_is_invalid() {
        for voltage in [0, 500, 50_000] {
            let sample = classify(raw(
                Some(voltage),
                Some(0),
                Some(12_000),
                Some(false),
                Some(true),
                Some(false),
            ));
            assert_eq!(sample.state, SampleState::Invalid, "voltage {voltage}");
            assert_eq!(sample.voltage_mv, None);
        }
    }

    #[test]
    fn out_of_range_rate_is_invalid() {
        let sample = classify(raw(
            Some(12_000),
            Some(0),
            Some(2_000_000),
            Some(false),
            Some(true),
            Some(false),
        ));
        assert_eq!(sample.state, SampleState::Invalid);
        assert_eq!(sample.power_mw, None);
    }

    #[test]
    fn contradictory_flags_are_transient() {
        let sample = classify(raw(
            Some(12_000),
            Some(5_000),
            Some(5_000),
            Some(true),
            Some(true),
            Some(true),
        ));
        assert_eq!(sample.state, SampleState::Transient);
        assert_eq!(sample.power_mw, None);
        assert_eq!(sample.current_ma, None);
    }

    #[test]
    fn discharging_while_on_ac_is_transient() {
        let sample = classify(raw(
            Some(12_000),
            Some(0),
            Some(12_000),
            Some(false),
            Some(true),
            Some(true),
        ));
        assert_eq!(sample.state, SampleState::Transient);
    }

    #[test]
    fn charging_while_on_battery_is_transient() {
        let sample = classify(raw(
            Some(12_000),
            Some(6_000),
            Some(0),
            Some(true),
            Some(false),
            Some(false),
        ));
        assert_eq!(sample.state, SampleState::Transient);
    }

    #[test]
    fn idle_without_flags_is_invalid() {
        let sample = classify(raw(Some(12_000), None, None, None, None, None));
        assert_eq!(sample.state, SampleState::Invalid);
        assert_eq!(sample.power_mw, None);
    }

    #[test]
    fn formats_csv_row() {
        let sample = Sample {
            state: SampleState::Valid,
            voltage_mv: Some(12_400),
            current_ma: Some(1_008.06),
            power_mw: Some(12_500),
            raw: RawStatus::default(),
        };
        assert_eq!(
            format_row("2026-12-24 12:00:00", &sample),
            "2026-12-24 12:00:00,12400,1008.1,12500\r\n"
        );
    }

    #[test]
    fn writes_known_fields_for_invalid_sample() {
        let sample = classify(raw(
            Some(11_300),
            Some(0),
            Some(i32::MIN as i64),
            Some(false),
            Some(true),
            Some(false),
        ));
        assert_eq!(
            format_row("2026-12-24 12:00:00", &sample),
            "2026-12-24 12:00:00,11300,,\r\n"
        );
    }

    #[test]
    fn formats_console_row() {
        let sample = Sample {
            state: SampleState::Valid,
            voltage_mv: Some(12_400),
            current_ma: Some(1_008.06),
            power_mw: Some(12_500),
            raw: RawStatus::default(),
        };
        assert_eq!(
            format_console_row("2026-12-24 12:00:00", &sample),
            "2026-12-24 12:00:00    12400 mV   1008.1 mA   12500 mW  норма"
        );
    }

    #[test]
    fn console_row_marks_invalid_sample() {
        let sample = classify(raw(
            Some(11_300),
            Some(0),
            Some(i32::MIN as i64),
            Some(false),
            Some(true),
            Some(false),
        ));
        let row = format_console_row("2026-12-24 12:00:00", &sample);
        assert!(row.ends_with("невалидно"));
        assert!(row.contains("11300 mV"));
        assert_eq!(row.matches('—').count(), 2);
    }

    #[test]
    fn describes_raw_values_for_diagnostics() {
        let raw = raw(
            Some(11_300),
            Some(0),
            Some(i32::MIN as i64),
            Some(false),
            Some(true),
            Some(false),
        );
        let text = raw.describe();
        assert!(text.contains("Voltage=11300 mV"));
        assert!(text.contains("DischargeRate=-2147483648 mW"));
        assert!(text.contains("Discharging=true"));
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

        let options = MonitorOptions {
            seconds: Some(1),
            debug: false,
        };
        let outcome = run_inner(options, &directory, || Ok(valid_discharge())).unwrap();

        assert_eq!(outcome.rows, 1);
        assert_eq!(outcome.invalid, 0);
        assert_eq!(outcome.transient, 0);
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
    fn counts_rejected_samples() {
        let directory = temp_directory("counts");

        let options = MonitorOptions {
            seconds: Some(1),
            debug: false,
        };
        let outcome = run_inner(options, &directory, || {
            Ok(classify(raw(
                Some(11_300),
                Some(0),
                Some(i32::MIN as i64),
                Some(false),
                Some(true),
                Some(false),
            )))
        })
        .unwrap();

        assert_eq!(outcome.rows, 1);
        assert_eq!(outcome.invalid, 1);
        assert_eq!(outcome.transient, 0);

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

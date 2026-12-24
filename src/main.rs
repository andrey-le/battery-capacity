mod battery;
mod debug;
mod error;
mod monitor;
mod render;
mod report;

use std::ffi::OsString;
use std::io::{self, Write};

use error::AppError;

const HELP: &str = "\
battery — время работы ноутбука от аккумулятора

Использование:
  battery.exe <divisor>              время работы при заданной мощности (мВт)
  battery.exe --all [divisor]        полный отчёт о батарее
  battery.exe --json [divisor]       полный отчёт в формате JSON
  battery.exe --monitor [секунд]     отчёт, экран и CSV раз в секунду
  battery.exe --debug                сырые значения BatteryStatus
  battery.exe --help                 эта справка
  battery.exe --version              версия программы

  --debug можно добавить к --monitor или --all.

Примеры:
  battery.exe 20737
  battery.exe --all
  battery.exe --json 20737
  battery.exe --monitor 60
  battery.exe --monitor --debug
  battery.exe --debug
";

fn main() {
    if let Err(error) = run() {
        eprintln!("battery: {error}");
        std::process::exit(error.exit_code());
    }
}

fn run() -> Result<(), AppError> {
    match parse_args(std::env::args_os().skip(1))? {
        Command::Help => write_text(HELP),
        Command::Version => write_text(&format!("battery {}\n", env!("CARGO_PKG_VERSION"))),
        Command::Legacy(divisor) => {
            let capacity = battery::read_full_charged_capacity()?;
            let hours = calculate(capacity, divisor)?;
            write_text(&format!("{}\n", render::format_duration(hours)))
        }
        Command::Report {
            json,
            divisor,
            debug,
        } => {
            let wmi = battery::Wmi::connect()?;
            let report = report::collect(&wmi)?;
            let mut text = if json {
                render::render_json(&report, divisor)
            } else {
                render::render_human(&report, divisor)
            };
            if debug {
                text.push('\n');
                text.push_str(&debug::dump(&wmi)?);
            }
            write_text(&text)
        }
        Command::Monitor { seconds, debug } => {
            let wmi = battery::Wmi::connect()?;
            let report = report::collect(&wmi)?;
            write_text(&render::render_human(&report, None))?;

            let outcome = monitor::run(&wmi, monitor::MonitorOptions { seconds, debug })?;
            let prefix = if outcome.interrupted {
                "Остановлено по Ctrl-C"
            } else {
                "Готово"
            };
            let mut line = format!(
                "{prefix}: {} строк за {:.1} с → {}",
                outcome.rows,
                outcome.elapsed.as_secs_f64(),
                outcome.path.display()
            );
            if outcome.invalid > 0 || outcome.transient > 0 {
                line.push_str(&format!(
                    " (пропущено: {} невалидных, {} переходных)",
                    outcome.invalid, outcome.transient
                ));
            }
            line.push('\n');
            write_text(&line)
        }
        Command::Debug => {
            let wmi = battery::Wmi::connect()?;
            write_text(&debug::dump(&wmi)?)
        }
    }
}

/// What the command line asked for.
#[derive(Debug, PartialEq)]
enum Command {
    Help,
    Version,
    /// Legacy mode: divide the full charge capacity by a power draw.
    Legacy(f64),
    /// Full report, either human-readable or JSON.
    Report {
        json: bool,
        divisor: Option<f64>,
        debug: bool,
    },
    /// Periodic sampling; `None` means "until Ctrl-C".
    Monitor { seconds: Option<u64>, debug: bool },
    /// One-shot dump of the raw `BatteryStatus` fields.
    Debug,
}

/// Parses flags and the single optional positional argument.
fn parse_args<I>(args: I) -> Result<Command, AppError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut values = Vec::new();
    for argument in args {
        values.push(argument.into_string().map_err(|_| {
            AppError::InvalidArgument("аргумент не является корректной строкой UTF-8".to_string())
        })?);
    }

    let mut all = false;
    let mut json = false;
    let mut debug = false;
    let mut help = false;
    let mut version = false;
    let mut monitor: Option<Option<u64>> = None;
    let mut positional: Option<String> = None;

    let mut index = 0;
    while index < values.len() {
        let text = values[index].as_str();
        match text {
            "--all" => all = true,
            "--json" => json = true,
            "--debug" => debug = true,
            "--help" | "-h" => help = true,
            "--version" | "-V" => version = true,
            "--monitor" => {
                let seconds = match values.get(index + 1) {
                    Some(value) if !value.starts_with("--") => {
                        index += 1;
                        parse_seconds(value)?
                    }
                    _ => None,
                };
                monitor = Some(seconds);
            }
            other if other.starts_with("--") => {
                return Err(AppError::Usage(format!(
                    "неизвестный параметр {other:?}"
                )));
            }
            other => {
                if positional.is_some() {
                    return Err(AppError::Usage(
                        "передано больше одного аргумента; требуется ровно один".to_string(),
                    ));
                }
                positional = Some(other.to_string());
            }
        }
        index += 1;
    }

    if help {
        return Ok(Command::Help);
    }
    if version {
        return Ok(Command::Version);
    }

    if debug && json {
        return Err(AppError::Usage(
            "параметр --debug несовместим с --json".to_string(),
        ));
    }
    if debug && positional.is_some() {
        return Err(AppError::Usage(
            "параметр --debug не принимает делитель".to_string(),
        ));
    }

    if let Some(seconds) = monitor {
        if all || json {
            return Err(AppError::Usage(
                "параметр --monitor несовместим с --all и --json".to_string(),
            ));
        }
        if positional.is_some() {
            return Err(AppError::Usage(
                "параметр --monitor не принимает делитель".to_string(),
            ));
        }
        return Ok(Command::Monitor { seconds, debug });
    }

    if all && json {
        return Err(AppError::Usage(
            "параметры --all и --json взаимоисключающие".to_string(),
        ));
    }

    let divisor = match positional {
        Some(text) => Some(parse_divisor(&text)?),
        None => None,
    };

    if all || json {
        return Ok(Command::Report {
            json,
            divisor,
            debug,
        });
    }

    if debug {
        return Ok(Command::Debug);
    }

    match divisor {
        Some(divisor) => Ok(Command::Legacy(divisor)),
        None => Err(AppError::Usage(
            "не передан обязательный аргумент <divisor>".to_string(),
        )),
    }
}

/// Parses the `--monitor` window; `0` means "until Ctrl-C".
fn parse_seconds(text: &str) -> Result<Option<u64>, AppError> {
    let seconds: u64 = text.parse().map_err(|_| {
        AppError::InvalidArgument(format!("{text:?} не является целым числом секунд"))
    })?;

    if seconds == 0 {
        Ok(None)
    } else {
        Ok(Some(seconds))
    }
}

/// Validates the divisor as a finite, non-zero number.
fn parse_divisor(text: &str) -> Result<f64, AppError> {
    let divisor: f64 = text.parse().map_err(|_| {
        AppError::InvalidArgument(format!("{text:?} не является числом с плавающей точкой"))
    })?;

    if !divisor.is_finite() {
        return Err(AppError::InvalidArgument(
            "делитель должен быть конечным числом; NaN и Infinity запрещены".to_string(),
        ));
    }
    if divisor == 0.0 {
        return Err(AppError::DivisionByZero);
    }

    Ok(divisor)
}

/// Divides the capacity by the divisor and rejects non-finite results.
fn calculate(capacity: u32, divisor: f64) -> Result<f64, AppError> {
    if capacity == 0 {
        return Err(AppError::InvalidCapacity("значение равно 0".to_string()));
    }
    if !divisor.is_finite() {
        return Err(AppError::InvalidArgument(
            "делитель должен быть конечным числом; NaN и Infinity запрещены".to_string(),
        ));
    }
    if divisor == 0.0 {
        return Err(AppError::DivisionByZero);
    }

    let result = capacity as f64 / divisor;
    if !result.is_finite() {
        return Err(AppError::Calculation(
            "результат деления не является конечным числом".to_string(),
        ));
    }

    Ok(result)
}

fn write_text(text: &str) -> Result<(), AppError> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .map_err(|error| AppError::Output(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn parses_legacy_divisor() {
        assert_eq!(
            parse_args(args(&["20737"])).unwrap(),
            Command::Legacy(20_737.0)
        );
    }

    #[test]
    fn parses_fractional_divisor() {
        assert_eq!(parse_args(args(&["1.5"])).unwrap(), Command::Legacy(1.5));
    }

    #[test]
    fn parses_scientific_notation() {
        assert_eq!(parse_args(args(&["1e3"])).unwrap(), Command::Legacy(1_000.0));
    }

    #[test]
    fn parses_negative_divisor_as_positional() {
        assert_eq!(parse_args(args(&["-1.5"])).unwrap(), Command::Legacy(-1.5));
    }

    #[test]
    fn parses_all_mode() {
        assert_eq!(
            parse_args(args(&["--all"])).unwrap(),
            Command::Report {
                json: false,
                divisor: None,
                debug: false
            }
        );
    }

    #[test]
    fn parses_json_mode_with_divisor() {
        assert_eq!(
            parse_args(args(&["--json", "20737"])).unwrap(),
            Command::Report {
                json: true,
                divisor: Some(20_737.0),
                debug: false
            }
        );
    }

    #[test]
    fn parses_flags_in_any_order() {
        assert_eq!(
            parse_args(args(&["20737", "--all"])).unwrap(),
            Command::Report {
                json: false,
                divisor: Some(20_737.0),
                debug: false
            }
        );
    }

    #[test]
    fn parses_monitor_window() {
        assert_eq!(
            parse_args(args(&["--monitor", "60"])).unwrap(),
            Command::Monitor {
                seconds: Some(60),
                debug: false
            }
        );
    }

    #[test]
    fn parses_monitor_without_value_as_unlimited() {
        assert_eq!(
            parse_args(args(&["--monitor"])).unwrap(),
            Command::Monitor {
                seconds: None,
                debug: false
            }
        );
    }

    #[test]
    fn parses_monitor_zero_as_unlimited() {
        assert_eq!(
            parse_args(args(&["--monitor", "0"])).unwrap(),
            Command::Monitor {
                seconds: None,
                debug: false
            }
        );
    }

    #[test]
    fn parses_debug_alone() {
        assert_eq!(parse_args(args(&["--debug"])).unwrap(), Command::Debug);
    }

    #[test]
    fn parses_debug_with_monitor() {
        assert_eq!(
            parse_args(args(&["--monitor", "--debug"])).unwrap(),
            Command::Monitor {
                seconds: None,
                debug: true
            }
        );
        assert_eq!(
            parse_args(args(&["--debug", "--monitor", "30"])).unwrap(),
            Command::Monitor {
                seconds: Some(30),
                debug: true
            }
        );
    }

    #[test]
    fn parses_debug_with_all() {
        assert_eq!(
            parse_args(args(&["--all", "--debug"])).unwrap(),
            Command::Report {
                json: false,
                divisor: None,
                debug: true
            }
        );
    }

    #[test]
    fn rejects_debug_with_json() {
        assert!(matches!(
            parse_args(args(&["--json", "--debug"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_debug_with_divisor() {
        assert!(matches!(
            parse_args(args(&["--debug", "1000"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_monitor_with_non_numeric_value() {
        assert!(matches!(
            parse_args(args(&["--monitor", "abc"])),
            Err(AppError::InvalidArgument(_))
        ));
        assert!(matches!(
            parse_args(args(&["--monitor", "-5"])),
            Err(AppError::InvalidArgument(_))
        ));
    }

    #[test]
    fn rejects_monitor_with_report_flags() {
        assert!(matches!(
            parse_args(args(&["--monitor", "60", "--all"])),
            Err(AppError::Usage(_))
        ));
        assert!(matches!(
            parse_args(args(&["--json", "--monitor", "60"])),
            Err(AppError::Usage(_))
        ));
        assert!(matches!(
            parse_args(args(&["--monitor", "--all"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_monitor_with_divisor() {
        assert!(matches!(
            parse_args(args(&["--monitor", "60", "1000"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_all_and_json_together() {
        assert!(matches!(
            parse_args(args(&["--all", "--json"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_unknown_flag() {
        assert!(matches!(
            parse_args(args(&["--bogus"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn parses_help_and_version() {
        assert_eq!(parse_args(args(&["--help"])).unwrap(), Command::Help);
        assert_eq!(parse_args(args(&["-h"])).unwrap(), Command::Help);
        assert_eq!(parse_args(args(&["--version"])).unwrap(), Command::Version);
        assert_eq!(parse_args(args(&["-V"])).unwrap(), Command::Version);
    }

    #[test]
    fn rejects_missing_argument() {
        assert!(matches!(parse_args(args(&[])), Err(AppError::Usage(_))));
    }

    #[test]
    fn rejects_extra_arguments() {
        assert!(matches!(
            parse_args(args(&["1000", "2"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_invalid_argument() {
        assert!(matches!(
            parse_args(args(&["not-a-number"])),
            Err(AppError::InvalidArgument(_))
        ));
    }

    #[test]
    fn rejects_zero_divisor() {
        assert!(matches!(
            parse_args(args(&["0"])),
            Err(AppError::DivisionByZero)
        ));
        assert!(matches!(
            parse_args(args(&["-0"])),
            Err(AppError::DivisionByZero)
        ));
        assert!(matches!(
            parse_args(args(&["--json", "0"])),
            Err(AppError::DivisionByZero)
        ));
    }

    #[test]
    fn rejects_nan_and_infinity() {
        for value in ["NaN", "nan", "inf", "Infinity", "-inf", "1e9999"] {
            assert!(
                matches!(
                    parse_args(args(&[value])),
                    Err(AppError::InvalidArgument(_))
                ),
                "value {value:?} should be rejected"
            );
        }
    }

    #[test]
    fn divides_capacity_by_integer() {
        assert_eq!(calculate(48_732, 1000.0).unwrap(), 48.732);
    }

    #[test]
    fn divides_capacity_by_fractional_number() {
        assert_eq!(calculate(48_732, 1.5).unwrap(), 32_488.0);
    }

    #[test]
    fn rejects_zero_capacity() {
        assert!(matches!(
            calculate(0, 1000.0),
            Err(AppError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn rejects_non_finite_result() {
        assert!(matches!(
            calculate(1, f64::from_bits(1)),
            Err(AppError::Calculation(_))
        ));
    }
}

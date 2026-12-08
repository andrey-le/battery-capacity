mod battery;
mod error;

use std::ffi::OsString;
use std::io::{self, Write};

use error::AppError;

fn main() {
    if let Err(error) = run() {
        eprintln!("battery: {error}");
        std::process::exit(error.exit_code());
    }
}

fn run() -> Result<(), AppError> {
    let divisor = parse_divisor(std::env::args_os().skip(1))?;
    let capacity = battery::read_full_charged_capacity()?;
    let result = calculate(capacity, divisor)?;
    write_result(result)
}

/// Parses exactly one positional argument and validates it as a finite,
/// non-zero divisor.
fn parse_divisor<I>(args: I) -> Result<f64, AppError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let argument = match args.next() {
        Some(argument) => argument,
        None => {
            return Err(AppError::Usage(
                "не передан обязательный аргумент <divisor>".to_string(),
            ));
        }
    };

    if args.next().is_some() {
        return Err(AppError::Usage(
            "передано больше одного аргумента; требуется ровно один".to_string(),
        ));
    }

    let text = argument.into_string().map_err(|_| {
        AppError::InvalidArgument("аргумент не является корректной строкой UTF-8".to_string())
    })?;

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

/// Formats a duration in hours as `2.35 часов (2 ч 21 мин)`.
///
/// Hours are rounded to two decimal places first, then the displayed hours are
/// converted to whole hours and minutes so both parts of the output agree.
fn format_duration(hours: f64) -> String {
    let rounded_hours = (hours * 100.0).round() / 100.0;
    let rounded_hours = if rounded_hours == 0.0 {
        0.0
    } else {
        rounded_hours
    };

    let total_minutes = (rounded_hours * 60.0).round() as i128;
    let abs_minutes = total_minutes.abs();
    let whole_hours = abs_minutes / 60;
    let minutes = abs_minutes % 60;
    let hour_sign = if rounded_hours < 0.0 && whole_hours != 0 {
        "-"
    } else {
        ""
    };

    format!(
        "{:.2} часов ({}{} ч {} мин)",
        rounded_hours, hour_sign, whole_hours, minutes
    )
}

fn write_result(hours: f64) -> Result<(), AppError> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{}", format_duration(hours))
        .map_err(|error| AppError::Output(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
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
    fn rejects_zero_divisor() {
        assert!(matches!(
            calculate(48_732, 0.0),
            Err(AppError::DivisionByZero)
        ));
    }

    #[test]
    fn rejects_negative_zero_divisor() {
        assert!(matches!(
            parse_divisor(args(&["-0"])),
            Err(AppError::DivisionByZero)
        ));
    }

    #[test]
    fn rejects_invalid_argument() {
        assert!(matches!(
            parse_divisor(args(&["not-a-number"])),
            Err(AppError::InvalidArgument(_))
        ));
    }

    #[test]
    fn rejects_missing_argument() {
        assert!(matches!(
            parse_divisor(Vec::<OsString>::new()),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_extra_arguments() {
        assert!(matches!(
            parse_divisor(args(&["1000", "2"])),
            Err(AppError::Usage(_))
        ));
    }

    #[test]
    fn rejects_nan_and_infinity() {
        for value in ["NaN", "nan", "inf", "Infinity", "-inf", "1e9999"] {
            assert!(
                matches!(
                    parse_divisor(args(&[value])),
                    Err(AppError::InvalidArgument(_))
                ),
                "value {value:?} should be rejected"
            );
        }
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

    #[test]
    fn accepts_fractional_argument() {
        assert_eq!(parse_divisor(args(&["1.5"])).unwrap(), 1.5);
    }

    #[test]
    fn accepts_scientific_notation() {
        assert_eq!(parse_divisor(args(&["1e3"])).unwrap(), 1000.0);
    }

    #[test]
    fn formats_hours_and_minutes() {
        assert_eq!(format_duration(2.35), "2.35 часов (2 ч 21 мин)");
        assert_eq!(format_duration(2.0), "2.00 часов (2 ч 0 мин)");
        assert_eq!(format_duration(0.5), "0.50 часов (0 ч 30 мин)");
        assert_eq!(format_duration(48.732), "48.73 часов (48 ч 44 мин)");
    }

    #[test]
    fn rounds_hours_before_calculating_minutes() {
        assert_eq!(format_duration(2.354), "2.35 часов (2 ч 21 мин)");
        assert_eq!(format_duration(2.356), "2.36 часов (2 ч 22 мин)");
        assert_eq!(format_duration(2.999), "3.00 часов (3 ч 0 мин)");
    }

    #[test]
    fn formats_negative_duration() {
        assert_eq!(format_duration(-2.35), "-2.35 часов (-2 ч 21 мин)");
        assert_eq!(format_duration(-0.5), "-0.50 часов (0 ч 30 мин)");
    }

    #[test]
    fn formats_zero_duration() {
        assert_eq!(format_duration(0.0), "0.00 часов (0 ч 0 мин)");
        assert_eq!(format_duration(-0.0), "0.00 часов (0 ч 0 мин)");
    }

    #[test]
    fn formats_with_dot_decimal_separator() {
        let formatted = format_duration(1.25);
        assert_eq!(formatted, "1.25 часов (1 ч 15 мин)");
        assert!(!formatted.contains(','));
    }

    #[test]
    fn formats_small_value_without_exponent() {
        assert_eq!(format_duration(0.000_000_1), "0.00 часов (0 ч 0 мин)");
    }

    #[test]
    fn formats_large_value_without_exponent() {
        assert_eq!(
            format_duration(1e20),
            "100000000000000000000.00 часов (100000000000000000000 ч 0 мин)"
        );
    }
}

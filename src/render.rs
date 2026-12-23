//! Rendering a [`BatteryReport`] as human-readable text or as JSON.

use crate::report::BatteryReport;

/// Placeholder for a value the driver did not provide.
const DASH: &str = "—";

/// Formats a duration in hours as `2.35 часов (2 ч 21 мин)`.
///
/// Hours are rounded to two decimal places first, then the displayed hours are
/// converted to whole hours and minutes so both parts of the output agree.
pub fn format_duration(hours: f64) -> String {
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

/// Renders the full report as aligned `label: value` lines.
pub fn render_human(report: &BatteryReport, divisor: Option<f64>) -> String {
    let mut lines: Vec<(String, String)> = Vec::new();

    lines.push(("Аккумулятор".to_string(), text(&report.instance_name)));
    lines.push((
        "Полная ёмкость".to_string(),
        integer(report.full_charged_capacity, "mWh"),
    ));
    lines.push((
        "Проектная ёмкость".to_string(),
        integer(report.designed_capacity, "mWh"),
    ));
    lines.push((
        "Износ".to_string(),
        quantity(report.wear_percent(), 1, "%"),
    ));
    lines.push(("Текущий заряд".to_string(), charge(report)));
    lines.push((
        "Напряжение".to_string(),
        integer(report.voltage_mv, "mV"),
    ));
    lines.push((
        "Мощность разряда".to_string(),
        signed(report.discharge_rate_mw, "mW"),
    ));
    lines.push((
        "Мощность заряда".to_string(),
        signed(report.charge_rate_mw, "mW"),
    ));
    lines.push(("Ток".to_string(), quantity(report.current_ma(), 1, "mA")));
    lines.push((
        "Ёмкость".to_string(),
        quantity(report.capacity_mah(), 1, "mAh"),
    ));
    lines.push((
        "Питание".to_string(),
        flag(report.power_online, "сеть", "батарея"),
    ));
    lines.push(("Заряд".to_string(), flag(report.charging, "идёт", "нет")));
    lines.push((
        "Разряд".to_string(),
        flag(report.discharging, "идёт", "нет"),
    ));
    lines.push(("Критично".to_string(), flag(report.critical, "да", "нет")));
    lines.push(("Циклы".to_string(), integer(report.cycle_count, "")));
    lines.push((
        "Оценка драйвера".to_string(),
        report
            .estimated_runtime_s
            .map_or_else(|| DASH.to_string(), |seconds| {
                format_duration(seconds as f64 / 3600.0)
            }),
    ));
    lines.push((
        "До полного заряда".to_string(),
        report
            .time_to_full_hours()
            .map_or_else(|| DASH.to_string(), format_duration),
    ));
    lines.push((
        "Время по разряду".to_string(),
        report
            .runtime_hours()
            .map_or_else(|| DASH.to_string(), format_duration),
    ));
    lines.push((
        "Химия".to_string(),
        report
            .chemistry_name()
            .or_else(|| report.chemistry.map(|value| value.to_string()))
            .unwrap_or_else(|| DASH.to_string()),
    ));
    lines.push(("Дата выпуска".to_string(), text(&report.manufacture_date)));
    lines.push(("Серийный номер".to_string(), text(&report.serial_number)));
    lines.push(("Производитель".to_string(), text(&report.manufacture_name)));
    lines.push(("Модель".to_string(), text(&report.device_name)));

    if let Some(divisor) = divisor {
        let runtime = report
            .full_charged_capacity
            .map(|capacity| capacity as f64 / divisor);
        lines.push((
            format!("Время при {divisor} mW"),
            runtime.map_or_else(|| DASH.to_string(), format_duration),
        ));
    }

    let mut out = String::new();
    for (label, value) in lines {
        out.push_str(&label);
        out.push_str(": ");
        out.push_str(&value);
        out.push('\n');
    }

    if report.capacity_relative() {
        out.push_str(
            "Внимание: драйвер сообщает ёмкость в относительных единицах \
             (BATTERY_CAPACITY_RELATIVE); значения mWh и mA могут быть недостоверны.\n",
        );
    }

    out
}

/// Renders the full report as a JSON object with a fixed set of keys.
pub fn render_json(report: &BatteryReport, divisor: Option<f64>) -> String {
    let runtime_hours = match (report.full_charged_capacity, divisor) {
        (Some(capacity), Some(divisor)) => Some(capacity as f64 / divisor),
        _ => None,
    };

    let fields: Vec<(&str, String)> = vec![
        ("instance_name", json_text(&report.instance_name)),
        (
            "full_charged_capacity_mwh",
            json_u32(report.full_charged_capacity),
        ),
        ("designed_capacity_mwh", json_u32(report.designed_capacity)),
        ("wear_percent", json_fixed(report.wear_percent(), 1)),
        (
            "remaining_capacity_mwh",
            json_u32(report.remaining_capacity),
        ),
        ("charge_percent", json_fixed(report.charge_percent(), 1)),
        ("voltage_mv", json_u32(report.voltage_mv)),
        ("charge_rate_mw", json_i64(report.charge_rate_mw)),
        ("discharge_rate_mw", json_i64(report.discharge_rate_mw)),
        ("current_ma", json_fixed(report.current_ma(), 1)),
        ("capacity_mah", json_fixed(report.capacity_mah(), 1)),
        ("power_online", json_bool(report.power_online)),
        ("charging", json_bool(report.charging)),
        ("discharging", json_bool(report.discharging)),
        ("critical", json_bool(report.critical)),
        ("cycle_count", json_u32(report.cycle_count)),
        ("estimated_runtime_s", json_u32(report.estimated_runtime_s)),
        ("chemistry", json_text(&report.chemistry_name())),
        ("chemistry_raw", json_u32(report.chemistry)),
        ("manufacture_date", json_text(&report.manufacture_date)),
        ("serial_number", json_text(&report.serial_number)),
        ("manufacture_name", json_text(&report.manufacture_name)),
        ("device_name", json_text(&report.device_name)),
        ("technology", json_u32(report.technology)),
        ("capabilities", json_u32(report.capabilities)),
        (
            "capacity_relative",
            report.capacity_relative().to_string(),
        ),
        ("divisor", json_number(divisor)),
        ("runtime_hours", json_fixed(runtime_hours, 2)),
        (
            "time_to_full_hours",
            json_fixed(report.time_to_full_hours(), 2),
        ),
        (
            "runtime_from_rate_hours",
            json_fixed(report.runtime_hours(), 2),
        ),
    ];

    let mut out = String::from("{\n");
    for (index, (key, value)) in fields.iter().enumerate() {
        out.push_str("  \"");
        out.push_str(key);
        out.push_str("\": ");
        out.push_str(value);
        if index + 1 < fields.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("}\n");
    out
}

fn text(value: &Option<String>) -> String {
    value.clone().unwrap_or_else(|| DASH.to_string())
}

fn integer(value: Option<u32>, unit: &str) -> String {
    match value {
        Some(value) if unit.is_empty() => value.to_string(),
        Some(value) => format!("{value} {unit}"),
        None => DASH.to_string(),
    }
}

fn signed(value: Option<i64>, unit: &str) -> String {
    match value {
        Some(value) => format!("{value} {unit}"),
        None => DASH.to_string(),
    }
}

fn quantity(value: Option<f64>, precision: usize, unit: &str) -> String {
    match value {
        Some(value) => format!("{:.*} {unit}", precision, value),
        None => DASH.to_string(),
    }
}

fn flag(value: Option<bool>, yes: &str, no: &str) -> String {
    match value {
        Some(true) => yes.to_string(),
        Some(false) => no.to_string(),
        None => DASH.to_string(),
    }
}

fn charge(report: &BatteryReport) -> String {
    match (report.remaining_capacity, report.charge_percent()) {
        (Some(remaining), Some(percent)) => format!("{remaining} mWh ({percent:.1} %)"),
        (Some(remaining), None) => format!("{remaining} mWh"),
        (None, _) => DASH.to_string(),
    }
}

fn json_u32(value: Option<u32>) -> String {
    value.map_or_else(|| "null".to_string(), |value| value.to_string())
}

fn json_i64(value: Option<i64>) -> String {
    value.map_or_else(|| "null".to_string(), |value| value.to_string())
}

fn json_bool(value: Option<bool>) -> String {
    value.map_or_else(|| "null".to_string(), |value| value.to_string())
}

fn json_fixed(value: Option<f64>, precision: usize) -> String {
    value.map_or_else(|| "null".to_string(), |value| format!("{:.*}", precision, value))
}

fn json_number(value: Option<f64>) -> String {
    value.map_or_else(|| "null".to_string(), |value| {
        if value.fract() == 0.0 && value.abs() < 1e15 {
            format!("{value:.0}")
        } else {
            let text = format!("{value:.6}");
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        }
    })
}

fn json_text(value: &Option<String>) -> String {
    match value {
        Some(value) => format!("\"{}\"", json_escape(value)),
        None => "null".to_string(),
    }
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> BatteryReport {
        BatteryReport {
            instance_name: Some("ACPI\\PNP0C0A\\0_0".to_string()),
            full_charged_capacity: Some(48_732),
            designed_capacity: Some(57_000),
            remaining_capacity: Some(30_120),
            voltage_mv: Some(12_400),
            charge_rate_mw: Some(0),
            discharge_rate_mw: Some(12_500),
            power_online: Some(false),
            charging: Some(false),
            discharging: Some(true),
            critical: Some(false),
            cycle_count: Some(120),
            estimated_runtime_s: Some(8_670),
            chemistry: Some(0x4E4F_494C),
            manufacture_date: Some("2021-03-01".to_string()),
            serial_number: Some("1234".to_string()),
            manufacture_name: Some("SDI".to_string()),
            device_name: Some("DELL".to_string()),
            technology: Some(0),
            capabilities: Some(0),
        }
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

    #[test]
    fn human_report_contains_derived_values() {
        let text = render_human(&report(), None);
        assert!(text.contains("Аккумулятор: ACPI\\PNP0C0A\\0_0\n"));
        assert!(text.contains("Полная ёмкость: 48732 mWh\n"));
        assert!(text.contains("Износ: 85.5 %\n"));
        assert!(text.contains("Текущий заряд: 30120 mWh (61.8 %)\n"));
        assert!(text.contains("Ток: 1008.1 mA\n"));
        assert!(text.contains("Ёмкость: 2429.0 mAh\n"));
        assert!(text.contains("Питание: батарея\n"));
        assert!(text.contains("Разряд: идёт\n"));
        assert!(text.contains("Циклы: 120\n"));
        assert!(text.contains("Химия: LION\n"));
        assert!(text.contains("Оценка драйвера: 2.41 часов (2 ч 25 мин)\n"));
        assert!(text.contains("Время по разряду: 2.41 часов (2 ч 25 мин)\n"));
    }

    #[test]
    fn human_report_adds_divisor_line() {
        let text = render_human(&report(), Some(20_737.0));
        assert!(text.contains("Время при 20737 mW: 2.35 часов (2 ч 21 мин)\n"));
    }

    #[test]
    fn human_report_marks_missing_values() {
        let text = render_human(&BatteryReport::default(), None);
        assert!(text.contains("Полная ёмкость: —\n"));
        assert!(text.contains("Износ: —\n"));
        assert!(text.contains("Химия: —\n"));
    }

    #[test]
    fn human_report_warns_about_relative_capacity() {
        let mut report = report();
        report.capabilities = Some(0x8000_0000);
        let text = render_human(&report, None);
        assert!(text.contains("BATTERY_CAPACITY_RELATIVE"));
    }

    #[test]
    fn json_report_is_an_object_with_expected_keys() {
        let text = render_json(&report(), Some(20_737.0));
        assert!(text.starts_with("{\n"));
        assert!(text.ends_with("}\n"));
        assert!(text.contains("\"full_charged_capacity_mwh\": 48732"));
        assert!(text.contains("\"wear_percent\": 85.5"));
        assert!(text.contains("\"charge_percent\": 61.8"));
        assert!(text.contains("\"current_ma\": 1008.1"));
        assert!(text.contains("\"capacity_mah\": 2429.0"));
        assert!(text.contains("\"chemistry\": \"LION\""));
        assert!(text.contains("\"chemistry_raw\": 1313818956"));
        assert!(text.contains("\"capacity_relative\": false"));
        assert!(text.contains("\"divisor\": 20737"));
        assert!(text.contains("\"runtime_hours\": 2.35"));
        assert!(text.contains("\"runtime_from_rate_hours\": 2.41"));
    }

    #[test]
    fn json_report_escapes_backslashes() {
        let text = render_json(&report(), None);
        assert!(text.contains("\"instance_name\": \"ACPI\\\\PNP0C0A\\\\0_0\""));
    }

    #[test]
    fn json_report_uses_null_for_missing_values() {
        let text = render_json(&BatteryReport::default(), None);
        assert!(text.contains("\"full_charged_capacity_mwh\": null"));
        assert!(text.contains("\"instance_name\": null"));
        assert!(text.contains("\"divisor\": null"));
        assert!(text.contains("\"runtime_hours\": null"));
    }

    #[test]
    fn json_escape_handles_control_characters() {
        assert_eq!(json_escape("a\"b\\c\nd"), "a\\\"b\\\\c\\nd");
        assert_eq!(json_escape("\u{1}"), "\\u0001");
    }
}

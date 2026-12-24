//! Raw `BatteryStatus` dump for `--debug`.
//!
//! The regular report and the monitor filter ACPI sentinels, which is exactly
//! what makes a misbehaving driver hard to diagnose: a field that always reads
//! `0` and a field that reads `0x80000000` look the same after filtering. This
//! module prints the values as the driver returned them and marks the sentinels
//! explicitly.

use crate::battery::{Wmi, UNKNOWN_RATE, UNKNOWN_VALUE};
use crate::error::AppError;
use crate::monitor::{raw_from, RawStatus, DEBUG_PROPERTIES};

/// Reads `BatteryStatus` without filtering and renders every field.
pub fn dump(wmi: &Wmi) -> Result<String, AppError> {
    let instances = wmi.instances("BatteryStatus", DEBUG_PROPERTIES)?;
    let Some(instance) = instances.first() else {
        return Err(AppError::Debug(
            "WMI-класс BatteryStatus не вернул ни одного экземпляра".to_string(),
        ));
    };

    Ok(render(
        instance.string("InstanceName").as_deref(),
        &raw_from(instance),
    ))
}

/// Renders the raw values, marking ACPI sentinels explicitly.
pub fn render(instance_name: Option<&str>, raw: &RawStatus) -> String {
    let mut out = String::from("BatteryStatus (сырые значения WMI, без фильтрации):\n");
    if let Some(name) = instance_name {
        out.push_str(&format!("  InstanceName:   {name}\n"));
    }
    out.push_str(&format!("  Voltage:        {}\n", voltage(raw.voltage_mv)));
    out.push_str(&format!("  ChargeRate:     {}\n", rate(raw.charge_rate_mw)));
    out.push_str(&format!(
        "  DischargeRate:  {}\n",
        rate(raw.discharge_rate_mw)
    ));
    out.push_str(&format!("  Charging:       {}\n", flag(raw.charging)));
    out.push_str(&format!("  Discharging:    {}\n", flag(raw.discharging)));
    out.push_str(&format!("  PowerOnline:    {}\n", flag(raw.power_online)));
    out
}

fn voltage(value: Option<u32>) -> String {
    match value {
        Some(value) if value == UNKNOWN_VALUE => {
            format!("{value} mV  ← BATTERY_UNKNOWN_VOLTAGE (0xFFFFFFFF)")
        }
        Some(value) => format!("{value} mV"),
        None => "—".to_string(),
    }
}

fn rate(value: Option<i64>) -> String {
    match value {
        Some(value) if value == UNKNOWN_RATE => {
            format!("{value} mW  ← BATTERY_UNKNOWN_RATE (0x80000000)")
        }
        Some(value) => format!("{value} mW"),
        None => "—".to_string(),
    }
}

fn flag(value: Option<bool>) -> String {
    match value {
        Some(true) => "true".to_string(),
        Some(false) => "false".to_string(),
        None => "—".to_string(),
    }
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

    #[test]
    fn prints_plain_values() {
        let text = render(
            Some("ACPI\\PNP0C0A\\0_0"),
            &raw(
                Some(12_400),
                Some(0),
                Some(12_500),
                Some(false),
                Some(true),
                Some(false),
            ),
        );
        assert!(text.contains("InstanceName:   ACPI\\PNP0C0A\\0_0"));
        assert!(text.contains("Voltage:        12400 mV"));
        assert!(text.contains("ChargeRate:     0 mW"));
        assert!(text.contains("DischargeRate:  12500 mW"));
        assert!(text.contains("Charging:       false"));
        assert!(text.contains("Discharging:    true"));
        assert!(text.contains("PowerOnline:    false"));
    }

    #[test]
    fn marks_unknown_rate() {
        let text = render(
            None,
            &raw(
                Some(11_300),
                Some(0),
                Some(i32::MIN as i64),
                Some(false),
                Some(true),
                Some(false),
            ),
        );
        assert!(text.contains(
            "DischargeRate:  -2147483648 mW  ← BATTERY_UNKNOWN_RATE (0x80000000)"
        ));
    }

    #[test]
    fn marks_unknown_voltage() {
        let text = render(
            None,
            &raw(
                Some(u32::MAX),
                Some(0),
                Some(12_500),
                Some(false),
                Some(true),
                Some(false),
            ),
        );
        assert!(text.contains("Voltage:        4294967295 mV  ← BATTERY_UNKNOWN_VOLTAGE (0xFFFFFFFF)"));
    }

    #[test]
    fn marks_missing_values() {
        let text = render(None, &RawStatus::default());
        assert_eq!(text.matches('—').count(), 6);
    }
}

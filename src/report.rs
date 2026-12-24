//! Collecting battery parameters from the `ROOT\WMI` battery classes.
//!
//! The utility historically read a single property, `FullChargedCapacity`.
//! The neighbouring classes of the same ACPI battery driver expose the rest of
//! the picture: design capacity, current charge, voltage, charge/discharge
//! rate, cycle count, chemistry, and so on. This module reads them in one pass
//! and derives the metrics that users actually care about (wear, charge level,
//! current, capacity in mAh, time to full charge).

use crate::battery::{BatteryError, Instance, Wmi, UNKNOWN_RATE, UNKNOWN_VALUE};

/// `BATTERY_CAPACITY_RELATIVE` flag from `BATTERY_INFORMATION.Capabilities`.
///
/// When set, capacity values are relative units rather than mWh, so dividing
/// them by milliwatts is meaningless.
const BATTERY_CAPACITY_RELATIVE: u32 = 0x8000_0000;

/// Everything the utility can read about the first battery.
///
/// Every field is optional: the set of available classes and properties
/// depends on the ACPI driver and on the battery firmware.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct BatteryReport {
    /// `InstanceName` of the battery, e.g. `ACPI\PNP0C0A\0_0`.
    pub instance_name: Option<String>,
    /// `BatteryFullChargedCapacity.FullChargedCapacity`, mWh.
    pub full_charged_capacity: Option<u32>,
    /// `BatteryStaticData.DesignedCapacity`, mWh.
    pub designed_capacity: Option<u32>,
    /// `BatteryStatus.RemainingCapacity`, mWh.
    pub remaining_capacity: Option<u32>,
    /// `BatteryStatus.Voltage`, mV.
    pub voltage_mv: Option<u32>,
    /// `BatteryStatus.ChargeRate`, mW.
    pub charge_rate_mw: Option<i64>,
    /// `BatteryStatus.DischargeRate`, mW.
    pub discharge_rate_mw: Option<i64>,
    /// `BatteryStatus.PowerOnline`.
    pub power_online: Option<bool>,
    /// `BatteryStatus.Charging`.
    pub charging: Option<bool>,
    /// `BatteryStatus.Discharging`.
    pub discharging: Option<bool>,
    /// `BatteryStatus.Critical`.
    pub critical: Option<bool>,
    /// `BatteryCycleCount.CycleCount`.
    pub cycle_count: Option<u32>,
    /// `BatteryRuntime.EstimatedRuntime`, seconds.
    pub estimated_runtime_s: Option<u32>,
    /// `BatteryStaticData.Chemistry`, a packed four-character code.
    pub chemistry: Option<u32>,
    /// `BatteryStaticData.ManufactureDate`.
    pub manufacture_date: Option<String>,
    /// `BatteryStaticData.SerialNumber`.
    pub serial_number: Option<String>,
    /// `BatteryStaticData.ManufactureName`.
    pub manufacture_name: Option<String>,
    /// `BatteryStaticData.DeviceName`.
    pub device_name: Option<String>,
    /// `BatteryStaticData.Technology`.
    pub technology: Option<u32>,
    /// `BatteryStaticData.Capabilities`.
    pub capabilities: Option<u32>,
}

impl BatteryReport {
    /// Full charge capacity as a percentage of the design capacity.
    pub fn wear_percent(&self) -> Option<f64> {
        let full = self
            .full_charged_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        let design = self
            .designed_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        if design <= 0.0 {
            return None;
        }
        Some(full / design * 100.0)
    }

    /// Current charge as a percentage of the full charge capacity.
    pub fn charge_percent(&self) -> Option<f64> {
        let remaining = self
            .remaining_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        let full = self
            .full_charged_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        if full <= 0.0 {
            return None;
        }
        Some(remaining / full * 100.0)
    }

    /// The rate that describes what the battery is doing right now, in mW.
    pub fn active_rate_mw(&self) -> Option<i64> {
        let rate = match (self.discharging, self.charging) {
            (Some(true), _) => self.discharge_rate_mw,
            (_, Some(true)) => self.charge_rate_mw,
            _ => self.discharge_rate_mw.or(self.charge_rate_mw),
        };
        rate.filter(|rate| *rate != UNKNOWN_RATE)
    }

    /// Current flowing in or out of the battery, mA.
    pub fn current_ma(&self) -> Option<f64> {
        let rate = self.active_rate_mw()? as f64;
        let voltage = self
            .voltage_mv
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        if voltage <= 0.0 {
            return None;
        }
        Some(rate / voltage * 1000.0)
    }

    /// Remaining charge expressed in mAh.
    pub fn capacity_mah(&self) -> Option<f64> {
        let remaining = self
            .remaining_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        let voltage = self
            .voltage_mv
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        if voltage <= 0.0 {
            return None;
        }
        Some(remaining / voltage * 1000.0)
    }

    /// Time until the battery is fully charged, hours.
    pub fn time_to_full_hours(&self) -> Option<f64> {
        let full = self
            .full_charged_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        let remaining = self
            .remaining_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        let rate = self
            .charge_rate_mw
            .filter(|rate| *rate != UNKNOWN_RATE)? as f64;
        if rate <= 0.0 || full <= remaining {
            return None;
        }
        Some((full - remaining) / rate)
    }

    /// Time until the battery is empty at the current discharge rate, hours.
    pub fn runtime_hours(&self) -> Option<f64> {
        let remaining = self
            .remaining_capacity
            .filter(|value| *value != UNKNOWN_VALUE)? as f64;
        let rate = self
            .discharge_rate_mw
            .filter(|rate| *rate != UNKNOWN_RATE)? as f64;
        if rate <= 0.0 {
            return None;
        }
        Some(remaining / rate)
    }

    /// Whether the driver reports capacity in relative units.
    pub fn capacity_relative(&self) -> bool {
        self.capabilities
            .is_some_and(|capabilities| capabilities & BATTERY_CAPACITY_RELATIVE != 0)
    }

    /// `Chemistry` decoded from its packed four-character form.
    ///
    /// The value is stored little-endian, so `0x4E4F494C` becomes `LION`.
    pub fn chemistry_name(&self) -> Option<String> {
        let bytes = self.chemistry?.to_le_bytes();
        if bytes.iter().all(|byte| byte.is_ascii_graphic()) {
            Some(String::from_utf8_lossy(&bytes).into_owned())
        } else {
            None
        }
    }
}

/// Reads every supported battery class and merges the first battery's data.
///
/// Returns [`BatteryError::NotFound`] when `BatteryFullChargedCapacity` has no
/// instances, because that class is the anchor: without it there is no battery
/// to report on.
pub fn collect(wmi: &Wmi) -> Result<BatteryReport, BatteryError> {
    let primary = wmi
        .instances(
            "BatteryFullChargedCapacity",
            &["FullChargedCapacity", "InstanceName"],
        )?
        .into_iter()
        .next()
        .ok_or(BatteryError::NotFound)?;

    let instance_name = primary.string("InstanceName");
    let mut report = BatteryReport {
        instance_name: instance_name.clone(),
        // A zero capacity means "no data" on many drivers, so treat it as
        // missing instead of reporting a 0 % battery.
        full_charged_capacity: primary
            .capacity("FullChargedCapacity")
            .filter(|value| *value != 0),
        ..BatteryReport::default()
    };

    let status = pick(
        wmi.instances(
            "BatteryStatus",
            &[
                "InstanceName",
                "RemainingCapacity",
                "Voltage",
                "ChargeRate",
                "DischargeRate",
                "PowerOnline",
                "Charging",
                "Discharging",
                "Critical",
            ],
        )?,
        instance_name.as_deref(),
    );
    if let Some(status) = status {
        report.remaining_capacity = status.capacity("RemainingCapacity");
        report.voltage_mv = status.capacity("Voltage").filter(|value| *value != 0);
        report.charge_rate_mw = status.rate("ChargeRate");
        report.discharge_rate_mw = status.rate("DischargeRate");
        report.power_online = status.bool("PowerOnline");
        report.charging = status.bool("Charging");
        report.discharging = status.bool("Discharging");
        report.critical = status.bool("Critical");
    }

    let static_data = pick(
        wmi.instances(
            "BatteryStaticData",
            &[
                "InstanceName",
                "DesignedCapacity",
                "Chemistry",
                "ManufactureDate",
                "SerialNumber",
                "ManufactureName",
                "DeviceName",
                "Technology",
                "Capabilities",
            ],
        )?,
        instance_name.as_deref(),
    );
    if let Some(static_data) = static_data {
        report.designed_capacity = static_data
            .capacity("DesignedCapacity")
            .filter(|value| *value != 0);
        report.chemistry = static_data.u32("Chemistry");
        report.manufacture_date = static_data.string("ManufactureDate");
        report.serial_number = static_data.string("SerialNumber");
        report.manufacture_name = static_data.string("ManufactureName");
        report.device_name = static_data.string("DeviceName");
        report.technology = static_data.u32("Technology");
        report.capabilities = static_data.u32("Capabilities");
    }

    let cycles = pick(
        wmi.instances("BatteryCycleCount", &["InstanceName", "CycleCount"])?,
        instance_name.as_deref(),
    );
    if let Some(cycles) = cycles {
        report.cycle_count = cycles.u32("CycleCount");
    }

    let runtime = pick(
        wmi.instances("BatteryRuntime", &["InstanceName", "EstimatedRuntime"])?,
        instance_name.as_deref(),
    );
    if let Some(runtime) = runtime {
        // 0 and 0xFFFFFFFF both mean "no estimate available".
        report.estimated_runtime_s = runtime
            .capacity("EstimatedRuntime")
            .filter(|seconds| *seconds != 0);
    }

    Ok(report)
}

/// Picks the instance that belongs to the same battery as the anchor instance.
///
/// Falls back to the first instance when the names do not match, which keeps
/// the behaviour predictable on drivers that omit `InstanceName`.
fn pick(instances: Vec<Instance>, instance_name: Option<&str>) -> Option<Instance> {
    let mut instances = instances;
    if let Some(name) = instance_name {
        if let Some(position) = instances
            .iter()
            .position(|instance| instance.string("InstanceName").as_deref() == Some(name))
        {
            return Some(instances.swap_remove(position));
        }
    }
    instances.into_iter().next()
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
    fn computes_wear_percent() {
        let wear = report().wear_percent().unwrap();
        assert!((wear - 85.494_736_842_105_26).abs() < 1e-9);
    }

    #[test]
    fn computes_charge_percent() {
        let charge = report().charge_percent().unwrap();
        assert!((charge - 61.807_436_591_972_42).abs() < 1e-9);
    }

    #[test]
    fn computes_current_from_discharge_rate() {
        let current = report().current_ma().unwrap();
        assert!((current - 1_008.064_516_129_032_2).abs() < 1e-9);
    }

    #[test]
    fn computes_capacity_in_mah() {
        let capacity = report().capacity_mah().unwrap();
        assert!((capacity - 2_429.032_258_064_516).abs() < 1e-9);
    }

    #[test]
    fn computes_runtime_from_discharge_rate() {
        let hours = report().runtime_hours().unwrap();
        assert!((hours - 2.409_6).abs() < 1e-9);
    }

    #[test]
    fn computes_time_to_full_from_charge_rate() {
        let mut report = report();
        report.charging = Some(true);
        report.discharging = Some(false);
        report.charge_rate_mw = Some(10_000);
        let hours = report.time_to_full_hours().unwrap();
        assert!((hours - 1.861_2).abs() < 1e-9);
    }

    #[test]
    fn prefers_charge_rate_while_charging() {
        let mut report = report();
        report.charging = Some(true);
        report.discharging = Some(false);
        report.charge_rate_mw = Some(5_000);
        assert_eq!(report.active_rate_mw(), Some(5_000));
    }

    #[test]
    fn prefers_discharge_rate_while_discharging() {
        assert_eq!(report().active_rate_mw(), Some(12_500));
    }

    #[test]
    fn falls_back_to_any_rate_when_state_is_unknown() {
        let mut report = report();
        report.charging = None;
        report.discharging = None;
        assert_eq!(report.active_rate_mw(), Some(12_500));
    }

    #[test]
    fn rejects_zero_voltage() {
        let mut report = report();
        report.voltage_mv = Some(0);
        assert!(report.current_ma().is_none());
        assert!(report.capacity_mah().is_none());
    }

    #[test]
    fn rejects_zero_design_capacity() {
        let mut report = report();
        report.designed_capacity = Some(0);
        assert!(report.wear_percent().is_none());
    }

    #[test]
    fn rejects_zero_full_capacity() {
        let mut report = report();
        report.full_charged_capacity = Some(0);
        assert!(report.charge_percent().is_none());
    }

    #[test]
    fn rejects_non_positive_rates() {
        let mut report = report();
        report.discharge_rate_mw = Some(0);
        assert!(report.runtime_hours().is_none());
        report.charge_rate_mw = Some(-5);
        assert!(report.time_to_full_hours().is_none());
    }

    #[test]
    fn detects_relative_capacity_flag() {
        let mut report = report();
        assert!(!report.capacity_relative());
        report.capabilities = Some(0x8000_0000);
        assert!(report.capacity_relative());
    }

    #[test]
    fn decodes_chemistry_code() {
        assert_eq!(report().chemistry_name().as_deref(), Some("LION"));
    }

    #[test]
    fn rejects_non_printable_chemistry() {
        let mut report = report();
        report.chemistry = Some(6);
        assert!(report.chemistry_name().is_none());
    }

    #[test]
    fn missing_fields_yield_no_derived_values() {
        let empty = BatteryReport::default();
        assert!(empty.wear_percent().is_none());
        assert!(empty.charge_percent().is_none());
        assert!(empty.current_ma().is_none());
        assert!(empty.capacity_mah().is_none());
        assert!(empty.time_to_full_hours().is_none());
        assert!(empty.runtime_hours().is_none());
        assert!(empty.chemistry_name().is_none());
        assert!(!empty.capacity_relative());
    }

    #[test]
    fn ignores_unknown_rate_sentinel() {
        let mut report = report();
        report.discharge_rate_mw = Some(UNKNOWN_RATE);
        assert_eq!(report.active_rate_mw(), None);
        assert!(report.current_ma().is_none());
        assert!(report.runtime_hours().is_none());
    }

    #[test]
    fn ignores_unknown_charge_rate_sentinel() {
        let mut report = report();
        report.charging = Some(true);
        report.discharging = Some(false);
        report.charge_rate_mw = Some(UNKNOWN_RATE);
        assert_eq!(report.active_rate_mw(), None);
        assert!(report.time_to_full_hours().is_none());
    }

    #[test]
    fn ignores_unknown_capacity_sentinel() {
        let mut report = report();
        report.full_charged_capacity = Some(UNKNOWN_VALUE);
        assert!(report.wear_percent().is_none());
        assert!(report.charge_percent().is_none());
    }

    #[test]
    fn ignores_unknown_voltage_sentinel() {
        let mut report = report();
        report.voltage_mv = Some(UNKNOWN_VALUE);
        assert!(report.current_ma().is_none());
        assert!(report.capacity_mah().is_none());
    }
}

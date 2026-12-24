use std::fmt;

use crate::battery::BatteryError;

/// Short usage reminder printed after a usage error.
const USAGE: &str = "\
Использование:
  battery.exe <divisor>
  battery.exe --all [divisor]
  battery.exe --json [divisor]
  battery.exe --monitor [секунд]
  battery.exe --debug
  battery.exe --help";

/// Errors that can be reported by the command-line utility.
#[derive(Debug)]
pub enum AppError {
    /// Missing or extra command-line arguments.
    Usage(String),
    /// The divisor is not a valid finite floating-point number.
    InvalidArgument(String),
    /// The divisor is zero.
    DivisionByZero,
    /// WMI returned no BatteryFullChargedCapacity instances.
    BatteryNotFound,
    /// COM/WMI could not be initialized or queried.
    WmiUnavailable(String),
    /// FullChargedCapacity was zero, missing, or otherwise unusable.
    InvalidCapacity(String),
    /// The division produced a non-finite result.
    Calculation(String),
    /// Writing the result to stdout failed.
    Output(String),
    /// The monitoring session could not create or write its CSV file.
    Monitor(String),
    /// The raw diagnostic dump could not be produced.
    Debug(String),
}

impl AppError {
    /// Process exit code for this error. Zero is reserved for success.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage(_) => 2,
            Self::InvalidArgument(_) => 3,
            Self::DivisionByZero => 4,
            Self::BatteryNotFound => 5,
            Self::WmiUnavailable(_) => 6,
            Self::InvalidCapacity(_) => 7,
            Self::Calculation(_) => 8,
            Self::Output(_) => 9,
            Self::Monitor(_) => 10,
            Self::Debug(_) => 10,
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(message) => {
                write!(f, "ошибка использования: {message}\n{USAGE}")
            }
            Self::InvalidArgument(message) => write!(f, "ошибка аргумента: {message}"),
            Self::DivisionByZero => {
                write!(f, "ошибка деления: делитель не должен быть равен нулю")
            }
            Self::BatteryNotFound => write!(
                f,
                "аккумулятор не обнаружен: WMI-класс BatteryFullChargedCapacity не вернул ни одного экземпляра"
            ),
            Self::WmiUnavailable(message) => {
                write!(f, "не удалось получить данные через WMI: {message}")
            }
            Self::InvalidCapacity(message) => {
                write!(f, "некорректное значение FullChargedCapacity: {message}")
            }
            Self::Calculation(message) => write!(f, "ошибка вычисления: {message}"),
            Self::Output(message) => write!(f, "ошибка вывода: {message}"),
            Self::Monitor(message) => write!(f, "ошибка мониторинга: {message}"),
            Self::Debug(message) => write!(f, "ошибка диагностики: {message}"),
        }
    }
}

impl std::error::Error for AppError {}

impl From<BatteryError> for AppError {
    fn from(value: BatteryError) -> Self {
        match value {
            BatteryError::NotFound => Self::BatteryNotFound,
            BatteryError::Wmi(message) => Self::WmiUnavailable(message),
            BatteryError::InvalidCapacity(message) => Self::InvalidCapacity(message),
        }
    }
}

//! Reading battery data through WMI/COM.
//!
//! The implementation talks to WMI directly through the COM interfaces
//! `IWbemLocator`, `IWbemServices`, `IEnumWbemClassObject` and
//! `IWbemClassObject`. It does not start PowerShell, `wmic.exe`, or any other
//! external process.

use std::ffi::c_void;
use std::fmt;
use std::ptr::{null, null_mut};

type Hresult = i32;

const S_OK: Hresult = 0;
const S_FALSE: Hresult = 1;
const RPC_E_CHANGED_MODE: Hresult = 0x8001_0106u32 as Hresult;
const WBEM_E_NOT_FOUND: Hresult = 0x8004_1002u32 as Hresult;
const WBEM_E_INVALID_CLASS: Hresult = 0x8004_1010u32 as Hresult;
const WBEM_E_INVALID_PROPERTY_TYPE: Hresult = 0x8004_102Au32 as Hresult;
const WBEM_E_INVALID_PROPERTY: Hresult = 0x8004_1031u32 as Hresult;

const CLSCTX_INPROC_SERVER: u32 = 1;
const COINIT_MULTITHREADED: u32 = 0;

const WBEM_FLAG_RETURN_IMMEDIATELY: i32 = 0x10;
const WBEM_FLAG_FORWARD_ONLY: i32 = 0x20;
const WBEM_INFINITE: i32 = -1;

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;
const RPC_C_AUTHN_LEVEL_CALL: u32 = 3;
const RPC_C_IMP_LEVEL_IMPERSONATE: u32 = 3;
const EOAC_NONE: u32 = 0;

const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;
const VT_UI2: u16 = 18;
const VT_UI4: u16 = 19;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;
const VT_INT: u16 = 22;
const VT_UINT: u16 = 23;

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

// 4590F811-1D3A-11D0-891F-00AA004B2E24
const CLSID_WBEM_LOCATOR: Guid = Guid {
    data1: 0x4590_F811,
    data2: 0x1D3A,
    data3: 0x11D0,
    data4: [0x89, 0x1F, 0x00, 0xAA, 0x00, 0x4B, 0x2E, 0x24],
};

// DC12A687-737F-11CF-884D-00AA004B2E24
const IID_IWBEM_LOCATOR: Guid = Guid {
    data1: 0xDC12_A687,
    data2: 0x737F,
    data3: 0x11CF,
    data4: [0x88, 0x4D, 0x00, 0xAA, 0x00, 0x4B, 0x2E, 0x24],
};

/// The part of the Win32 `VARIANT` union that this program reads.
#[repr(C)]
union VariantData {
    i_val: i16,
    ui_val: u16,
    l_val: i32,
    ul_val: u32,
    ll_val: i64,
    ull_val: u64,
    flt_val: f32,
    dbl_val: f64,
    bstr_val: *mut u16,
    // Win32 VARIANT's union is 16 bytes on x64 because it also contains
    // DECIMAL and BRECORD. Keep the union at that size even though this
    // program only reads the numeric members above.
    decimal: [u8; 16],
}

/// Win32 `VARIANT` layout for x64 (24 bytes).
#[repr(C)]
#[allow(dead_code)]
struct Variant {
    vt: u16,
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    data: VariantData,
}

impl Default for Variant {
    fn default() -> Self {
        Self {
            vt: VT_EMPTY,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            data: VariantData { ull_val: 0 },
        }
    }
}

struct VariantGuard(Variant);

impl VariantGuard {
    fn new() -> Self {
        let mut value = Variant::default();
        // VariantInit only sets vt to VT_EMPTY; the zeroed union is valid.
        unsafe {
            let _ = VariantInit(&mut value);
        }
        Self(value)
    }

    fn as_mut_ptr(&mut self) -> *mut Variant {
        &mut self.0
    }

    fn get(&self) -> &Variant {
        &self.0
    }
}

impl Drop for VariantGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&mut self.0);
        }
    }
}

#[repr(C)]
#[allow(dead_code)]
struct IWbemLocatorVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    connect_server: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        *const u16,
        *const u16,
        *const u16,
        i32,
        *const u16,
        *mut c_void,
        *mut *mut c_void,
    ) -> Hresult,
}

#[repr(C)]
struct IWbemLocator {
    vtbl: *const IWbemLocatorVtbl,
}

#[repr(C)]
#[allow(dead_code)]
struct IWbemServicesVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,

    // IWbemServices methods before ExecQuery. Their exact signatures are not
    // needed here, but their slots must be present to keep the vtable offset.
    open_namespace: *const c_void,
    cancel_async_call: *const c_void,
    query_object_sink: *const c_void,
    get_object: *const c_void,
    get_object_async: *const c_void,
    put_class: *const c_void,
    put_class_async: *const c_void,
    delete_class: *const c_void,
    delete_class_async: *const c_void,
    create_class_enum: *const c_void,
    create_class_enum_async: *const c_void,
    put_instance: *const c_void,
    put_instance_async: *const c_void,
    delete_instance: *const c_void,
    delete_instance_async: *const c_void,
    create_instance_enum: *const c_void,
    create_instance_enum_async: *const c_void,

    exec_query: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        *const u16,
        i32,
        *mut c_void,
        *mut *mut c_void,
    ) -> Hresult,
}

#[repr(C)]
struct IWbemServices {
    vtbl: *const IWbemServicesVtbl,
}

#[repr(C)]
#[allow(dead_code)]
struct IEnumWbemClassObjectVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    reset: *const c_void,
    next: unsafe extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void, *mut u32) -> Hresult,
}

#[repr(C)]
struct IEnumWbemClassObject {
    vtbl: *const IEnumWbemClassObjectVtbl,
}

#[repr(C)]
#[allow(dead_code)]
struct IWbemClassObjectVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_qualifier_set: *const c_void,
    get: unsafe extern "system" fn(
        *mut c_void,
        *const u16,
        i32,
        *mut Variant,
        *mut i32,
        *mut i32,
    ) -> Hresult,
}

#[repr(C)]
struct IWbemClassObject {
    vtbl: *const IWbemClassObjectVtbl,
}

/// A minimal COM interface vtable accessor.
///
/// # Safety
///
/// Implementors must only be used with pointers that point to a live COM object
/// whose vtable begins with the three `IUnknown` methods and whose `Release`
/// slot has the standard signature.
unsafe trait ComInterface {
    /// Releases the COM object.
    ///
    /// # Safety
    ///
    /// `ptr` must be a non-null pointer to a live COM object of this interface
    /// type. The pointer must not be used after this call.
    unsafe fn release(ptr: *mut Self);
}

unsafe impl ComInterface for IWbemLocator {
    unsafe fn release(ptr: *mut Self) {
        let vtbl = &*(*ptr).vtbl;
        (vtbl.release)(ptr as *mut c_void);
    }
}

unsafe impl ComInterface for IWbemServices {
    unsafe fn release(ptr: *mut Self) {
        let vtbl = &*(*ptr).vtbl;
        (vtbl.release)(ptr as *mut c_void);
    }
}

unsafe impl ComInterface for IEnumWbemClassObject {
    unsafe fn release(ptr: *mut Self) {
        let vtbl = &*(*ptr).vtbl;
        (vtbl.release)(ptr as *mut c_void);
    }
}

unsafe impl ComInterface for IWbemClassObject {
    unsafe fn release(ptr: *mut Self) {
        let vtbl = &*(*ptr).vtbl;
        (vtbl.release)(ptr as *mut c_void);
    }
}

struct ComPtr<T: ComInterface> {
    ptr: *mut T,
}

impl<T: ComInterface> ComPtr<T> {
    unsafe fn from_raw(ptr: *mut T) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr })
        }
    }

    fn as_ptr(&self) -> *mut T {
        self.ptr
    }
}

impl<T: ComInterface> Drop for ComPtr<T> {
    fn drop(&mut self) {
        unsafe {
            T::release(self.ptr);
        }
    }
}

struct Bstr(*mut u16);

impl Bstr {
    fn new(value: &str) -> Result<Self, BatteryError> {
        let mut wide: Vec<u16> = value.encode_utf16().collect();
        wide.push(0);
        let ptr = unsafe { SysAllocString(wide.as_ptr()) };
        if ptr.is_null() {
            Err(BatteryError::Wmi(
                "не удалось выделить BSTR для запроса WMI".to_string(),
            ))
        } else {
            Ok(Self(ptr))
        }
    }

    fn as_ptr(&self) -> *const u16 {
        self.0
    }
}

impl Drop for Bstr {
    fn drop(&mut self) {
        unsafe {
            SysFreeString(self.0);
        }
    }
}

struct ComGuard {
    initialized: bool,
}

impl ComGuard {
    fn new() -> Result<Self, BatteryError> {
        let hr = unsafe { CoInitializeEx(null_mut(), COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self { initialized: true })
        } else if hr == RPC_E_CHANGED_MODE {
            // COM is already initialized on this thread in another apartment
            // model. WMI can still be used, but we must not call CoUninitialize.
            Ok(Self { initialized: false })
        } else {
            Err(BatteryError::Wmi(format!(
                "CoInitializeEx завершился с HRESULT {}",
                hresult_hex(hr)
            )))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: u32) -> Hresult;
    fn CoUninitialize();
    fn CoCreateInstance(
        rclsid: *const Guid,
        p_unk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> Hresult;
    fn CoSetProxyBlanket(
        p_proxy: *mut c_void,
        dw_authn_svc: u32,
        dw_authz_svc: u32,
        p_server_princ_name: *const u16,
        dw_authn_level: u32,
        dw_imp_level: u32,
        p_auth_info: *mut c_void,
        dw_capabilities: u32,
    ) -> Hresult;
}

#[link(name = "oleaut32")]
unsafe extern "system" {
    fn SysAllocString(psz: *const u16) -> *mut u16;
    fn SysFreeString(bstr: *mut u16);
    fn SysStringLen(bstr: *const u16) -> u32;
    fn VariantInit(pvarg: *mut Variant) -> Hresult;
    fn VariantClear(pvarg: *mut Variant) -> Hresult;
}

/// `BATTERY_UNKNOWN_RATE` from the Windows battery API: the driver cannot
/// report the charge or discharge rate right now.
pub const UNKNOWN_RATE: i64 = i32::MIN as i64;

/// `BATTERY_UNKNOWN_CAPACITY`, `BATTERY_UNKNOWN_VOLTAGE` and
/// `BATTERY_UNKNOWN_TIME` all use `0xFFFFFFFF`.
pub const UNKNOWN_VALUE: u32 = u32::MAX;

/// Errors produced while reading the battery data.
#[derive(Debug)]
pub enum BatteryError {
    /// WMI is available, but there is no BatteryFullChargedCapacity instance.
    NotFound,
    /// COM/WMI initialization or a WMI call failed.
    Wmi(String),
    /// A property exists but its value is zero, missing, or not a valid number.
    InvalidCapacity(String),
}

impl fmt::Display for BatteryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "аккумулятор не обнаружен"),
            Self::Wmi(message) => write!(f, "{message}"),
            Self::InvalidCapacity(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for BatteryError {}

/// A connection to the `ROOT\WMI` namespace.
///
/// The connection keeps COM initialized for its whole lifetime. Fields are
/// declared in drop order: the WMI services must be released before
/// `CoUninitialize` runs.
pub struct Wmi {
    services: ComPtr<IWbemServices>,
    _com: ComGuard,
}

impl Wmi {
    /// Initializes COM and connects to `ROOT\WMI`.
    pub fn connect() -> Result<Self, BatteryError> {
        let com = ComGuard::new()?;
        let locator = create_locator()?;
        let services = connect_server(&locator)?;

        // Best-effort proxy security. Local WMI normally works without it, so a
        // failure here is not fatal; the following query will report the real
        // error.
        unsafe {
            let _ = CoSetProxyBlanket(
                services.as_ptr() as *mut c_void,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                null_mut(),
                EOAC_NONE,
            );
        }

        Ok(Self {
            services,
            _com: com,
        })
    }

    /// Runs `SELECT <properties> FROM <class>` and returns every instance.
    ///
    /// A class that does not exist on this machine is not an error: battery
    /// classes are optional and depend on the ACPI driver, so an empty vector
    /// is returned instead.
    pub fn instances(
        &self,
        class: &str,
        properties: &[&str],
    ) -> Result<Vec<Instance>, BatteryError> {
        let query = format!("SELECT {} FROM {}", properties.join(", "), class);
        let Some(enumerator) = self.exec_query(&query)? else {
            return Ok(Vec::new());
        };

        let mut instances = Vec::new();
        while let Some(object) = next_object(&enumerator)? {
            instances.push(Instance { object });
        }
        Ok(instances)
    }

    fn exec_query(
        &self,
        query: &str,
    ) -> Result<Option<ComPtr<IEnumWbemClassObject>>, BatteryError> {
        let language = Bstr::new("WQL")?;
        let query_bstr = Bstr::new(query)?;
        let mut raw: *mut c_void = null_mut();
        let vtbl = unsafe { &*(*self.services.as_ptr()).vtbl };
        let hr = unsafe {
            (vtbl.exec_query)(
                self.services.as_ptr() as *mut c_void,
                language.as_ptr(),
                query_bstr.as_ptr(),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                null_mut(),
                &mut raw,
            )
        };
        if hr < 0 {
            if hr == WBEM_E_NOT_FOUND || hr == WBEM_E_INVALID_CLASS {
                return Ok(None);
            }
            return Err(BatteryError::Wmi(format!(
                "ExecQuery({query}) завершился с HRESULT {}",
                hresult_hex(hr)
            )));
        }

        let ptr = raw as *mut IEnumWbemClassObject;
        match unsafe { ComPtr::from_raw(ptr) } {
            Some(enumerator) => Ok(Some(enumerator)),
            None => Err(BatteryError::Wmi(
                "ExecQuery вернул null-указатель перечислителя".to_string(),
            )),
        }
    }
}

/// One WMI instance returned by a query.
pub struct Instance {
    object: ComPtr<IWbemClassObject>,
}

impl Instance {
    /// Reads a property as a raw `VARIANT`, returning the failing HRESULT.
    fn variant(&self, name: &str) -> Result<VariantGuard, Hresult> {
        let name = wide_null(name);
        let mut variant = VariantGuard::new();
        let vtbl = unsafe { &*(*self.object.as_ptr()).vtbl };
        let hr = unsafe {
            (vtbl.get)(
                self.object.as_ptr() as *mut c_void,
                name.as_ptr(),
                0,
                variant.as_mut_ptr(),
                null_mut(),
                null_mut(),
            )
        };
        if hr < 0 {
            Err(hr)
        } else {
            Ok(variant)
        }
    }

    /// Reads an unsigned integer property.
    ///
    /// Returns `None` when the property is missing, has an unexpected type, or
    /// does not fit into `u32`.
    pub fn u32(&self, name: &str) -> Option<u32> {
        let variant = self.variant(name).ok()?;
        u32::try_from(variant_to_u64(variant.get()).ok()?).ok()
    }

    /// Reads a signed integer property.
    pub fn i64(&self, name: &str) -> Option<i64> {
        let variant = self.variant(name).ok()?;
        variant_to_i64(variant.get()).ok()
    }

    /// Reads a boolean property.
    pub fn bool(&self, name: &str) -> Option<bool> {
        let variant = self.variant(name).ok()?;
        variant_to_bool(variant.get()).ok()
    }

    /// Reads a string property.
    pub fn string(&self, name: &str) -> Option<String> {
        let variant = self.variant(name).ok()?;
        variant_to_string(variant.get()).ok()
    }

    /// Reads a signed rate in mW, treating `BATTERY_UNKNOWN_RATE` as missing.
    ///
    /// ACPI uses `0x80000000` (`i32::MIN`) to say "rate unknown", which is
    /// exactly the value that used to leak into the CSV as `-2147483648`.
    pub fn rate(&self, name: &str) -> Option<i64> {
        self.i64(name).filter(|rate| *rate != UNKNOWN_RATE)
    }

    /// Reads an unsigned capacity or voltage, treating `0xFFFFFFFF` as missing.
    pub fn capacity(&self, name: &str) -> Option<u32> {
        self.u32(name).filter(|value| *value != UNKNOWN_VALUE)
    }

    /// Reads `FullChargedCapacity` with the strict validation used by the
    /// legacy single-value mode.
    pub fn full_charged_capacity(&self) -> Result<u32, BatteryError> {
        match self.variant("FullChargedCapacity") {
            Ok(variant) => capacity_from_variant(variant.get()),
            Err(hr)
                if hr == WBEM_E_NOT_FOUND
                    || hr == WBEM_E_INVALID_PROPERTY
                    || hr == WBEM_E_INVALID_PROPERTY_TYPE =>
            {
                Err(BatteryError::InvalidCapacity(
                    "свойство FullChargedCapacity отсутствует или имеет неверный тип".to_string(),
                ))
            }
            Err(hr) => Err(BatteryError::Wmi(format!(
                "IWbemClassObject::Get(FullChargedCapacity) завершился с HRESULT {}",
                hresult_hex(hr)
            ))),
        }
    }
}

/// Reads `FullChargedCapacity` from `root\WMI` class
/// `BatteryFullChargedCapacity`.
///
/// The returned value is the battery's full charge capacity in mWh.
pub fn read_full_charged_capacity() -> Result<u32, BatteryError> {
    let wmi = Wmi::connect()?;
    let instances = wmi.instances("BatteryFullChargedCapacity", &["FullChargedCapacity"])?;
    let Some(instance) = instances.first() else {
        return Err(BatteryError::NotFound);
    };
    instance.full_charged_capacity()
}

fn create_locator() -> Result<ComPtr<IWbemLocator>, BatteryError> {
    let mut raw: *mut c_void = null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_WBEM_LOCATOR,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IWBEM_LOCATOR,
            &mut raw,
        )
    };
    if hr < 0 {
        return Err(BatteryError::Wmi(format!(
            "CoCreateInstance(IWbemLocator) завершился с HRESULT {}",
            hresult_hex(hr)
        )));
    }

    let ptr = raw as *mut IWbemLocator;
    unsafe { ComPtr::from_raw(ptr) }.ok_or_else(|| {
        BatteryError::Wmi("CoCreateInstance(IWbemLocator) вернул null-указатель".to_string())
    })
}

fn connect_server(locator: &ComPtr<IWbemLocator>) -> Result<ComPtr<IWbemServices>, BatteryError> {
    let namespace = Bstr::new("ROOT\\WMI")?;
    let mut raw: *mut c_void = null_mut();
    let vtbl = unsafe { &*(*locator.as_ptr()).vtbl };
    let hr = unsafe {
        (vtbl.connect_server)(
            locator.as_ptr() as *mut c_void,
            namespace.as_ptr(),
            null(),
            null(),
            null(),
            0,
            null(),
            null_mut(),
            &mut raw,
        )
    };
    if hr < 0 {
        return Err(BatteryError::Wmi(format!(
            "ConnectServer(ROOT\\WMI) завершился с HRESULT {}",
            hresult_hex(hr)
        )));
    }

    let ptr = raw as *mut IWbemServices;
    unsafe { ComPtr::from_raw(ptr) }.ok_or_else(|| {
        BatteryError::Wmi("ConnectServer(ROOT\\WMI) вернул null-указатель".to_string())
    })
}

fn next_object(
    enumerator: &ComPtr<IEnumWbemClassObject>,
) -> Result<Option<ComPtr<IWbemClassObject>>, BatteryError> {
    let mut raw: *mut c_void = null_mut();
    let mut returned: u32 = 0;
    let vtbl = unsafe { &*(*enumerator.as_ptr()).vtbl };
    let hr = unsafe {
        (vtbl.next)(
            enumerator.as_ptr() as *mut c_void,
            WBEM_INFINITE,
            1,
            &mut raw,
            &mut returned,
        )
    };
    if hr < 0 {
        if hr == WBEM_E_NOT_FOUND || hr == WBEM_E_INVALID_CLASS {
            return Ok(None);
        }
        return Err(BatteryError::Wmi(format!(
            "IEnumWbemClassObject::Next завершился с HRESULT {}",
            hresult_hex(hr)
        )));
    }
    if returned == 0 || raw.is_null() {
        return Ok(None);
    }

    let ptr = raw as *mut IWbemClassObject;
    Ok(unsafe { ComPtr::from_raw(ptr) })
}

fn capacity_from_variant(variant: &Variant) -> Result<u32, BatteryError> {
    let value = variant_to_u64(variant)?;

    if value == 0 {
        return Err(BatteryError::InvalidCapacity(
            "значение равно 0".to_string(),
        ));
    }
    if value > u32::MAX as u64 {
        return Err(BatteryError::InvalidCapacity(format!(
            "значение {value} выходит за диапазон uint32"
        )));
    }

    Ok(value as u32)
}

fn variant_to_u64(variant: &Variant) -> Result<u64, BatteryError> {
    unsafe {
        match variant.vt {
            VT_I2 => signed_to_u64(variant.data.i_val as i64),
            VT_UI2 => Ok(variant.data.ui_val as u64),
            VT_I4 | VT_INT => signed_to_u64(variant.data.l_val as i64),
            VT_UI4 | VT_UINT => Ok(variant.data.ul_val as u64),
            VT_I8 => signed_to_u64(variant.data.ll_val),
            VT_UI8 => Ok(variant.data.ull_val),
            VT_R4 => float_to_u64(variant.data.flt_val as f64),
            VT_R8 => float_to_u64(variant.data.dbl_val),
            VT_BSTR => {
                let text = bstr_to_string(variant.data.bstr_val)?;
                text.trim().parse::<u64>().map_err(|_| {
                    BatteryError::InvalidCapacity(format!(
                        "строка {text:?} не является целым числом"
                    ))
                })
            }
            VT_EMPTY | VT_NULL => Err(BatteryError::InvalidCapacity(
                "значение отсутствует (VT_EMPTY/VT_NULL)".to_string(),
            )),
            other => Err(BatteryError::InvalidCapacity(format!(
                "неподдерживаемый тип VARIANT: {other}"
            ))),
        }
    }
}

fn variant_to_i64(variant: &Variant) -> Result<i64, BatteryError> {
    unsafe {
        match variant.vt {
            VT_I2 => Ok(variant.data.i_val as i64),
            VT_UI2 => Ok(variant.data.ui_val as i64),
            VT_I4 | VT_INT => Ok(variant.data.l_val as i64),
            VT_UI4 | VT_UINT => Ok(variant.data.ul_val as i64),
            VT_I8 => Ok(variant.data.ll_val),
            VT_UI8 => i64::try_from(variant.data.ull_val).map_err(|_| {
                BatteryError::InvalidCapacity(format!(
                    "значение {} выходит за диапазон int64",
                    variant.data.ull_val
                ))
            }),
            VT_R4 => float_to_i64(variant.data.flt_val as f64),
            VT_R8 => float_to_i64(variant.data.dbl_val),
            VT_BSTR => {
                let text = bstr_to_string(variant.data.bstr_val)?;
                text.trim().parse::<i64>().map_err(|_| {
                    BatteryError::InvalidCapacity(format!(
                        "строка {text:?} не является целым числом"
                    ))
                })
            }
            VT_EMPTY | VT_NULL => Err(BatteryError::InvalidCapacity(
                "значение отсутствует (VT_EMPTY/VT_NULL)".to_string(),
            )),
            other => Err(BatteryError::InvalidCapacity(format!(
                "неподдерживаемый тип VARIANT: {other}"
            ))),
        }
    }
}

fn variant_to_bool(variant: &Variant) -> Result<bool, BatteryError> {
    unsafe {
        match variant.vt {
            // VARIANT_BOOL uses -1 (0xFFFF) for true and 0 for false.
            VT_BOOL | VT_I2 => Ok(variant.data.i_val != 0),
            VT_UI2 => Ok(variant.data.ui_val != 0),
            VT_I4 | VT_INT => Ok(variant.data.l_val != 0),
            VT_UI4 | VT_UINT => Ok(variant.data.ul_val != 0),
            VT_I8 => Ok(variant.data.ll_val != 0),
            VT_UI8 => Ok(variant.data.ull_val != 0),
            VT_EMPTY | VT_NULL => Err(BatteryError::InvalidCapacity(
                "значение отсутствует (VT_EMPTY/VT_NULL)".to_string(),
            )),
            other => Err(BatteryError::InvalidCapacity(format!(
                "неподдерживаемый тип VARIANT: {other}"
            ))),
        }
    }
}

fn variant_to_string(variant: &Variant) -> Result<String, BatteryError> {
    unsafe {
        match variant.vt {
            VT_BSTR => bstr_to_string(variant.data.bstr_val),
            VT_EMPTY | VT_NULL => Err(BatteryError::InvalidCapacity(
                "значение отсутствует (VT_EMPTY/VT_NULL)".to_string(),
            )),
            other => Err(BatteryError::InvalidCapacity(format!(
                "неподдерживаемый тип VARIANT: {other}"
            ))),
        }
    }
}

/// Copies a `BSTR` into an owned `String`.
///
/// # Safety
///
/// `ptr` must be null or a valid `BSTR` allocated by `SysAllocString`.
unsafe fn bstr_to_string(ptr: *mut u16) -> Result<String, BatteryError> {
    if ptr.is_null() {
        return Err(BatteryError::InvalidCapacity(
            "значение BSTR равно null".to_string(),
        ));
    }
    let len = SysStringLen(ptr) as usize;
    Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
        ptr, len,
    )))
}

fn signed_to_u64(value: i64) -> Result<u64, BatteryError> {
    if value < 0 {
        Err(BatteryError::InvalidCapacity(format!(
            "отрицательное значение {value}"
        )))
    } else {
        Ok(value as u64)
    }
}

fn float_to_u64(value: f64) -> Result<u64, BatteryError> {
    if !value.is_finite() {
        return Err(BatteryError::InvalidCapacity(
            "значение не является конечным числом".to_string(),
        ));
    }
    if value < 0.0 {
        return Err(BatteryError::InvalidCapacity(format!(
            "отрицательное значение {value}"
        )));
    }
    if value.fract() != 0.0 {
        return Err(BatteryError::InvalidCapacity(format!(
            "значение {value} не является целым числом"
        )));
    }
    if value > u32::MAX as f64 {
        return Err(BatteryError::InvalidCapacity(format!(
            "значение {value} выходит за диапазон uint32"
        )));
    }
    Ok(value as u64)
}

fn float_to_i64(value: f64) -> Result<i64, BatteryError> {
    if !value.is_finite() {
        return Err(BatteryError::InvalidCapacity(
            "значение не является конечным числом".to_string(),
        ));
    }
    if value.fract() != 0.0 {
        return Err(BatteryError::InvalidCapacity(format!(
            "значение {value} не является целым числом"
        )));
    }
    if value < i64::MIN as f64 || value > i64::MAX as f64 {
        return Err(BatteryError::InvalidCapacity(format!(
            "значение {value} выходит за диапазон int64"
        )));
    }
    Ok(value as i64)
}

fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn hresult_hex(hr: Hresult) -> String {
    format!("0x{:08X}", hr as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn variant(vt: u16, data: VariantData) -> Variant {
        Variant {
            vt,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            data,
        }
    }

    #[test]
    fn variant_layout_matches_win32_x64() {
        assert_eq!(std::mem::size_of::<VariantData>(), 16);
        assert_eq!(std::mem::size_of::<Variant>(), 24);
    }

    #[test]
    fn reads_unsigned_32_bit_capacity() {
        let value = variant(VT_UI4, VariantData { ul_val: 48_732 });
        assert_eq!(capacity_from_variant(&value).unwrap(), 48_732);
    }

    #[test]
    fn reads_signed_32_bit_capacity() {
        let value = variant(VT_I4, VariantData { l_val: 48_732 });
        assert_eq!(capacity_from_variant(&value).unwrap(), 48_732);
    }

    #[test]
    fn reads_unsigned_16_bit_capacity() {
        let value = variant(VT_UI2, VariantData { ui_val: 48_000 });
        assert_eq!(capacity_from_variant(&value).unwrap(), 48_000);
    }

    #[test]
    fn reads_64_bit_capacity() {
        let value = variant(VT_UI8, VariantData { ull_val: 48_732 });
        assert_eq!(capacity_from_variant(&value).unwrap(), 48_732);
    }

    #[test]
    fn reads_integral_double_capacity() {
        let value = variant(VT_R8, VariantData { dbl_val: 48_732.0 });
        assert_eq!(capacity_from_variant(&value).unwrap(), 48_732);
    }

    #[test]
    fn rejects_zero_capacity() {
        let value = variant(VT_UI4, VariantData { ul_val: 0 });
        assert!(matches!(
            capacity_from_variant(&value),
            Err(BatteryError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn rejects_negative_capacity() {
        let value = variant(VT_I4, VariantData { l_val: -1 });
        assert!(matches!(
            capacity_from_variant(&value),
            Err(BatteryError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn rejects_capacity_above_uint32() {
        let value = variant(
            VT_UI8,
            VariantData {
                ull_val: u32::MAX as u64 + 1,
            },
        );
        assert!(matches!(
            capacity_from_variant(&value),
            Err(BatteryError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn rejects_fractional_capacity() {
        let value = variant(VT_R8, VariantData { dbl_val: 48_732.5 });
        assert!(matches!(
            capacity_from_variant(&value),
            Err(BatteryError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn rejects_missing_capacity() {
        let value = variant(VT_NULL, VariantData { ull_val: 0 });
        assert!(matches!(
            capacity_from_variant(&value),
            Err(BatteryError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn rejects_unsupported_variant_type() {
        let value = variant(0x4000, VariantData { ull_val: 48_732 });
        assert!(matches!(
            capacity_from_variant(&value),
            Err(BatteryError::InvalidCapacity(_))
        ));
    }

    #[test]
    fn reads_variant_bool() {
        let truthy = variant(VT_BOOL, VariantData { i_val: -1 });
        let falsy = variant(VT_BOOL, VariantData { i_val: 0 });
        assert!(variant_to_bool(&truthy).unwrap());
        assert!(!variant_to_bool(&falsy).unwrap());
    }

    #[test]
    fn reads_signed_rate() {
        let value = variant(VT_I4, VariantData { l_val: -717 });
        assert_eq!(variant_to_i64(&value).unwrap(), -717);
    }

    #[test]
    fn reads_unsigned_rate_as_i64() {
        let value = variant(VT_UI4, VariantData { ul_val: 717 });
        assert_eq!(variant_to_i64(&value).unwrap(), 717);
    }

    #[test]
    fn rejects_negative_unsigned_rate() {
        let value = variant(VT_I4, VariantData { l_val: -1 });
        assert!(variant_to_u64(&value).is_err());
    }

    #[test]
    fn reads_bstr_string() {
        let bstr = Bstr::new("LION").unwrap();
        let value = variant(VT_BSTR, VariantData { bstr_val: bstr.0 });
        assert_eq!(variant_to_string(&value).unwrap(), "LION");
    }

    #[test]
    fn rejects_null_bstr() {
        let value = variant(VT_BSTR, VariantData { bstr_val: null_mut() });
        assert!(variant_to_string(&value).is_err());
    }

    #[test]
    fn rejects_non_string_variant_as_string() {
        let value = variant(VT_UI4, VariantData { ul_val: 1 });
        assert!(variant_to_string(&value).is_err());
    }
}

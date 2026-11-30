//! Native vendor GPU telemetry via dynamic DLL loading (AMD ADL & Intel IGCL).
//! Falls back gracefully when the vendor driver DLL is not present.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::mem;
    use std::ptr;
    use windows::core::PCSTR;
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    #[derive(Default, Clone, Copy)]
    pub struct VendorReading {
        pub usage: Option<f32>,
        pub temp: Option<u32>,
        pub mhz: Option<u32>,
    }

    unsafe fn load_dll(name: &str) -> Option<HMODULE> {
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        unsafe { LoadLibraryW(windows::core::PCWSTR(wide.as_ptr())).ok() }
    }

    unsafe fn get_proc<T>(module: HMODULE, name: &[u8]) -> Option<T> {
        let addr = unsafe { GetProcAddress(module, PCSTR(name.as_ptr())) }?;
        Some(unsafe { mem::transmute_copy(&addr) })
    }

    // -------------------------------------------------------------------------
    // AMD ADL (atiadlxx.dll)
    // -------------------------------------------------------------------------
    const ADL_MAX_PATH: usize = 256;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AdlAdapterInfo {
        size: i32,
        adapter_index: i32,
        udid: [u8; ADL_MAX_PATH],
        bus_number: i32,
        device_number: i32,
        function_number: i32,
        vendor_id: i32,
        adapter_name: [u8; ADL_MAX_PATH],
        display_name: [u8; ADL_MAX_PATH],
        present: i32,
        exist: i32,
        driver_path: [u8; ADL_MAX_PATH],
        driver_path_ext: [u8; ADL_MAX_PATH],
        pnp_string: [u8; ADL_MAX_PATH],
        os_display_index: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct AdlTemperature {
        size: i32,
        temperature: i32, // millidegrees Celsius
    }

    #[repr(C)]
    #[derive(Default)]
    struct AdlPmActivity {
        size: i32,
        engine_clock: i32,       // 10 kHz units
        memory_clock: i32,       // 10 kHz units
        vddc: i32,               // mV
        activity_percent: i32,   // 0..100
        current_performance_level: i32,
        current_bus_speed: i32,
        current_bus_lanes: i32,
        max_bus_lanes: i32,
        reserved: i32,
    }

    type AdlMallocFn = unsafe extern "C" fn(i32) -> *mut c_void;
    type Adl2MainControlCreateFn = unsafe extern "C" fn(AdlMallocFn, i32, *mut *mut c_void) -> i32;
    type Adl2MainControlDestroyFn = unsafe extern "C" fn(*mut c_void) -> i32;
    type Adl2AdapterNumberFn = unsafe extern "C" fn(*mut c_void, *mut i32) -> i32;
    type Adl2AdapterInfoGetFn = unsafe extern "C" fn(*mut c_void, *mut AdlAdapterInfo, i32) -> i32;
    type Adl2Od5TempGetFn = unsafe extern "C" fn(*mut c_void, i32, i32, *mut AdlTemperature) -> i32;
    type Adl2Od5ActivityGetFn = unsafe extern "C" fn(*mut c_void, i32, *mut AdlPmActivity) -> i32;
    type Adl2OdnTempGetFn = unsafe extern "C" fn(*mut c_void, i32, i32, *mut i32) -> i32;

    unsafe extern "C" fn adl_malloc(size: i32) -> *mut c_void {
        if size <= 0 {
            return ptr::null_mut();
        }
        let layout = std::alloc::Layout::from_size_align(size as usize, 8).unwrap();
        unsafe { std::alloc::alloc_zeroed(layout).cast() }
    }

    pub struct AmdAdl {
        module: HMODULE,
        context: *mut c_void,
        adapter_index: i32,
        destroy_fn: Adl2MainControlDestroyFn,
        od5_temp: Option<Adl2Od5TempGetFn>,
        od5_activity: Option<Adl2Od5ActivityGetFn>,
        odn_temp: Option<Adl2OdnTempGetFn>,
    }

    unsafe impl Send for AmdAdl {}

    impl AmdAdl {
        pub fn new() -> Option<Self> {
            unsafe {
                let module = load_dll("atiadlxx.dll")?;
                let create: Adl2MainControlCreateFn = get_proc(module, b"ADL2_Main_Control_Create\0")?;
                let destroy_fn: Adl2MainControlDestroyFn = get_proc(module, b"ADL2_Main_Control_Destroy\0")?;
                let num_fn: Adl2AdapterNumberFn = get_proc(module, b"ADL2_Adapter_NumberOfAdapters_Get\0")?;
                let info_fn: Adl2AdapterInfoGetFn = get_proc(module, b"ADL2_Adapter_AdapterInfo_Get\0")?;

                let mut context = ptr::null_mut();
                if create(adl_malloc, 1, &mut context) != 0 || context.is_null() {
                    let _ = FreeLibrary(module);
                    return None;
                }

                let mut count = 0i32;
                if num_fn(context, &mut count) != 0 || count <= 0 {
                    destroy_fn(context);
                    let _ = FreeLibrary(module);
                    return None;
                }

                let mut infos = vec![mem::zeroed::<AdlAdapterInfo>(); count as usize];
                let buf_size = (count as usize * mem::size_of::<AdlAdapterInfo>()) as i32;
                let mut adapter_index = 0;
                if info_fn(context, infos.as_mut_ptr(), buf_size) == 0 {
                    if let Some(info) = infos.iter().find(|i| i.present != 0 && i.vendor_id == 0x1002) {
                        adapter_index = info.adapter_index;
                    }
                }

                Some(Self {
                    module,
                    context,
                    adapter_index,
                    destroy_fn,
                    od5_temp: get_proc(module, b"ADL2_Overdrive5_Temperature_Get\0"),
                    od5_activity: get_proc(module, b"ADL2_Overdrive5_CurrentActivity_Get\0"),
                    odn_temp: get_proc(module, b"ADL2_OverdriveN_Temperature_Get\0"),
                })
            }
        }

        pub fn sample(&self) -> VendorReading {
            let mut reading = VendorReading::default();
            unsafe {
                if let Some(odn_temp) = self.odn_temp {
                    let mut milli = 0i32;
                    if odn_temp(self.context, self.adapter_index, 1, &mut milli) == 0 && (0..=150_000).contains(&milli) {
                        reading.temp = Some((milli / 1000) as u32);
                    }
                }
                if reading.temp.is_none() {
                    if let Some(od5_temp) = self.od5_temp {
                        let mut t = AdlTemperature { size: mem::size_of::<AdlTemperature>() as i32, temperature: 0 };
                        if od5_temp(self.context, self.adapter_index, 0, &mut t) == 0 && (0..=150_000).contains(&t.temperature) {
                            reading.temp = Some((t.temperature / 1000) as u32);
                        }
                    }
                }
                if let Some(od5_act) = self.od5_activity {
                    let mut act = AdlPmActivity { size: mem::size_of::<AdlPmActivity>() as i32, ..Default::default() };
                    if od5_act(self.context, self.adapter_index, &mut act) == 0 {
                        if (0..=100).contains(&act.activity_percent) {
                            reading.usage = Some(act.activity_percent as f32);
                        }
                        if act.engine_clock > 0 {
                            reading.mhz = Some((act.engine_clock / 100) as u32);
                        }
                    }
                }
            }
            reading
        }
    }

    impl Drop for AmdAdl {
        fn drop(&mut self) {
            unsafe {
                (self.destroy_fn)(self.context);
                let _ = FreeLibrary(self.module);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Intel IGCL (ControlLib.dll)
    // -------------------------------------------------------------------------
    #[repr(C)]
    struct CtlInitArgs {
        size: u32,
        version: u8,
        app_version: u32,
        flags: u32,
        supported_version: u32,
        application_uid: [u8; 16],
    }

    #[repr(C)]
    #[derive(Default)]
    struct CtlClockState {
        size: u32,
        version: u8,
        frequency: u64, // MHz
    }

    type CtlInitFn = unsafe extern "C" fn(*mut CtlInitArgs, *mut *mut c_void) -> i32;
    type CtlCloseFn = unsafe extern "C" fn(*mut c_void) -> i32;
    type CtlEnumDevicesFn = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
    type CtlEnumTempFn = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
    type CtlTempGetStateFn = unsafe extern "C" fn(*mut c_void, *mut f64) -> i32;
    type CtlEnumClockFn = unsafe extern "C" fn(*mut c_void, *mut u32, *mut *mut c_void) -> i32;
    type CtlClockGetStateFn = unsafe extern "C" fn(*mut c_void, *mut CtlClockState) -> i32;

    pub struct IntelIgcl {
        module: HMODULE,
        api: *mut c_void,
        temp_handles: Vec<*mut c_void>,
        clock_handles: Vec<*mut c_void>,
        close_fn: CtlCloseFn,
        temp_get: Option<CtlTempGetStateFn>,
        clock_get: Option<CtlClockGetStateFn>,
    }

    unsafe impl Send for IntelIgcl {}

    impl IntelIgcl {
        pub fn new() -> Option<Self> {
            unsafe {
                let module = load_dll("ControlLib.dll")?;
                let init: CtlInitFn = get_proc(module, b"ctlInit\0")?;
                let close_fn: CtlCloseFn = get_proc(module, b"ctlClose\0")?;
                let enum_dev: CtlEnumDevicesFn = get_proc(module, b"ctlEnumerateDevices\0")?;

                let mut args = CtlInitArgs {
                    size: mem::size_of::<CtlInitArgs>() as u32,
                    version: 0,
                    app_version: 0x00010000,
                    flags: 0,
                    supported_version: 0,
                    application_uid: [0u8; 16],
                };
                let mut api = ptr::null_mut();
                if init(&mut args, &mut api) != 0 || api.is_null() {
                    let _ = FreeLibrary(module);
                    return None;
                }

                let mut dev_count = 0u32;
                if enum_dev(api, &mut dev_count, ptr::null_mut()) != 0 || dev_count == 0 {
                    close_fn(api);
                    let _ = FreeLibrary(module);
                    return None;
                }
                let mut devs = vec![ptr::null_mut(); dev_count as usize];
                if enum_dev(api, &mut dev_count, devs.as_mut_ptr()) != 0 || devs.is_empty() {
                    close_fn(api);
                    let _ = FreeLibrary(module);
                    return None;
                }

                let device = devs[0];
                let mut temp_handles = Vec::new();
                if let Some(enum_temp) = get_proc::<CtlEnumTempFn>(module, b"ctlEnumTemperatureSensors\0") {
                    let mut count = 0u32;
                    if enum_temp(device, &mut count, ptr::null_mut()) == 0 && count > 0 {
                        temp_handles.resize(count as usize, ptr::null_mut());
                        let _ = enum_temp(device, &mut count, temp_handles.as_mut_ptr());
                    }
                }

                let mut clock_handles = Vec::new();
                if let Some(enum_clock) = get_proc::<CtlEnumClockFn>(module, b"ctlEnumClockDomains\0") {
                    let mut count = 0u32;
                    if enum_clock(device, &mut count, ptr::null_mut()) == 0 && count > 0 {
                        clock_handles.resize(count as usize, ptr::null_mut());
                        let _ = enum_clock(device, &mut count, clock_handles.as_mut_ptr());
                    }
                }

                Some(Self {
                    module,
                    api,
                    temp_handles,
                    clock_handles,
                    close_fn,
                    temp_get: get_proc(module, b"ctlTemperatureGetState\0"),
                    clock_get: get_proc(module, b"ctlClockGetState\0"),
                })
            }
        }

        pub fn sample(&self) -> VendorReading {
            let mut reading = VendorReading::default();
            unsafe {
                if let Some(temp_get) = self.temp_get {
                    for &h in &self.temp_handles {
                        let mut t = 0.0f64;
                        if temp_get(h, &mut t) == 0 && (0.0..=150.0).contains(&t) {
                            reading.temp = Some(t.round() as u32);
                            break;
                        }
                    }
                }
                if let Some(clock_get) = self.clock_get {
                    for &h in &self.clock_handles {
                        let mut state = CtlClockState { size: mem::size_of::<CtlClockState>() as u32, ..Default::default() };
                        if clock_get(h, &mut state) == 0 && state.frequency > 0 && state.frequency <= 10_000 {
                            reading.mhz = Some(state.frequency as u32);
                            break;
                        }
                    }
                }
            }
            reading
        }
    }

    impl Drop for IntelIgcl {
        fn drop(&mut self) {
            unsafe {
                (self.close_fn)(self.api);
                let _ = FreeLibrary(self.module);
            }
        }
    }
}

#[cfg(windows)]
pub use imp::{AmdAdl, IntelIgcl};

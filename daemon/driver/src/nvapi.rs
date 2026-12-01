//! An NVIDIA GPU's core voltage, through its driver's NVAPI (NVML has none).
//!
//! The call is not in NVIDIA's public documentation, though monitoring
//! programs have long used it; a card or driver that doesn't answer it just
//! has no voltage. Nothing here can change a setting.

use std::ffi::c_void;

/// `nvapi_QueryInterface`: a function by its number.
type Query = unsafe extern "C" fn(u32) -> *mut c_void;

const INITIALIZE: u32 = 0x0150_E828;
const ENUM_PHYSICAL_GPUS: u32 = 0xE5AC_921F;
const GPU_GET_BUS_ID: u32 = 0x1BE0_B8E5;
const GPU_GET_VOLTAGE: u32 = 0x465F_9BCF;

const MAX_GPUS: usize = 64;

/// The answer to [`GPU_GET_VOLTAGE`].
#[repr(C)]
struct Voltage {
    version: u32,
    _flags: u32,
    _unknown: [u32; 8],
    microvolts: u32,
    _unknown2: [u32; 8],
}

/// A structure's size and its version, as NVAPI wants to be told.
const VOLTAGE_VERSION: u32 = size_of::<Voltage>() as u32 | 1 << 16;

type Initialize = unsafe extern "C" fn() -> i32;
type Enum = unsafe extern "C" fn(*mut *mut c_void, *mut u32) -> i32;
type BusId = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
type GetVoltage = unsafe extern "C" fn(*mut c_void, *mut Voltage) -> i32;

pub struct NvApi {
    voltage: GetVoltage,
    /// (PCI bus, handle)
    gpus: Vec<(u32, *mut c_void)>,
}

// SAFETY: NVAPI's functions and handles may be used from any thread.
unsafe impl Send for NvApi {}

impl NvApi {
    #[cfg(windows)]
    pub fn new() -> Option<Self> {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
            fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        }
        /// Only Windows' own folder, where the driver puts it.
        const SEARCH_SYSTEM32: u32 = 0x800;
        let dll: Vec<u16> = if cfg!(target_pointer_width = "64") { "nvapi64.dll\0" } else { "nvapi.dll\0" }.encode_utf16().collect();
        // SAFETY: NUL-terminated names; the export has `Query`'s signature.
        // (The library stays loaded: there is one, for as long as we run.)
        unsafe {
            let lib = LoadLibraryExW(dll.as_ptr(), std::ptr::null_mut(), SEARCH_SYSTEM32);
            if lib.is_null() {
                return None;
            }
            let query = GetProcAddress(lib, c"nvapi_QueryInterface".as_ptr().cast());
            if query.is_null() {
                return None;
            }
            Self::with(std::mem::transmute::<*mut c_void, Query>(query))
        }
    }

    #[cfg(not(windows))]
    pub fn new() -> Option<Self> {
        None
    }

    /// # Safety
    /// `query` is `nvapi_QueryInterface`, or answers as it does.
    unsafe fn with(query: Query) -> Option<Self> {
        // SAFETY: per the caller, each number's function has this signature;
        // buffers of NVAPI's sizes.
        unsafe {
            let find = |id: u32| {
                let p = query(id);
                (!p.is_null()).then_some(p)
            };
            let initialize: Initialize = std::mem::transmute(find(INITIALIZE)?);
            let enumerate: Enum = std::mem::transmute(find(ENUM_PHYSICAL_GPUS)?);
            let bus_id: BusId = std::mem::transmute(find(GPU_GET_BUS_ID)?);
            let voltage: GetVoltage = std::mem::transmute(find(GPU_GET_VOLTAGE)?);
            if initialize() != 0 {
                return None;
            }
            let mut handles = [std::ptr::null_mut(); MAX_GPUS];
            let mut n = 0;
            if enumerate(handles.as_mut_ptr(), &mut n) != 0 {
                return None;
            }
            let mut gpus = vec![];
            for &h in handles.iter().take(n as usize).filter(|h| !h.is_null()) {
                let mut bus = 0;
                if bus_id(h, &mut bus) == 0 {
                    gpus.push((bus, h));
                }
            }
            (!gpus.is_empty()).then_some(Self { voltage, gpus })
        }
    }

    /// The core voltage, V, of the GPU on this PCI bus.
    pub fn volt(&self, bus: u32) -> Option<f32> {
        let h = self.gpus.iter().find(|g| g.0 == bus)?.1;
        let mut v = Voltage { version: VOLTAGE_VERSION, _flags: 0, _unknown: [0; 8], microvolts: 0, _unknown2: [0; 8] };
        // SAFETY: NVAPI's own handle; a structure of the size its version says.
        (unsafe { (self.voltage)(h, &mut v) } == 0).then_some(v.microvolts as f32 / 1e6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" fn initialize() -> i32 {
        0
    }
    unsafe extern "C" fn enumerate(out: *mut *mut c_void, n: *mut u32) -> i32 {
        // SAFETY: called with room for 64.
        unsafe {
            *out = 0x100 as *mut c_void;
            *out.add(1) = 0x200 as *mut c_void;
            *n = 2;
        }
        0
    }
    unsafe extern "C" fn bus_id(h: *mut c_void, bus: *mut u32) -> i32 {
        // SAFETY: a valid out pointer.
        unsafe { *bus = h as u32 >> 8 };
        0
    }
    unsafe extern "C" fn voltage(h: *mut c_void, v: *mut Voltage) -> i32 {
        // SAFETY: a structure of the size its version says: 76 bytes.
        unsafe {
            if (*v).version != 0x1004C {
                return -9;
            }
            if h as u32 == 0x200 {
                return -104; // not supported
            }
            *(v as *mut u32).add(10) = 893_750;
        }
        0
    }
    unsafe extern "C" fn query(id: u32) -> *mut c_void {
        match id {
            INITIALIZE => initialize as *mut c_void,
            ENUM_PHYSICAL_GPUS => enumerate as *mut c_void,
            GPU_GET_BUS_ID => bus_id as *mut c_void,
            GPU_GET_VOLTAGE => voltage as *mut c_void,
            _ => std::ptr::null_mut(),
        }
    }
    unsafe extern "C" fn old(id: u32) -> *mut c_void {
        // SAFETY: as `query`.
        if id == GPU_GET_VOLTAGE { std::ptr::null_mut() } else { unsafe { query(id) } }
    }

    #[test]
    fn voltage_is_the_right_gpus() {
        // SAFETY: they answer as nvapi_QueryInterface does.
        let n = unsafe { NvApi::with(query) }.unwrap();
        assert_eq!(n.volt(1), Some(0.89375));
        assert_eq!((n.volt(2), n.volt(3)), (None, None), "one that won't say, and one there isn't");
        assert!(unsafe { NvApi::with(old) }.is_none());
        // and this machine's, whatever there is
        let _ = NvApi::new();
    }
}

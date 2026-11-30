//! Intel's registers through the PawnIO driver and its IntelMSR module. It
//! only ever reads (`ioctl_read_msr`), and only the registers sensors.rs
//! names: none comes from outside the service.

use std::ffi::{CStr, c_void};
use std::path::Path;

use crate::sensors::Msrs;
use crate::wide;

/// The module's file, beside the service.
pub const MODULE: &str = "IntelMSR.bin";

const E_ACCESSDENIED: u32 = 0x8007_0005;
/// Look for a DLL's own imports in its folder and System32 only.
const SEARCH_DLL_DIR_AND_SYSTEM32: u32 = 0x100 | 0x800;
const HKLM: isize = 0x8000_0002u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x2;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(key: isize, sub: *const u16, value: *const u16, flags: u32, ty: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
}

type Open = unsafe extern "system" fn(*mut isize) -> i32;
type Load = unsafe extern "system" fn(isize, *const u8, usize) -> i32;
type Execute = unsafe extern "system" fn(isize, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type Close = unsafe extern "system" fn(isize) -> i32;

/// A text value of HKEY_LOCAL_MACHINE (which only administrators write).
pub fn machine_value(sub: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes.
    let r = unsafe {
        let data = buf.as_mut_ptr() as *mut c_void;
        RegGetValueW(HKLM, wide(sub).as_ptr(), wide(value).as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), data, &mut len)
    };
    let text = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]);
    (r == 0 && !text.trim().is_empty()).then(|| text.trim().to_string())
}

/// Whether this is an Intel CPU.
pub fn intel() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        // (leaf 0 exists on every x86-64 CPU)
        let r = std::arch::x86_64::__cpuid(0);
        [r.ebx, r.edx, r.ecx].iter().flat_map(|x| x.to_le_bytes()).eq(*b"GenuineIntel")
    }
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// PawnIO's library, where its installer says it is.
pub fn library() -> Option<std::path::PathBuf> {
    let dir = machine_value(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO", "InstallLocation")?;
    Some(Path::new(&dir).join("PawnIOLib.dll")).filter(|p| p.is_absolute() && p.is_file())
}

pub struct PawnIo {
    lib: *mut c_void,
    handle: isize,
    execute: Execute,
    close: Close,
}

// SAFETY: the driver's handle may be used from any thread; the service
// uses it from one at a time (Sensors' lock).
unsafe impl Send for PawnIo {}

impl PawnIo {
    /// Open the driver with the module in `dir`.
    pub fn open(dir: &Path) -> Result<Self, String> {
        if !intel() {
            return Err("only Intel CPUs are supported so far".into());
        }
        let dll = library().ok_or("PawnIO is not installed (https://pawnio.eu)")?;
        let module = dir.join(MODULE);
        let blob = std::fs::read(&module).map_err(|e| format!("{}: {e}", module.display()))?;
        // SAFETY: an absolute, NUL-terminated path.
        let lib = unsafe { LoadLibraryExW(wide(&dll.to_string_lossy()).as_ptr(), std::ptr::null_mut(), SEARCH_DLL_DIR_AND_SYSTEM32) };
        if lib.is_null() {
            return Err(format!("can't load {}", dll.display()));
        }
        let fail = |e: String| {
            // SAFETY: loaded above, not used after this.
            unsafe { FreeLibrary(lib) };
            Err(e)
        };
        let sym = |n: &CStr| {
            // SAFETY: a loaded library and a NUL-terminated name.
            let p = unsafe { GetProcAddress(lib, n.as_ptr() as *const u8) };
            (!p.is_null()).then_some(p)
        };
        let (Some(open), Some(load), Some(execute), Some(close)) =
            (sym(c"pawnio_open"), sym(c"pawnio_load"), sym(c"pawnio_execute"), sym(c"pawnio_close"))
        else {
            return fail("PawnIOLib.dll lacks the pawnio_* functions".into());
        };
        // SAFETY: the exports' PawnIOLib.h signatures.
        let (open, load, execute, close) = unsafe {
            (
                std::mem::transmute::<*mut c_void, Open>(open),
                std::mem::transmute::<*mut c_void, Load>(load),
                std::mem::transmute::<*mut c_void, Execute>(execute),
                std::mem::transmute::<*mut c_void, Close>(close),
            )
        };
        let mut handle = 0isize;
        // SAFETY: a valid out pointer.
        match unsafe { open(&mut handle) } as u32 {
            E_ACCESSDENIED => return fail("PawnIO opens for administrators and the system only".into()),
            hr if hr >= 0x8000_0000 => return fail(format!("can't open PawnIO (0x{hr:08x})")),
            _ => {}
        }
        // (dropping `me` closes the handle and the library)
        let me = Self { lib, handle, execute, close };
        // SAFETY: our open handle; `blob` is `blob.len()` bytes.
        let hr = unsafe { load(handle, blob.as_ptr(), blob.len()) };
        if hr < 0 {
            return Err(format!("PawnIO refused {MODULE} (0x{:08x})", hr as u32));
        }
        Ok(me)
    }
}

impl Msrs for PawnIo {
    fn read(&self, msr: u32) -> Result<u64, String> {
        let (input, mut out, mut n) = (u64::from(msr), 0u64, 0usize);
        // SAFETY: our open handle with the module loaded; a NUL-terminated
        // name; one u64 in and one out.
        let hr = unsafe { (self.execute)(self.handle, c"ioctl_read_msr".as_ptr() as *const u8, &input, 1, &mut out, 1, &mut n) };
        match n {
            1 if hr >= 0 => Ok(out),
            _ => Err(format!("MSR 0x{msr:X}: 0x{:08x}", hr as u32)),
        }
    }
}

impl Drop for PawnIo {
    fn drop(&mut self) {
        // SAFETY: our handle and library, released once.
        unsafe {
            (self.close)(self.handle);
            FreeLibrary(self.lib);
        }
    }
}

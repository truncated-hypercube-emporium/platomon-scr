//! The PawnIO driver and two of its modules: IntelMSR, whose registers are
//! only ever read, and only those sensors.rs names; and LpcIO, used as
//! vcore.rs says. No register or port comes from outside the service.

use std::ffi::{CStr, c_void};
use std::path::Path;

use crate::sensors::Msrs;
use crate::vcore::{BUS_WAIT, Bus, Ports, Trouble};
use crate::wide;

/// The modules' files, beside the service: the second is only needed for
/// the core voltage.
pub const MODULE: &str = "IntelMSR.bin";
pub const LPC_MODULE: &str = "LpcIO.bin";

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
    fn CreateMutexW(sa: *const SecurityAttributes, own: i32, name: *const u16) -> isize;
    fn WaitForSingleObject(h: isize, ms: u32) -> u32;
    fn ReleaseMutex(h: isize) -> i32;
    fn CloseHandle(h: isize) -> i32;
    fn LocalFree(p: *mut c_void) -> *mut c_void;
}

#[repr(C)]
struct SecurityAttributes {
    len: u32,
    descriptor: *mut c_void,
    inherit: i32,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(s: *const u16, rev: u32, out: *mut *mut c_void, size: *mut u32) -> i32;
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

/// The motherboard's product name, as the firmware gives it.
pub fn board_name() -> Option<String> {
    machine_value(r"HARDWARE\DESCRIPTION\System\BIOS", "BaseBoardProduct")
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
    /// Open the driver with the module in `file`.
    pub fn open(file: &Path) -> Result<Self, String> {
        let dll = library().ok_or("PawnIO is not installed (https://pawnio.eu)")?;
        let blob = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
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
            return Err(format!("PawnIO refused {} (0x{:08x})", file.display(), hr as u32));
        }
        Ok(me)
    }
}

impl PawnIo {
    /// Call one of the module's functions.
    fn call<const N: usize>(&self, name: &CStr, input: &[u64]) -> Result<[u64; N], String> {
        let (mut out, mut n) = ([0u64; N], 0usize);
        // SAFETY: our open handle with the module loaded; a NUL-terminated
        // name; both buffers with their lengths.
        let hr = unsafe {
            (self.execute)(self.handle, name.as_ptr() as *const u8, input.as_ptr(), input.len(), out.as_mut_ptr(), N, &mut n)
        };
        if hr >= 0 && n == N { Ok(out) } else { Err(format!("{name:?}: 0x{:08x}", hr as u32)) }
    }
}

impl Msrs for PawnIo {
    fn read(&self, msr: u32) -> Result<u64, String> {
        self.call::<1>(c"ioctl_read_msr", &[msr.into()]).map(|v| v[0])
    }
}

impl Ports for PawnIo {
    fn inb(&self, port: u16) -> Result<u8, String> {
        self.call::<1>(c"ioctl_pio_inb", &[port.into()]).map(|v| v[0] as u8)
    }
    fn outb(&self, port: u16, value: u8) -> Result<(), String> {
        self.call::<0>(c"ioctl_pio_outb", &[port.into(), value.into()]).map(drop)
    }
    fn select_slot(&self, slot: u8) -> Result<(), String> {
        self.call::<0>(c"ioctl_select_slot", &[slot.into()]).map(drop)
    }
    fn find_ports(&self) -> Result<(), String> {
        self.call::<0>(c"ioctl_find_bars", &[]).map(drop)
    }
    fn config(&self, reg: u8) -> Result<u8, String> {
        self.call::<1>(c"ioctl_superio_inb", &[reg.into()]).map(|v| v[0] as u8)
    }
    fn set_config(&self, reg: u8, value: u8) -> Result<(), String> {
        self.call::<0>(c"ioctl_superio_outb", &[reg.into(), value.into()]).map(drop)
    }
}

/// The mutex monitoring programs share for the ISA bus's ports.
pub struct IsaBus(isize);

impl IsaBus {
    pub fn open() -> Result<Self, String> {
        // if we are first to make it: the others can use it as we do, but
        // only administrators and the system can change who may
        let sddl = wide("D:(A;;0x1f0001;;;SY)(A;;0x1f0001;;;BA)(A;;0x120001;;;WD)");
        let mut sa = SecurityAttributes { len: size_of::<SecurityAttributes>() as u32, descriptor: std::ptr::null_mut(), inherit: 0 };
        // SAFETY: NUL-terminated strings and valid out pointers; the
        // descriptor outlives its use and is freed once.
        let h = unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), 1, &mut sa.descriptor, std::ptr::null_mut()) == 0 {
                return Err(format!("the ISA bus mutex: {}", std::io::Error::last_os_error()));
            }
            let h = CreateMutexW(&sa, 0, wide(r"Global\Access_ISABUS.HTP.Method").as_ptr());
            let e = std::io::Error::last_os_error();
            LocalFree(sa.descriptor);
            if h == 0 {
                return Err(format!("the ISA bus mutex: {e}"));
            }
            h
        };
        Ok(Self(h))
    }
}

impl Bus for IsaBus {
    fn hold(&self, f: &mut dyn FnMut() -> Result<(), Trouble>) -> Result<(), Trouble> {
        // SAFETY: our handle. (0: taken; 0x80: from a program that died)
        if !matches!(unsafe { WaitForSingleObject(self.0, BUS_WAIT.as_millis() as u32) }, 0 | 0x80) {
            return Err(Trouble::Busy);
        }
        // (given back even if `f` panics)
        struct Release(isize);
        impl Drop for Release {
            fn drop(&mut self) {
                // SAFETY: taken above, on this thread.
                unsafe { ReleaseMutex(self.0) };
            }
        }
        let _release = Release(self.0);
        f()
    }
}

impl Drop for IsaBus {
    fn drop(&mut self) {
        // SAFETY: our handle, closed once.
        unsafe { CloseHandle(self.0) };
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

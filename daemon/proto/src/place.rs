//! Where platomon's programs are installed. Read from the registry (which
//! only administrators write), never from the environment (which whoever
//! starts a program could change).

use std::ffi::c_void;
use std::path::PathBuf;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(key: isize, sub: *const u16, value: *const u16, flags: u32, ty: *mut u32, data: *mut c_void, len: *mut u32) -> i32;
}

const HKLM: isize = 0x8000_0002u32 as i32 as isize;
const RRF_RT_REG_SZ: u32 = 0x2;

/// The folder in Program Files that platomon is installed in.
pub const FOLDER: &str = "platomon";
/// Its subfolder for the metrics daemon and the sensor service.
pub const SENSORS: &str = "sensors";

/// Program Files.
pub fn program_files() -> Option<PathBuf> {
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let mut buf = [0u16; 1024];
    let mut len = size_of_val(&buf) as u32;
    // SAFETY: NUL-terminated names; `buf` holds `len` bytes.
    let r = unsafe {
        let (sub, value) = (wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion"), wide("ProgramFilesDir"));
        RegGetValueW(HKLM, sub.as_ptr(), value.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr() as *mut c_void, &mut len)
    };
    let text = String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1).min(buf.len())]);
    Some(PathBuf::from(text.trim())).filter(|p| r == 0 && p.is_absolute())
}

/// `Program Files\platomon`.
pub fn home() -> Option<PathBuf> {
    program_files().map(|p| p.join(FOLDER))
}

/// `Program Files\platomon\sensors`: the metrics daemon and the sensor
/// service.
pub fn sensors() -> Option<PathBuf> {
    home().map(|p| p.join(SENSORS))
}

#[cfg(test)]
mod tests {
    #[test]
    fn sensors_are_in_platomons_folder() {
        let pf = super::program_files().expect("Program Files");
        assert!(pf.is_dir());
        assert_eq!(super::sensors().unwrap(), pf.join("platomon").join("sensors"));
    }
}

//! Screensaver configuration, following the Win32 screen saver model:
//!
//! * the configuration dialog is run by a dialog procedure named
//!   [`ScreenSaverConfigureDialog`], which `platomon.scr /c` (Screen Saver
//!   Settings › Settings…) and `platomon-config.exe` both invoke;
//! * settings live in the `[screensaver]` table of the file platomon's parts
//!   share, `%APPDATA%\platomon\config.toml` ([`crate::settings`]). Until it
//!   has one, those of `screensaver.ini` beside it apply (the private
//!   initialisation file used before); that file is read, never written.
//!
//! Beside it, `config-log.ini` keeps the configuration log (one entry per
//! OK, see [`crate::scrlog`]) and `configuration.log` the pinned entries and the
//! user's own defaults. A second dialog, *Tuning*, sets numeric values with
//! sliders.
//!
//! The dialogs are built from in-memory templates, so no resource compiler
//! is needed.

#![allow(non_snake_case, clippy::upper_case_acronyms)]

use crate::audio::{SoundChannel, SoundDevice, SoundSource};
use crate::drive::INPUTS;
use crate::metrics::{MetricKind, MetricSpec};
use std::cell::RefCell;
use std::path::PathBuf;

use crate::screensaver::{
    self, Binding, Choice, Drive, INI_SECTION, Input, Panel, SHIFT_FRAMES_MAX, ScrSettings, TUNABLES, Tunable, help, short_label,
};
use crate::scene::ground::Pattern;
use crate::scene::sdf::SolidKind;
use crate::scrlog::{self, LogEntry, Prefs};
use crate::settings;

type HWND = isize;

#[link(name = "user32")]
unsafe extern "system" {
    fn DialogBoxIndirectParamW(
        instance: isize,
        template: *const u16,
        parent: HWND,
        proc_: Option<unsafe extern "system" fn(HWND, u32, usize, isize) -> isize>,
        param: isize,
    ) -> isize;
    fn EndDialog(h: HWND, result: isize) -> i32;
    fn SendDlgItemMessageW(h: HWND, id: i32, msg: u32, w: usize, l: isize) -> isize;
    fn CheckDlgButton(h: HWND, id: i32, check: u32) -> i32;
    fn IsDlgButtonChecked(h: HWND, id: i32) -> u32;
    fn SetDlgItemInt(h: HWND, id: i32, value: u32, signed: i32) -> i32;
    fn GetDlgItemInt(h: HWND, id: i32, ok: *mut i32, signed: i32) -> u32;
    fn SetDlgItemTextW(h: HWND, id: i32, text: *const u16) -> i32;
    fn GetDlgItemTextW(h: HWND, id: i32, text: *mut u16, max: i32) -> u32;
    fn GetDlgItem(h: HWND, id: i32) -> HWND;
    fn GetDlgCtrlID(h: HWND) -> i32;
    fn EnableWindow(h: HWND, enable: i32) -> i32;
    fn ShowWindow(h: HWND, cmd: i32) -> i32;
    fn SendMessageW(h: HWND, msg: u32, w: usize, l: isize) -> isize;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        menu: isize,
        instance: isize,
        param: *const std::ffi::c_void,
    ) -> HWND;
    fn MessageBoxW(h: HWND, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn MoveWindow(h: HWND, x: i32, y: i32, w: i32, h_: i32, repaint: i32) -> i32;
    fn GetWindowRect(h: HWND, r: *mut Rect) -> i32;
    fn MapWindowPoints(from: HWND, to: HWND, pts: *mut Rect, n: u32) -> i32;
    fn MapDialogRect(h: HWND, r: *mut Rect) -> i32;
    fn SetTimer(h: HWND, id: usize, ms: u32, f: isize) -> usize;
    fn KillTimer(h: HWND, id: usize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn GetPrivateProfileStringW(
        section: *const u16,
        key: *const u16,
        default: *const u16,
        out: *mut u16,
        size: u32,
        file: *const u16,
    ) -> u32;
    fn GetLocalTime(t: *mut SystemTime);
}

/// TOOLINFOW up to `lParam` (TTTOOLINFOW_V2_SIZE: accepted by every
/// comctl32 version).
#[repr(C)]
struct ToolInfo {
    size: u32,
    flags: u32,
    hwnd: HWND,
    id: usize,
    rect: [i32; 4],
    instance: isize,
    text: *mut u16,
    lparam: isize,
}

#[repr(C)]
#[derive(Default)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

#[repr(C)]
struct InitCommonControls {
    size: u32,
    icc: u32,
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn InitCommonControlsEx(p: *const InitCommonControls) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    millis: u16,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// ------------------------------------------------------------------ files

/// `%APPDATA%\platomon\screensaver.ini`: the settings from before
/// `config.toml` had them.
pub fn ini_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("platomon").join("screensaver.ini")
}

/// `config-log.ini` beside the settings file.
pub fn log_path() -> PathBuf {
    ini_path().with_file_name("config-log.ini")
}

/// `configuration.log` beside the settings file.
pub fn prefs_path() -> PathBuf {
    ini_path().with_file_name("configuration.log")
}

fn read_text(p: &std::path::Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

fn write_text(p: &std::path::Path, text: &str) -> Result<(), String> {
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(p, text).map_err(|e| format!("cannot write {}: {e}", p.display()))
}

pub fn load_prefs() -> Prefs {
    let path = prefs_path();
    // Read an older `preference.ini` until the first save writes the new name.
    let text = if path.exists() { read_text(&path) } else { read_text(&path.with_file_name("preference.ini")) };
    scrlog::parse_prefs(&text)
}

/// The log, with the preferences' pinned entries merged in.
pub fn load_log(prefs: &Prefs) -> Vec<LogEntry> {
    let mut log = scrlog::parse_log(&read_text(&log_path()));
    scrlog::merge_pinned(&mut log, prefs);
    log
}

fn settings_from(pairs: &[(String, String)]) -> ScrSettings {
    ScrSettings::from_lookup(|k| pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone()))
}

fn pairs_of(s: &ScrSettings) -> Vec<(String, String)> {
    s.to_pairs().into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// The user's own defaults (*Set as default*), else the built-in ones.
pub fn defaults(prefs: &Prefs) -> ScrSettings {
    prefs.default.as_deref().map_or_else(ScrSettings::default, settings_from)
}

/// The saved settings (defaults for anything missing or invalid; with none
/// saved yet, the user's own defaults).
pub fn load() -> ScrSettings {
    stored().0
}

/// The saved settings, and why the settings file could not be read (then
/// the ones from before it apply).
fn stored() -> (ScrSettings, Option<String>) {
    let Some(p) = settings::path() else { return (from_ini(), None) };
    match settings::read(&p).and_then(|t| settings::screensaver(&t)) {
        Ok(Some(pairs)) => (settings_from(&pairs), None),
        Ok(None) => (from_ini(), None),
        Err(e) => (from_ini(), Some(format!("{}: {}", p.display(), e.lines().next().unwrap_or("")))),
    }
}

/// The settings in `screensaver.ini`, if there is one.
fn from_ini() -> ScrSettings {
    let path = ini_path();
    if !path.exists() {
        return defaults(&load_prefs());
    }
    let file = wide(&path.to_string_lossy());
    let section = wide(INI_SECTION);
    let empty = wide("");
    ScrSettings::from_lookup(|key| {
        let mut buf = [0u16; 2048];
        // SAFETY: NUL-terminated inputs; output buffer and its length match.
        let n = unsafe {
            GetPrivateProfileStringW(
                section.as_ptr(),
                wide(key).as_ptr(),
                empty.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                file.as_ptr(),
            )
        } as usize;
        (n > 0).then(|| String::from_utf16_lossy(&buf[..n.min(buf.len())]))
    })
}

/// Save every setting (and nothing else) to the settings file.
pub fn save(s: &ScrSettings) -> Result<(), String> {
    let p = settings::path().ok_or("no settings folder")?;
    let text = settings::read(&p)?;
    let new = settings::with_screensaver(&text, &s.to_pairs(), screensaver::is_flag)
        .map_err(|e| format!("Nothing was saved: {} can't be changed.\n\n{e}", p.display()))?;
    settings::write(&p, &new)
}
fn now_text() -> (u64, String) {
    let mut t = SystemTime::default();
    // SAFETY: valid out pointer.
    unsafe { GetLocalTime(&mut t) };
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let text = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second);
    (id, text)
}

/// The utility's own command line: program name and arguments.
fn launch_args() -> String {
    let mut out: Vec<String> = Vec::new();
    for (i, a) in std::env::args().enumerate() {
        let a = if i == 0 {
            std::path::Path::new(&a).file_name().map_or(a.clone(), |n| n.to_string_lossy().into_owned())
        } else {
            a
        };
        out.push(if a.contains(' ') { format!("\"{a}\"") } else { a });
    }
    out.join(" ")
}

// ------------------------------------------------------------------ dialog template

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_BORDER: u32 = 0x0080_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_GROUP: u32 = 0x0002_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const DS_SETFONT: u32 = 0x40;
const DS_MODALFRAME: u32 = 0x80;
const DS_CENTER: u32 = 0x800;
const BS_PUSHBUTTON: u32 = 0;
const BS_DEFPUSHBUTTON: u32 = 1;
const BS_AUTOCHECKBOX: u32 = 3;
const BS_GROUPBOX: u32 = 7;
const BS_LEFT: u32 = 0x100;
const BS_FLAT: u32 = 0x8000;
const CBS_DROPDOWNLIST: u32 = 3;
const ES_MULTILINE: u32 = 0x4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_AUTOHSCROLL: u32 = 0x80;
/// Enter starts a new line in the (editable) details box instead of pressing OK.
const ES_WANTRETURN: u32 = 0x1000;
const ES_NUMBER: u32 = 0x2000;
const SS_RIGHT: u32 = 0x2;
/// Statics report mouse input, so labels show tooltips too.
const SS_NOTIFY: u32 = 0x100;
const TBS_AUTOTICKS: u32 = 0x1;
const TBS_NOTICKS: u32 = 0x10;
const BUTTON: u16 = 0x0080;
const EDIT: u16 = 0x0081;
const STATIC: u16 = 0x0082;
const COMBOBOX: u16 = 0x0085;
const TRACKBAR: &str = "msctls_trackbar32";

const IDOK: i32 = 1;
const IDCANCEL: i32 = 2;
/// Choice `i`'s control (drop-down, slider or check box).
const ID_COMBO: i32 = 1000;
/// Slider `i`'s value text.
const ID_VALUE: i32 = 1300;
/// Choice `i`'s label.
const ID_LABEL: i32 = 1400;
const ID_RADIUS: i32 = 1099;
const ID_RADIUS_VALUE: i32 = 1399;
const ID_RANDOM: i32 = 1110;
const ID_SHIFT: i32 = 1100;
const ID_SHIFT_MIN: i32 = 1101;
const ID_SHIFT_MAX: i32 = 1102;
/// The small button after Randomize: roll a random look into the dialog.
const ID_REROLL: i32 = 1207;
const ID_LAYOUT: i32 = 1208;
const ID_RENDERING: i32 = 1209;
const ID_TUNING: i32 = 1202;
const ID_STATUS: i32 = 1203;
/// Log row `k`: its pin (`+`) button and its title button.
const ID_PIN: i32 = 1500;
const ID_ROW: i32 = 1600;
/// Log row `k`'s `x` button: take the entry off the list (kept in the files).
const ID_HIDE: i32 = 1800;
const HIDE_TEXT: &str = "x";
const ID_DETAILS: i32 = 1700;
const ID_LOAD: i32 = 1701;
const ID_EMPTY: i32 = 1702;
/// Save the details box's settings as a new log entry.
const ID_SAVE_CONF: i32 = 1703;
const ID_APPLY: i32 = 1204;
const ID_PREVIEW: i32 = 1205;
const ID_FULLSCREEN: i32 = 1206;
/// Timer that notices a preview closing.
const PREVIEW_TIMER: usize = 1;
/// Tuning dialog: row `k`'s slider, value text and reset button.
const ID_TUNE: i32 = 2000;
const ID_TUNE_VALUE: i32 = 2100;
const ID_TUNE_RESET: i32 = 2200;
const ID_TUNE_RESET_ALL: i32 = 2300;
const ID_TUNE_LABEL: i32 = 2400;
/// Secondary dialogs: choice `k`'s control and label.
const ID_PANEL_CHOICE: i32 = 2500;
const ID_PANEL_LABEL: i32 = 2550;
/// A secondary dialog's slider choice `k`: its value text.
const ID_PANEL_VALUE: i32 = 2600;
// Rendering dialog: the custom character ramp row
const ID_RAMP_LABEL: i32 = 2700;
const ID_RAMP_SUMMARY: i32 = 2701;
const ID_RAMP_BUTTON: i32 = 2702;
// the Character ramp dialog
const ID_RAMP_ON: i32 = 2710;
const ID_RAMP_EDIT: i32 = 2711;
const ID_RAMP_INFO: i32 = 2712;
const ID_RAMP_PRESET: i32 = 2713; // ..2715: the 8, 16 and 32-level ramps
/// The ramps the Character ramp dialog can start from: (button, ramp).
const RAMP_PRESETS: [(&str, &str); 3] =
    [("&8 levels", crate::ascii::RAMP_8), ("1&6 levels", crate::ascii::DEFAULT_RAMP), ("&32 levels", crate::ascii::RAMP_32)];
/// The Metrics button and dialog: row `k`'s check box and shape, input
/// `k * 4 + d`'s drop-down and delta box, the delta period, Defaults.
const ID_METRICS: i32 = 1210;
/// The Inputs button, and the Dynamic lights button (in the Performance &
/// Features group).
const ID_INPUTS: i32 = 1213;
const ID_LIGHTS: i32 = 1214;
/// The Inputs dialog's sound source: its label and drop-down.
const ID_SOUND_LABEL: i32 = 2720;
const ID_SOUND_SOURCE: i32 = 2721;
/// The Background options button (in the Appearance group).
const ID_BG_OPTIONS: i32 = 1211;
/// The Custom colour button and its dialog's controls.
const ID_CUSTOM_COLOR: i32 = 1212;
/// The Halo options button (in the Appearance group, between those two).
const ID_HALO: i32 = 1215;
const ID_CC_COUNT: i32 = 3000;
const ID_CC_SWATCH: i32 = 3010;
const ID_CC_HEX: i32 = 3020;
const ID_CC_PICK: i32 = 3030;
const ID_CC_GEN: i32 = 3040;
const ID_CC_PRESET: i32 = 3050;
const ID_CC_LOAD: i32 = 3051;
const ID_CC_USE_SOLIDS: i32 = 3052;
const ID_CC_USE_BG: i32 = 3053;
const ID_CC_NOTE: i32 = 3054;
const ID_CC_STRIP: i32 = 3100;
const ID_MET_ON: i32 = 2800;
const ID_MET_SHAPE: i32 = 2820;
/// Row `k`'s input `d` and its Δ box (`k * INS + d`: room for 12 × 8).
const ID_MET_IN: i32 = 3600;
const ID_MET_DELTA: i32 = 3700;
const ID_MET_PERIOD: i32 = 2960;
const ID_MET_DEFAULTS: i32 = 2961;
const ID_MET_SPLIT: i32 = 2962;
/// Row `k`'s curvature slider (0..=20 for -10..=10) and its value.
const ID_MET_CURVE: i32 = 3300;
const ID_MET_CURVE_VAL: i32 = 3320;
/// Row `k`'s ± box: its curvature input sweeps both ways.
const ID_MET_CURVE_BOTH: i32 = 3340;
/// Row `k`'s truncation slider (0..=100 for 0..=1) and its value.
const ID_MET_TRUNC: i32 = 3360;
const ID_MET_TRUNC_VAL: i32 = 3380;
/// Row `k`'s ± box: its truncation input is inverted.
const ID_MET_TRUNC_INV: i32 = 3400;
/// Row `k`'s explode box: the solid explodes over the top of its size range.
const ID_MET_EXPLODE: i32 = 3420;
/// Inputs per row of the Metrics dialog (ids `ID_MET_IN + k * INS + d`).
const INS: i32 = INPUTS as i32;
const CBN_SELCHANGE: usize = 1;
const CBN_SETFOCUS: usize = 3;
const CBN_DROPDOWN: usize = 7;
const CB_SETDROPPEDWIDTH: u32 = 0x0160;
const CB_GETCOUNT: u32 = 0x0146;
const CB_RESETCONTENT: u32 = 0x014B;
const CB_GETITEMDATA: u32 = 0x0150;
const CB_SETITEMDATA: u32 = 0x0151;
const WM_SETREDRAW: u32 = 0x000B;
const SS_ENDELLIPSIS: u32 = 0x4000;
const EM_SETLIMITTEXT: u32 = 0x00C5;
const EN_CHANGE: usize = 0x0300;
const ID_STATIC: u16 = 0xFFFF;

/// Log rows shown at most (pinned and unpinned, newest first).
const LOG_ROWS_MAX: usize = 20;

const WM_DESTROY: u32 = 0x0002;
const WM_GETTEXTLENGTH: u32 = 0x000E;
const WM_TIMER: u32 = 0x0113;
const WM_INITDIALOG: u32 = 0x0110;
const WM_COMMAND: u32 = 0x0111;
const WM_HSCROLL: u32 = 0x0114;
const WM_USER: u32 = 0x0400;
const TBM_GETPOS: u32 = WM_USER;
const TBM_SETPAGESIZE: u32 = WM_USER + 21;
const TBM_SETPOS: u32 = WM_USER + 5;
const TBM_SETRANGE: u32 = WM_USER + 6;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;
const BN_CLICKED: usize = 0;
const SW_HIDE: i32 = 0;
const SW_SHOW: i32 = 5;
const MB_ICONWARNING: u32 = 0x30;
const ICC_BAR_CLASSES: u32 = 0x4;
const ICC_TAB_CLASSES: u32 = 0x8;
const WS_EX_TOPMOST: u32 = 0x8;
const TTS_ALWAYSTIP: u32 = 0x1;
const TTS_NOPREFIX: u32 = 0x2;
const TTF_IDISHWND: u32 = 0x1;
const TTF_SUBCLASS: u32 = 0x10;
const TTM_SETDELAYTIME: u32 = WM_USER + 3;
const TTM_SETMAXTIPWIDTH: u32 = WM_USER + 24;
const TTM_ADDTOOLW: u32 = WM_USER + 50;
const TTDT_RESHOW: usize = 1;
const TTDT_AUTOPOP: usize = 2;
const TTDT_INITIAL: usize = 3;
/// Hover time before a tooltip shows, ms.
pub const TIP_DELAY_MS: isize = 2000;

/// Tooltips on dialog `h`'s controls: `(control id, text)`; empty texts
/// and missing controls are skipped. A tip shows after the pointer rests
/// on a control for [`TIP_DELAY_MS`].
unsafe fn add_tips(h: HWND, tips: &[(i32, String)]) {
    // SAFETY: creates a tooltip window owned by our dialog (destroyed with
    // it); TOOLINFOW is filled per the documented V2 layout and its text is
    // copied by the control.
    unsafe {
        let tt = CreateWindowExW(
            WS_EX_TOPMOST,
            wide("tooltips_class32").as_ptr(),
            std::ptr::null(),
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            i32::MIN,
            i32::MIN,
            i32::MIN,
            i32::MIN,
            h,
            0,
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        );
        if tt == 0 {
            return;
        }
        SendMessageW(tt, TTM_SETMAXTIPWIDTH, 0, 360);
        SendMessageW(tt, TTM_SETDELAYTIME, TTDT_INITIAL, TIP_DELAY_MS);
        SendMessageW(tt, TTM_SETDELAYTIME, TTDT_RESHOW, TIP_DELAY_MS);
        SendMessageW(tt, TTM_SETDELAYTIME, TTDT_AUTOPOP, 30_000);
        for (id, text) in tips {
            let ctl = GetDlgItem(h, *id);
            if ctl == 0 || text.is_empty() {
                continue;
            }
            let mut w = wide(text);
            let ti = ToolInfo {
                size: std::mem::size_of::<ToolInfo>() as u32,
                flags: TTF_IDISHWND | TTF_SUBCLASS,
                hwnd: h,
                id: ctl as usize,
                rect: [0; 4],
                instance: 0,
                text: w.as_mut_ptr(),
                lparam: 0,
            };
            SendMessageW(tt, TTM_ADDTOOLW, 0, &ti as *const ToolInfo as isize);
        }
    }
}

/// Tooltip texts for the main dialog.
fn main_tips() -> Vec<(i32, String)> {
    let mut v: Vec<(i32, String)> = vec![(ID_RANDOM, help("random").into()), (ID_REROLL, help("reroll").into())];
    for (i, c) in general_choices().iter().enumerate() {
        v.push((ID_COMBO + i as i32, help(c.key).into()));
        v.push((ID_LABEL + i as i32, help(c.key).into()));
        v.push((ID_VALUE + i as i32, help(c.key).into()));
    }
    for (id, key) in [(ID_SHIFT, "shift"), (ID_SHIFT_MIN, "shift_min_frames"), (ID_SHIFT_MAX, "shift_max_frames"), (ID_RADIUS, "shift_radius"), (ID_RADIUS_VALUE, "shift_radius")] {
        v.push((id, help(key).into()));
    }
    let buttons: [(i32, &str); 13] = [
        (
            ID_SAVE_CONF,
            "Save the settings in the box above (as you may have edited them) to the log as a new entry. The dialog's own settings are not changed.",
        ),
        (
            ID_PREVIEW,
            "Show these settings in a window at half the screen's size (half the render resolution); edits show live. Click inside it to close it. \
             Reads Restart when an edit (CPU budget, rendering resolution, frame-rate cap) needs a new preview.",
        ),
        (ID_FULLSCREEN, "Preview full screen at full resolution instead; the mouse is ignored, press any key to close it."),
        (ID_APPLY, "Save the settings and log them without closing the dialog."),
        (ID_TUNING, "Sliders for numeric values (orbit period, floor tile size, spin speeds...) that apply every run."),
        (ID_LIGHTS, help("lights")),
        (ID_INPUTS, help("inputs")),
        (ID_LAYOUT, "Layout settings that apply every run: the order the solids take their places in (by complexity, either way, or random), their spacing, and the Orbit layout's centre solid, velocity, inclination, eccentricity and variation."),
        (ID_RENDERING, "Rendering settings: samples per cell, light bounces, march steps, render distance and adaptive quality."),
        (ID_LOAD, "Put the settings in the box above (the picked log entry's, as you may have edited them) into the dialog. Nothing is saved until OK."),
        (ID_DETAILS, "The picked log entry: its time, the arguments the dialog was launched with, and its settings. Edit the key=value lines, then Load config to use them."),
        (IDOK, "Save the settings, log them (unless the same settings are already logged) and close."),
        (IDCANCEL, "Close without saving."),
    ];
    v.extend(buttons.iter().map(|&(id, t)| (id, t.to_string())));
    v.push((ID_METRICS, help("metrics").to_string()));
    v.push((ID_BG_OPTIONS, help("bg_options").to_string()));
    v.push((ID_CUSTOM_COLOR, help("custom_color").to_string()));
    v.push((ID_HALO, help("halo_options").to_string()));
    for k in 0..LOG_ROWS_MAX as i32 {
        v.push((ID_ROW + k, "A logged configuration: click to show its settings and launch arguments below.".into()));
        v.push((
            ID_PIN + k,
            "+ keeps this entry: it is saved to configuration.log and never dropped from the log. \u{2212} lets it go again.".into(),
        ));
        v.push((
            ID_HIDE + k,
            "x takes this entry off the list. It is not deleted: previously saved log entries persist in the \
             configuration log (and kept ones in configuration.log); saving the same settings again brings it back."
                .into(),
        ));
    }
    v
}

fn panel_tips(p: Panel) -> Vec<(i32, String)> {
    let mut v = Vec::new();
    for (k, c) in shown_choices(p).iter().enumerate() {
        v.push((ID_PANEL_CHOICE + k as i32, help(c.key).to_string()));
        v.push((ID_PANEL_LABEL + k as i32, help(c.key).to_string()));
    }
    for (k, t) in shown_tunables(p).iter().enumerate() {
        v.push((ID_TUNE + k as i32, t.help.to_string()));
        v.push((ID_TUNE_LABEL + k as i32, t.help.to_string()));
        v.push((ID_TUNE_VALUE + k as i32, t.help.to_string()));
        v.push((ID_TUNE_RESET + k as i32, "Back to auto: the random look's or the default value.".to_string()));
    }
    v.push((ID_TUNE_RESET_ALL, "Set everything in this dialog back to auto or its default.".to_string()));
    if p == Panel::Rendering {
        for id in [ID_RAMP_LABEL, ID_RAMP_SUMMARY, ID_RAMP_BUTTON] {
            v.push((id, help("custom_ramp").to_string()));
        }
    }
    if p == Panel::Inputs {
        for id in [ID_SOUND_LABEL, ID_SOUND_SOURCE] {
            v.push((id, help("sound_source").to_string()));
        }
    }
    v.push((IDOK, "Keep these values (saved with OK in the main dialog).".to_string()));
    v.push((IDCANCEL, "Discard changes to these values.".to_string()));
    v
}

enum Class<'a> {
    Atom(u16),
    Name(&'a str),
}

/// In-memory DLGTEMPLATE builder (all coordinates in dialog units).
struct Template {
    w: Vec<u16>,
    count_at: usize,
}

impl Template {
    fn new(title: &str, cx: i16, cy: i16) -> Self {
        let mut t = Self { w: Vec::new(), count_at: 0 };
        t.u32(WS_POPUP | WS_CAPTION | WS_SYSMENU | DS_MODALFRAME | DS_SETFONT | DS_CENTER);
        t.u32(0); // extended style
        t.count_at = t.w.len();
        t.w.push(0); // item count, patched as items are added
        for v in [0, 0, cx, cy] {
            t.w.push(v as u16);
        }
        t.w.push(0); // no menu
        t.w.push(0); // default class
        t.text(title);
        t.w.push(9); // point size
        t.text("Segoe UI");
        t
    }

    fn u32(&mut self, v: u32) {
        self.w.push(v as u16);
        self.w.push((v >> 16) as u16);
    }

    fn text(&mut self, s: &str) {
        self.w.extend(s.encode_utf16());
        self.w.push(0);
    }

    fn count(&self) -> usize {
        self.w[self.count_at] as usize
    }

    fn control(&mut self, style: u32, (x, y, cx, cy): (i16, i16, i16, i16), id: u16, class: Class<'_>, text: &str) {
        if self.w.len() % 2 == 1 {
            self.w.push(0); // DWORD alignment
        }
        self.u32(style | WS_CHILD | WS_VISIBLE);
        self.u32(0);
        for v in [x, y, cx, cy] {
            self.w.push(v as u16);
        }
        self.w.push(id);
        match class {
            Class::Atom(a) => {
                self.w.push(0xFFFF);
                self.w.push(a);
            }
            Class::Name(n) => self.text(n),
        }
        self.text(text);
        self.w.push(0); // no creation data
        self.w[self.count_at] += 1;
    }

    fn item(&mut self, style: u32, rect: (i16, i16, i16, i16), id: u16, class: u16, text: &str) {
        self.control(style, rect, id, Class::Atom(class), text);
    }

    fn slider(&mut self, style: u32, rect: (i16, i16, i16, i16), id: i32) {
        self.control(style | WS_TABSTOP, rect, id as u16, Class::Name(TRACKBAR), "");
    }

    /// The template in a DWORD-aligned buffer.
    fn finish(self) -> Vec<u32> {
        let mut out = vec![0u32; self.w.len().div_ceil(2)];
        for (i, v) in self.w.iter().enumerate() {
            out[i / 2] |= (*v as u32) << ((i % 2) * 16);
        }
        out
    }
}

/// How a setting is shown: on/off settings as check boxes, three or more
/// numeric steps as a slider, anything else as a drop-down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Toggle,
    Slider,
    Combo,
}

fn kind(c: &Choice) -> Kind {
    // named levels read better in a drop-down than beside a slider
    if c.key == "density" {
        return Kind::Combo;
    }
    let vals: Vec<&str> = c.options.iter().map(|(v, _)| v.as_str()).collect();
    if vals.len() == 2 && vals.contains(&"on") && vals.contains(&"off") {
        Kind::Toggle
    } else if vals.len() >= 3 && vals.iter().all(|v| v.parse::<f32>().is_ok()) {
        Kind::Slider
    } else {
        Kind::Combo
    }
}

/// Settings shown in the two main groups (the burn-in range has its own;
/// a secondary dialog's settings are in that dialog).
fn general_choices() -> Vec<Choice> {
    screensaver::choices().into_iter().filter(|c| c.key != "shift_radius" && c.panel.is_none()).collect()
}

/// The drop-downs and check boxes of secondary dialog `p`.
fn panel_choices(p: Panel) -> Vec<Choice> {
    screensaver::choices().into_iter().filter(|c| c.panel == Some(p)).collect()
}

/// The sliders of secondary dialog `p`.
fn panel_tunables(p: Panel) -> Vec<&'static Tunable> {
    TUNABLES.iter().filter(|t| t.panel == p).collect()
}

/// The floor pattern Background options is showing settings for (`None`:
/// a random look, so every pattern's).
fn shown_pattern() -> Option<Pattern> {
    UI.with(|u| u.borrow().modes.pattern)
}

/// Whether dialog `p` shows setting `key`: only those that do something with
/// the main dialog's modes (Background options the floor pattern's, Layout
/// the layout's, Tuning the camera's and the layout's...).
fn panel_shows(p: Panel, key: &str) -> bool {
    let m = UI.with(|u| u.borrow().modes);
    if p == Panel::Background { screensaver::bg_applies(key, m.pattern) } else { screensaver::applies(key, &m) }
}

/// The drop-downs and check boxes dialog `p` shows (see [`shown`]).
fn shown_choices(p: Panel) -> Vec<Choice> {
    panel_choices(p).into_iter().filter(|c| panel_shows(p, c.key)).collect()
}

/// The sliders dialog `p` shows (see [`shown`]).
fn shown_tunables(p: Panel) -> Vec<&'static Tunable> {
    panel_tunables(p).into_iter().filter(|t| panel_shows(p, t.key)).collect()
}

fn panel_title(p: Panel) -> &'static str {
    match p {
        Panel::Tuning => "Tuning",
        Panel::Layout => "Layout",
        Panel::Rendering => "Rendering",
        Panel::Background => "Background options",
        Panel::Lights => "Dynamic lights",
        Panel::Inputs => "Inputs",
        Panel::Halo => "Halo options",
    }
}

/// The main dialog's button for `p`, and its text with nothing set.
fn panel_button(p: Panel) -> (i32, &'static str) {
    match p {
        Panel::Tuning => (ID_TUNING, "&Tuning..."),
        Panel::Layout => (ID_LAYOUT, "&Layout..."),
        Panel::Rendering => (ID_RENDERING, "&Rendering..."),
        Panel::Background => (ID_BG_OPTIONS, "&Background options..."),
        Panel::Lights => (ID_LIGHTS, "&Dynamic lights..."),
        Panel::Inputs => (ID_INPUTS, "&Inputs..."),
        Panel::Halo => (ID_HALO, "&Halo options..."),
    }
}

const PANELS: [Panel; 7] = [Panel::Tuning, Panel::Layout, Panel::Rendering, Panel::Background, Panel::Lights, Panel::Inputs, Panel::Halo];

/// Every secondary dialog's choice keys (kept in [`Ui::panel_values`]).
fn panel_keys() -> Vec<&'static str> {
    let mut keys: Vec<&'static str> = screensaver::choices().into_iter().filter(|c| c.panel.is_some()).map(|c| c.key).collect();
    // the Rendering dialog's custom character ramp (its own small dialog)
    keys.extend(RAMP_KEYS);
    // the Metrics dialog's solids and delta period
    keys.extend(screensaver::SOLID_KEYS);
    keys.push(screensaver::DELTA_PERIOD_KEY);
    keys.push(screensaver::SPLIT_CPU_KEY);
    // the Inputs dialog's sound source
    keys.push(screensaver::SOUND_SOURCE_KEY);
    // the Custom colour dialog's gradient
    keys.push(screensaver::CUSTOM_GRADIENT_KEY);
    keys
}

/// Settings the Character ramp dialog edits.
const RAMP_KEYS: [&str; 2] = ["custom_ramp", "ramp"];

fn radius_choice() -> Choice {
    screensaver::choices().into_iter().find(|c| c.key == "shift_radius").expect("shift_radius choice")
}

/// The option text shown for `(value, label)`: long labels cut to their
/// leading word.
fn shown(label: &str) -> String {
    short_label(label)
}

const ROW: i16 = 14;
const LEFT_W: i16 = 300;
const LOG_X: i16 = 314;
const LOG_W: i16 = 176;
const DLG_W: i16 = LOG_X + LOG_W + 8;

/// Check boxes drawn at the end of another setting's row instead of in the
/// group's check-box grid: (row's setting, check box's setting, whether the
/// box being on greys out the row).
const INLINE_TOGGLES: [(&str, &str, bool); 2] = [("budget", "overdrive", true), ("density", "density_manual", false)];

/// Buttons drawn on a drop-down's row: (row's setting, button id, text,
/// whether it goes after the drop-down rather than between its label and it).
const INLINE_BUTTONS: [(&str, i32, &str, bool); 2] = [("fps_cap", ID_RENDERING, "&Rendering...", false), ("layout", ID_LAYOUT, "&Layout...", true)];

/// Top of the right column (the configuration log), dialog units.
const LOG_TOP: i16 = 6;

/// The control id of general setting `key`.
fn choice_id(key: &str) -> Option<i32> {
    general_choices().iter().position(|c| c.key == key).map(|i| ID_COMBO + i as i32)
}

/// A check box of the dialog's own (not a setting) added at the end of a
/// group's check-box grid: id, text, its width, and an optional small
/// button right after its text (id, text).
type ExtraToggle = (i32, &'static str, i16, Option<(i32, &'static str)>);

/// Lay out one group of settings from `y`, with `extra` check boxes after
/// the settings' own in its check-box grid and `tail` dialog units left
/// free at its bottom (for a nested group); returns the tail's top and the
/// y below the group.
fn group(
    t: &mut Template,
    title: &str,
    y: i16,
    items: &[(usize, &Choice)],
    extra: &[ExtraToggle],
    buttons: &[(i32, i16, &str)],
    tail: i16,
) -> (i16, i16) {
    let inline = |c: &Choice| INLINE_TOGGLES.iter().any(|&(_, k, _)| k == c.key);
    let toggles: Vec<&(usize, &Choice)> = items.iter().filter(|(_, c)| kind(c) == Kind::Toggle && !inline(c)).collect();
    let rest: Vec<&(usize, &Choice)> = items.iter().filter(|(_, c)| kind(c) != Kind::Toggle).collect();
    let cells = toggles.len() + extra.len();
    let body = 14 + (rest.len() + !buttons.is_empty() as usize) as i16 * ROW + cells.div_ceil(2) as i16 * 12 + 4;
    let h = body + tail;
    t.item(BS_GROUPBOX, (6, y, LEFT_W - 6, h), ID_STATIC, BUTTON, title);
    let mut yy = y + 12;
    for &&(i, c) in &rest {
        let id = ID_COMBO + i as i32;
        t.item(SS_NOTIFY, (14, yy + 2, 104, 10), (ID_LABEL + i as i32) as u16, STATIC, &format!("{}:", c.label));
        // a check box of this group that sits at the end of this row
        let beside = INLINE_TOGGLES
            .iter()
            .filter(|&&(row, _, _)| row == c.key)
            .find_map(|&(_, k, _)| items.iter().find(|(_, tc)| tc.key == k));
        match kind(c) {
            Kind::Combo if beside.is_some() => {
                let &(j, tc) = beside.expect("checked");
                t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (120, yy, 116, 160), id as u16, COMBOBOX, "");
                t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (242, yy + 2, 52, 10), (ID_COMBO + j as i32) as u16, BUTTON, tc.label);
            }
            Kind::Slider if beside.is_some() => {
                let &(j, tc) = beside.expect("checked");
                t.slider(TBS_AUTOTICKS, (120, yy - 1, 84, 14), id);
                t.item(SS_NOTIFY, (206, yy + 2, 30, 10), (ID_VALUE + i as i32) as u16, STATIC, "");
                t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (238, yy + 1, 56, 10), (ID_COMBO + j as i32) as u16, BUTTON, tc.label);
            }
            Kind::Slider => {
                t.slider(TBS_AUTOTICKS, (120, yy - 1, 132, 14), id);
                t.item(SS_NOTIFY, (254, yy + 2, 40, 10), (ID_VALUE + i as i32) as u16, STATIC, "");
            }
            _ => match INLINE_BUTTONS.iter().find(|(row, _, _, _)| *row == c.key) {
                Some(&(_, bid, text, false)) => {
                    t.item(BS_PUSHBUTTON | WS_TABSTOP, (120, yy, 56, 13), bid as u16, BUTTON, text);
                    t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (180, yy, 110, 160), id as u16, COMBOBOX, "");
                }
                Some(&(_, bid, text, true)) => {
                    t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (120, yy, 110, 160), id as u16, COMBOBOX, "");
                    t.item(BS_PUSHBUTTON | WS_TABSTOP, (234, yy, 56, 13), bid as u16, BUTTON, text);
                }
                None => t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (120, yy, 170, 160), id as u16, COMBOBOX, ""),
            },
        }
        yy += ROW;
    }
    // buttons to secondary dialogs, in a row under the drop-downs: (id,
    // width, text)
    if !buttons.is_empty() {
        let mut x = 14;
        for &(bid, w, text) in buttons {
            t.item(BS_PUSHBUTTON | WS_TABSTOP, (x, yy - 1, w, 13), bid as u16, BUTTON, text);
            x += w + 4;
        }
        yy += ROW;
    }
    for k in 0..cells {
        let x = if k % 2 == 0 { 14 } else { 152 };
        match toggles.get(k) {
            Some(&&(i, c)) => t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (x, yy, 136, 10), (ID_COMBO + i as i32) as u16, BUTTON, c.label),
            None => {
                let (id, text, width, button) = extra[k - toggles.len()];
                t.item(BS_AUTOCHECKBOX | WS_TABSTOP | WS_GROUP, (x, yy, width, 10), id as u16, BUTTON, text);
                if let Some((bid, btext)) = button {
                    t.item(BS_PUSHBUTTON | WS_TABSTOP, (x + width, yy - 1, 44, 12), bid as u16, BUTTON, btext);
                }
            }
        }
        if k % 2 == 1 {
            yy += 12;
        }
    }
    (y + body - 4, y + h)
}

/// Height of the burn-in group nested at the bottom of Performance &
/// Features, with the gap above it.
const BURN_IN_H: i16 = 46;
const BURN_IN_TAIL: i16 = BURN_IN_H + 4;

fn build_template() -> Vec<u32> {
    build_template_counted().0
}

fn build_template_counted() -> (Vec<u32>, usize) {
    let general = general_choices();
    let looks: Vec<(usize, &Choice)> = general.iter().enumerate().filter(|(_, c)| c.appearance).collect();
    let always: Vec<(usize, &Choice)> = general.iter().enumerate().filter(|(_, c)| !c.appearance).collect();
    // left column, measured first on a scratch template
    let mut t = Template::new("platomon screensaver settings", DLG_W, 100);
    // Randomize, and a button that rolls a look now, close the Appearance group's check boxes.
    let randomize: ExtraToggle = (ID_RANDOM, "Rando&m start", 58, Some((ID_REROLL, REROLL_TEXT)));
    let (bg, halo, lights) = (panel_button(Panel::Background), panel_button(Panel::Halo), panel_button(Panel::Lights));
    let row = [(bg.0, 112, bg.1), (halo.0, 72, halo.1), (ID_CUSTOM_COLOR, 84, "&Custom colour...")];
    let (_, y) = group(&mut t, "Appearance", LOG_TOP, &looks, &[randomize], &row, 0);
    // the burn-in shift is nested at the bottom of Performance & Features
    let (gy, left_bottom) = group(&mut t, "Performance && Features", y + 4, &always, &[], &[(lights.0, 160, lights.1)], BURN_IN_TAIL);
    let gh = BURN_IN_H;
    t.item(BS_GROUPBOX, (12, gy, LEFT_W - 18, gh), ID_STATIC, BUTTON, "OLED burn-in protection");
    t.item(
        BS_AUTOCHECKBOX | WS_TABSTOP | WS_GROUP,
        (20, gy + 12, 266, 10),
        ID_SHIFT as u16,
        BUTTON,
        "Shift the picture by 1 x 1 px at random frame intervals",
    );
    let ry = gy + 27;
    t.item(0, (20, ry + 2, 22, 10), ID_STATIC, STATIC, "Every");
    t.item(ES_NUMBER | ES_AUTOHSCROLL | WS_BORDER | WS_TABSTOP, (44, ry, 34, 12), ID_SHIFT_MIN as u16, EDIT, "");
    t.item(0, (81, ry + 2, 10, 10), ID_STATIC, STATIC, "to");
    t.item(ES_NUMBER | ES_AUTOHSCROLL | WS_BORDER | WS_TABSTOP, (92, ry, 34, 12), ID_SHIFT_MAX as u16, EDIT, "");
    t.item(0, (129, ry + 2, 50, 10), ID_STATIC, STATIC, "frames, within");
    t.slider(TBS_AUTOTICKS, (178, ry - 1, 80, 14), ID_RADIUS);
    t.item(SS_NOTIFY, (260, ry + 2, 30, 10), ID_RADIUS_VALUE as u16, STATIC, "");

    // Right column: the configuration log. Every row is created (unused
    // ones hidden) so Apply can show new entries without reopening; the
    // details box runs down to the burn-in group's bottom edge.
    let details_y = details_top(LOG_ROWS_MAX);
    let log_bottom = left_bottom.max(details_y + 60 + 6);
    t.item(BS_GROUPBOX, (LOG_X - 4, LOG_TOP, LOG_W + 2, log_bottom - LOG_TOP), ID_STATIC, BUTTON, "Configuration log");
    t.item(0, (LOG_X + 4, LOG_TOP + 14, LOG_W - 12, 20), ID_EMPTY as u16, STATIC, "No entries yet: each OK or Apply adds one.");
    for k in 0..LOG_ROWS_MAX {
        let y = LOG_TOP + 12 + k as i16 * 12;
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (LOG_X + 2, y, 12, 11), (ID_PIN + k as i32) as u16, BUTTON, "+");
        t.item(BS_PUSHBUTTON | BS_FLAT | BS_LEFT | WS_TABSTOP, (LOG_X + 16, y, LOG_W - 36, 11), (ID_ROW + k as i32) as u16, BUTTON, "");
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (LOG_X + LOG_W - 18, y, 12, 11), (ID_HIDE + k as i32) as u16, BUTTON, HIDE_TEXT);
    }
    t.item(
        ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL | WS_VSCROLL | WS_BORDER | WS_TABSTOP,
        (LOG_X + 2, details_y, LOG_W - 8, log_bottom - 6 - details_y),
        ID_DETAILS as u16,
        EDIT,
        "Pick an entry to see its settings and launch arguments, and edit them here if you like; Load config puts them in the dialog. + keeps an entry (saved to configuration.log).",
    );
    let right_bottom = log_bottom;

    let bottom = left_bottom.max(right_bottom) + 6;
    // Save and Load sit under the details box, right above Apply and OK.
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (DLG_W - 182, bottom - 2, 55, 13), ID_SAVE_CONF as u16, BUTTON, "Sa&ve conf");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (DLG_W - 122, bottom - 2, 55, 13), ID_LOAD as u16, BUTTON, "&Load config");
    t.item(0, (10, bottom, DLG_W - 200, 10), ID_STATUS as u16, STATIC, "Saved to %APPDATA%\\platomon\\config.toml.");
    let by = bottom + 15;
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (10, by, 66, 14), ID_TUNING as u16, BUTTON, "&Tuning...");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (80, by, 62, 14), ID_INPUTS as u16, BUTTON, "&Inputs...");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (146, by, 54, 14), ID_METRICS as u16, BUTTON, METRICS_TEXT);
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (204, by, 44, 14), ID_PREVIEW as u16, BUTTON, "&Preview");
    t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (252, by + 2, 54, 10), ID_FULLSCREEN as u16, BUTTON, "&Fullscreen");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (DLG_W - 182, by, 55, 14), ID_APPLY as u16, BUTTON, "&Apply");
    t.item(BS_DEFPUSHBUTTON | WS_TABSTOP, (DLG_W - 122, by, 55, 14), IDOK as u16, BUTTON, "OK");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (DLG_W - 62, by, 55, 14), IDCANCEL as u16, BUTTON, "Cancel");
    // final height
    let cy = by + 22;
    t.w[t.count_at + 4] = cy as u16;
    let n = t.count();
    (t.finish(), n)
}

fn pin_text(pinned: bool) -> &'static str {
    if pinned { "\u{2212}" } else { "+" }
}

/// The button after Random start.
const REROLL_TEXT: &str = "Randomi&ze";

/// Secondary dialog `p`: its drop-downs and check boxes, then its sliders.
fn panel_template(p: Panel) -> (Vec<u32>, usize) {
    if p == Panel::Inputs {
        return inputs_template();
    }
    let (choices, tunables) = (shown_choices(p), shown_tunables(p));
    // Rendering has one more row: the custom character ramp's button
    let ramp_row = p == Panel::Rendering;
    let rows = (choices.len() + tunables.len() + ramp_row as usize) as i16;
    let cy = 30 + rows * 15 + 26;
    let title = match (p, shown_pattern()) {
        (Panel::Background, Some(pat)) => format!("{} \u{2013} {}", panel_title(p), pattern_name(pat)),
        _ => panel_title(p).to_string(),
    };
    let mut t = Template::new(&title, 300, cy);
    let intro = match p {
        Panel::Tuning => "Move a slider to set that value for every run; auto keeps the random look's or the default value.",
        Panel::Lights => "Small coloured lights moving among the solids, every run. Light reactivity follows the sound chosen in the Inputs dialog.",
        Panel::Inputs => "",
        Panel::Halo => "How the sound halo looks, every run (switch it on with Sound halo in the Appearance group).",
        Panel::Layout => "How the solids are placed, every run (the layout itself is in the Appearance group): only the chosen layout's settings are shown, every layout's with Random start on. Auto keeps the default.",
        Panel::Rendering => "How the picture is traced, every run; auto keeps the screensaver's own cheap settings (1 sample, 1 bounce).",
        Panel::Background => match shown_pattern() {
            Some(pat) => match pat {
                Pattern::Solid => "The plain floor's colour and brightness (pick a pattern in Appearance for more settings).",
                _ => "The floor and its pattern's own settings (only those this pattern uses are shown). Auto keeps the random look's or the default value.",
            },
            None => "Random start is on, so every pattern's settings are shown. Auto keeps the random look's or the default value.",
        },
    };
    t.item(0, (10, 6, 280, 20), ID_STATIC, STATIC, intro);
    for (k, c) in choices.iter().enumerate() {
        let y = 30 + k as i16 * 15;
        let id = (ID_PANEL_CHOICE + k as i32) as u16;
        match kind(c) {
            Kind::Toggle => t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (10, y + 1, 220, 10), id, BUTTON, c.label),
            Kind::Slider => {
                t.item(SS_NOTIFY, (10, y + 2, 92, 10), (ID_PANEL_LABEL + k as i32) as u16, STATIC, c.label);
                t.slider(TBS_AUTOTICKS, (102, y, 128, 13), ID_PANEL_CHOICE + k as i32);
                t.item(SS_RIGHT | SS_NOTIFY, (232, y + 2, 58, 10), (ID_PANEL_VALUE + k as i32) as u16, STATIC, "");
            }
            Kind::Combo => {
                t.item(SS_NOTIFY, (10, y + 2, 92, 10), (ID_PANEL_LABEL + k as i32) as u16, STATIC, &format!("{}:", c.label));
                t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (102, y, 188, 120), id, COMBOBOX, "");
            }
        }
    }
    for (k, tu) in tunables.iter().enumerate() {
        let y = 30 + (choices.len() + k) as i16 * 15;
        t.item(SS_NOTIFY, (10, y + 2, 92, 10), (ID_TUNE_LABEL + k as i32) as u16, STATIC, tu.label);
        t.slider(TBS_NOTICKS, (102, y, 128, 13), ID_TUNE + k as i32);
        t.item(SS_RIGHT | SS_NOTIFY, (232, y + 2, 38, 10), (ID_TUNE_VALUE + k as i32) as u16, STATIC, "");
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (274, y, 16, 12), (ID_TUNE_RESET + k as i32) as u16, BUTTON, "\u{d7}");
    }
    if ramp_row {
        let y = 30 + (choices.len() + tunables.len()) as i16 * 15;
        t.item(SS_NOTIFY, (10, y + 2, 92, 10), ID_RAMP_LABEL as u16, STATIC, "Character ramp");
        t.item(SS_NOTIFY | SS_ENDELLIPSIS, (102, y + 2, 120, 10), ID_RAMP_SUMMARY as u16, STATIC, "");
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (226, y, 64, 13), ID_RAMP_BUTTON as u16, BUTTON, "C&ustom ramp...");
    }
    let by = cy - 20;
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (10, by, 60, 14), ID_TUNE_RESET_ALL as u16, BUTTON, "&Reset all");
    t.item(BS_DEFPUSHBUTTON | WS_TABSTOP, (176, by, 55, 14), IDOK as u16, BUTTON, "OK");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (236, by, 55, 14), IDCANCEL as u16, BUTTON, "Cancel");
    let n = t.count();
    (t.finish(), n)
}

/// The Inputs dialog's left sound column holds this many settings (the
/// channel, sensitivity, response and gate); the band and channel gains
/// are on the right.
const INPUTS_LEFT_ROWS: usize = 4;

/// The Inputs dialog: a check box per metric, in three columns, and below
/// them what the sound features listen to and how they hear it, in two.
fn inputs_template() -> (Vec<u32>, usize) {
    let choices = shown_choices(Panel::Inputs);
    let switches = choices.iter().filter(|c| kind(c) == Kind::Toggle).count();
    let settings = choices.len() - switches;
    let rows = switches.div_ceil(3) as i16;
    let set_rows = INPUTS_LEFT_ROWS.max(settings.saturating_sub(INPUTS_LEFT_ROWS)) as i16;
    let (w, met_y, met_h) = (420i16, 30, 18 + rows * 12);
    let sound_y = met_y + met_h + 6;
    let sound_h = 12 + 18 + set_rows * 15 + 26;
    let cy = sound_y + sound_h + 28;
    let mut t = Template::new(panel_title(Panel::Inputs), w, cy);
    t.item(
        0,
        (10, 6, w - 20, 20),
        ID_STATIC,
        STATIC,
        "What the screensaver takes in. A metric unticked here is left out of every solid, whatever the Metrics dialog has it drive.",
    );
    t.item(BS_GROUPBOX, (6, met_y, w - 12, met_h), ID_STATIC, BUTTON, "Metrics");
    t.item(BS_GROUPBOX, (6, sound_y, w - 12, sound_h), ID_STATIC, BUTTON, "Sound");
    let sy = sound_y + 12;
    t.item(SS_NOTIFY, (14, sy + 2, 60, 10), ID_SOUND_LABEL as u16, STATIC, "Listen to:");
    t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (76, sy, w - 90, 160), ID_SOUND_SOURCE as u16, COMBOBOX, "");
    // (the toggles: the first column down, then the next; the settings:
    // the left column, then the right)
    let (mut n, mut m) = (0, 0);
    for (k, c) in choices.iter().enumerate() {
        let id = (ID_PANEL_CHOICE + k as i32) as u16;
        let k = k as i32;
        if kind(c) == Kind::Toggle {
            let (col, row) = (n / rows, n % rows);
            t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (14 + col * 134, met_y + 13 + row * 12, 128, 10), id, BUTTON, c.label);
            n += 1;
            continue;
        }
        let (x, row) = if m < INPUTS_LEFT_ROWS { (14, m) } else { (216, m - INPUTS_LEFT_ROWS) };
        let y = sy + 20 + row as i16 * 15;
        m += 1;
        t.item(SS_NOTIFY, (x, y + 2, 60, 10), (ID_PANEL_LABEL + k) as u16, STATIC, &format!("{}:", c.label));
        match kind(c) {
            Kind::Slider => {
                t.slider(TBS_AUTOTICKS, (x + 60, y, 96, 13), ID_PANEL_CHOICE + k);
                t.item(SS_NOTIFY, (x + 158, y + 2, 34, 10), (ID_PANEL_VALUE + k) as u16, STATIC, "");
            }
            _ => t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (x + 62, y, 128, 160), id, COMBOBOX, ""),
        }
    }
    t.item(
        0,
        (14, sy + 22 + set_rows * 15, w - 28, 20),
        ID_STATIC,
        STATIC,
        "Followed by the Sound halo (Appearance), the Sound colour source, Light reactivity (Dynamic lights) and the sound metrics. \
         A microphone is only listened to while one of them is on and the screensaver or a preview runs.",
    );
    let by = cy - 20;
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (10, by, 60, 14), ID_TUNE_RESET_ALL as u16, BUTTON, "&Reset all");
    t.item(BS_DEFPUSHBUTTON | WS_TABSTOP, (w - 124, by, 55, 14), IDOK as u16, BUTTON, "OK");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (w - 64, by, 55, 14), IDCANCEL as u16, BUTTON, "Cancel");
    let n = t.count();
    (t.finish(), n)
}

/// The sound source drop-down: each option's setting and text, with `now`
/// (the one set) among them even when its device is gone.
fn sound_options(devices: Vec<SoundDevice>, now: &SoundSource) -> Vec<(SoundSource, String)> {
    let mut v = vec![
        (SoundSource::Output, "What is playing (default output)".to_string()),
        (SoundSource::Input, "Default microphone or line in".to_string()),
        (SoundSource::Off, "Off".to_string()),
    ];
    v.extend(devices.into_iter().map(|d| {
        let what = if d.source.is_input() { "Input" } else { "Playing on" };
        (d.source, format!("{what}: {}", d.name))
    }));
    if !v.iter().any(|(s, _)| s == now) {
        let what = if now.is_input() { "Input" } else { "Playing on" };
        v.push((now.clone(), format!("{what}: a device that isn't connected")));
    }
    v
}

/// The sound source in the open dialog's working copy.
fn sound_edit() -> SoundSource {
    UI.with(|u| {
        let u = u.borrow();
        let v = u.panel_edit.iter().find(|(k, _)| *k == screensaver::SOUND_SOURCE_KEY);
        v.and_then(|(_, v)| SoundSource::parse(v)).unwrap_or_default()
    })
}

fn set_sound_edit(s: &SoundSource) {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.panel_edit.retain(|(k, _)| *k != screensaver::SOUND_SOURCE_KEY);
        u.panel_edit.push((screensaver::SOUND_SOURCE_KEY, s.id()));
    });
}

/// Whether the settings `values` have metric `kind` switched off.
fn switched_off(values: &[(&'static str, String)], kind: MetricKind) -> bool {
    let kind = kind.family();
    screensaver::METRIC_SWITCHES.iter().any(|(key, k, _)| *k == kind && values.iter().any(|(vk, v)| vk == key && v == "off"))
}

// ------------------------------------------------------------------ dialog state

/// What the dialogs hold that is not in a control.
#[derive(Default)]
struct Ui {
    /// Tuning values of the settings being edited (every secondary
    /// dialog's sliders).
    tuning: Vec<(&'static str, f32)>,
    /// A secondary dialog's working copy.
    tuning_edit: Vec<(&'static str, f32)>,
    /// The secondary dialogs' drop-down and check-box settings, and the
    /// open one's working copy.
    panel_values: Vec<(&'static str, String)>,
    panel_edit: Vec<(&'static str, String)>,
    /// The secondary dialog open now.
    panel: Option<Panel>,
    /// The Inputs dialog's sound sources, as its drop-down lists them.
    sound_opts: Vec<SoundSource>,
    log: Vec<LogEntry>,
    prefs: Prefs,
    /// Entry id per log row.
    rows: Vec<u64>,
    selected: Option<u64>,
    /// Random start was on when a secondary dialog opened (its look
    /// settings are greyed out).
    random_look: bool,
    preview: Option<Preview>,
    /// The Metrics dialog's metric drop-downs: each option's metric key.
    metric_opts: Vec<String>,
    /// And as each option reads.
    metric_texts: Vec<String>,
    /// The Metrics dialog's edits while it is open (shown live in a
    /// preview; kept only with OK).
    metrics_edit: Option<MetricsEdit>,
    /// The main dialog (secondary dialogs send their edits to its preview).
    main: HWND,
    /// The main dialog's floor pattern, layout and camera when a secondary
    /// dialog opened (`None` with Random start on): it shows only their
    /// settings.
    modes: screensaver::Modes,
}

/// A running preview.
struct Preview {
    child: std::process::Child,
    /// The full-screen choice it started with.
    fullscreen: bool,
    /// The settings it has, and the way to send it more.
    sent: String,
    edits: std::sync::mpsc::Sender<String>,
}

/// Send a preview its edits, from a thread of its own: one that doesn't
/// listen must not hold up the dialog. Of several waiting, the latest goes.
fn edit_sender(mut to: std::process::ChildStdin) -> std::sync::mpsc::Sender<String> {
    use std::io::Write;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        while let Ok(mut text) = rx.recv() {
            while let Ok(newer) = rx.try_recv() {
                text = newer;
            }
            if to.write_all(format!("{text}\n").as_bytes()).and_then(|_| to.flush()).is_err() {
                return;
            }
        }
    });
    tx
}

/// What the Preview button should read: `Restart` once the full-screen
/// choice differs from the running preview's (`running`); every other
/// setting shows live.
fn preview_button_text(running: Option<bool>, fullscreen: bool) -> &'static str {
    match running {
        Some(full) if full != fullscreen => "&Restart",
        _ => "&Preview",
    }
}
/// The program that shows previews: this one when it is the screensaver,
/// else `platomon.scr` beside it.
fn preview_program() -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    if me.extension().is_some_and(|x| x.eq_ignore_ascii_case("scr")) {
        return Ok(me);
    }
    let scr = me.with_file_name("platomon.scr");
    if scr.exists() { Ok(scr) } else { Err(format!("The preview needs platomon.scr beside this program ({}).", scr.display())) }
}

/// End the preview, if one runs.
fn stop_preview() {
    if let Some(mut p) = UI.with(|u| u.borrow_mut().preview.take()) {
        let _ = p.child.kill();
        let _ = p.child.wait();
    }
}

/// Forget a preview that has closed by itself.
fn reap_preview() {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        if u.preview.as_mut().is_some_and(|p| !matches!(p.child.try_wait(), Ok(None))) {
            u.preview = None;
        }
    });
}

/// (Re)start the preview with the dialog's settings.
unsafe fn start_preview(h: HWND) {
    // SAFETY: `h` is our dialog.
    let s = match unsafe { read(h) } {
        Ok(s) => s,
        Err(e) => {
            // SAFETY: valid strings; `h` is our dialog.
            unsafe { MessageBoxW(h, wide(&e).as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING) };
            return;
        }
    };
    // SAFETY: control id from our template.
    let fullscreen = unsafe { IsDlgButtonChecked(h, ID_FULLSCREEN) } == 1;
    stop_preview();
    let text = screensaver::preview_text(&s);
    let started = preview_program().and_then(|exe| {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("/w");
        if fullscreen {
            cmd.arg("full");
        }
        cmd.arg("--live").args(screensaver::launch_args(&s));
        cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let mut child = cmd.spawn().map_err(|e| format!("cannot start the preview: {e}"))?;
        let edits = edit_sender(child.stdin.take().ok_or("cannot reach the preview")?);
        Ok((child, edits))
    });
    match started {
        Ok((child, edits)) => {
            UI.with(|u| u.borrow_mut().preview = Some(Preview { child, fullscreen, sent: text, edits }));
            status(
                h,
                if fullscreen {
                    "Previewing full screen: edits show live; press any key to close it."
                } else {
                    "Previewing: edits show live; click inside the preview to close it."
                },
            );
        }
        Err(e) => {
            // SAFETY: valid strings; `h` is our dialog.
            unsafe { MessageBoxW(h, wide(&e).as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING) };
        }
    }
    // SAFETY: `h` is our dialog.
    unsafe { sync_preview(h) };
}

/// Send the dialog's settings to a running preview (when they changed) and
/// set the Preview button's text.
unsafe fn sync_preview(h: HWND) {
    reap_preview();
    // SAFETY: `h` is our dialog; control ids from our template.
    let (edited, fullscreen) = unsafe { (read(h).ok(), IsDlgButtonChecked(h, ID_FULLSCREEN) == 1) };
    let label = UI.with(|u| {
        let mut u = u.borrow_mut();
        let Some(p) = u.preview.as_mut() else { return preview_button_text(None, fullscreen) };
        if let Some(e) = &edited {
            let text = screensaver::preview_text(e);
            if text != p.sent && p.edits.send(text.clone()).is_ok() {
                p.sent = text;
            }
        }
        preview_button_text(Some(p.fullscreen), fullscreen)
    });
    // SAFETY: control id from our template.
    unsafe { SetDlgItemTextW(h, ID_PREVIEW, wide(label).as_ptr()) };
}

thread_local! {
    static UI: RefCell<Ui> = RefCell::new(Ui::default());
}

fn status(h: HWND, text: &str) {
    // SAFETY: control id from our template.
    unsafe { SetDlgItemTextW(h, ID_STATUS, wide(text).as_ptr()) };
}

// ------------------------------------------------------------------ main dialog

fn value_of(pairs: &[(&'static str, String)], k: &str) -> String {
    pairs.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.clone()).unwrap_or_default()
}

/// Show option `i` of slider choice `c` beside it.
unsafe fn show_slider(h: HWND, value_id: i32, c: &Choice, i: usize) {
    let text = c.options.get(i).map(|(_, l)| shown(l)).unwrap_or_default();
    // SAFETY: control id from our template.
    unsafe { SetDlgItemTextW(h, value_id, wide(&text).as_ptr()) };
}

unsafe fn set_choice(h: HWND, id: i32, value_id: i32, c: &Choice, value: &str) {
    let i = c.options.iter().position(|(v, _)| v == value).unwrap_or(0);
    // SAFETY: control ids from our template.
    unsafe {
        match kind(c) {
            Kind::Toggle => {
                CheckDlgButton(h, id, (value == "on") as u32);
            }
            Kind::Slider => {
                SendDlgItemMessageW(h, id, TBM_SETPOS, 1, i as isize);
                show_slider(h, value_id, c, i);
            }
            Kind::Combo => {
                SendDlgItemMessageW(h, id, CB_SETCURSEL, i, 0);
            }
        }
    }
}

unsafe fn get_choice(h: HWND, id: i32, c: &Choice) -> String {
    // SAFETY: control ids from our template.
    let i = unsafe {
        match kind(c) {
            Kind::Toggle => {
                let on = IsDlgButtonChecked(h, id) == 1;
                return if on { "on" } else { "off" }.to_string();
            }
            Kind::Slider => SendDlgItemMessageW(h, id, TBM_GETPOS, 0, 0),
            Kind::Combo => SendDlgItemMessageW(h, id, CB_GETCURSEL, 0, 0),
        }
    };
    let i = if i < 0 { 0 } else { i as usize };
    c.options.get(i).map(|(v, _)| v.clone()).unwrap_or_default()
}

unsafe fn fill(h: HWND, s: &ScrSettings) {
    let pairs = s.to_pairs();
    // SAFETY: control ids from our template.
    unsafe {
        for (i, c) in general_choices().iter().enumerate() {
            set_choice(h, ID_COMBO + i as i32, ID_VALUE + i as i32, c, &value_of(&pairs, c.key));
        }
        let r = radius_choice();
        set_choice(h, ID_RADIUS, ID_RADIUS_VALUE, &r, &value_of(&pairs, r.key));
        CheckDlgButton(h, ID_RANDOM, s.random as u32);
        let keys = panel_keys();
        UI.with(|u| {
            u.borrow_mut().panel_values =
                pairs.iter().filter(|(k, _)| keys.contains(k)).map(|(k, v)| (*k, v.clone())).collect()
        });
        CheckDlgButton(h, ID_SHIFT, s.shift as u32);
        SetDlgItemInt(h, ID_SHIFT_MIN, s.shift_min_frames, 0);
        SetDlgItemInt(h, ID_SHIFT_MAX, s.shift_max_frames, 0);
        enable_look(h);
        enable_shift(h);
        enable_inline(h);
    }
    UI.with(|u| u.borrow_mut().tuning = s.tuning.clone());
    tuning_label(h);
}

/// The Tuning, Layout and Rendering buttons: how many of each dialog's
/// settings are set (sliders off auto, choices off their default).
fn tuning_label(h: HWND) {
    let defaults = ScrSettings::default().to_pairs();
    for p in PANELS {
        let n = UI.with(|u| {
            let u = u.borrow();
            let sliders = u.tuning.iter().filter(|(k, _)| panel_tunables(p).iter().any(|t| t.key == *k)).count();
            let choices = panel_choices(p)
                .iter()
                .filter(|c| u.panel_values.iter().find(|(k, _)| *k == c.key).map(|(_, v)| v) != defaults.iter().find(|(k, _)| *k == c.key).map(|(_, v)| v))
                .count();
            let ramp = p == Panel::Rendering && u.panel_values.iter().any(|(k, v)| *k == "custom_ramp" && v == "on");
            let sound = p == Panel::Inputs
                && u.panel_values.iter().any(|(k, v)| *k == screensaver::SOUND_SOURCE_KEY && *v != SoundSource::default().id());
            sliders + choices + ramp as usize + sound as usize
        });
        let (id, base) = panel_button(p);
        let text = match (n, p) {
            (0, _) => base.to_string(),
            // (the narrow buttons)
            (_, Panel::Rendering | Panel::Layout | Panel::Inputs | Panel::Background | Panel::Halo) => format!("{} ({n})", base.trim_end_matches('.')),
            _ => format!("{base} ({n} set)"),
        };
        // SAFETY: control id from our template.
        unsafe { SetDlgItemTextW(h, id, wide(&text).as_ptr()) };
    }
    // the Metrics button: how many solids (and whether the CPU is split)
    let e = metrics_edit_from(&UI.with(|u| u.borrow().panel_values.clone()));
    let text = format!("M&etrics ({}{})", e.solids.len(), if e.split_cpu { ", cores" } else { "" });
    // SAFETY: control id from our template.
    unsafe { SetDlgItemTextW(h, ID_METRICS, wide(&text).as_ptr()) };
}

/// Roll random values into every setting of the Appearance group and into
/// the Tuning dialog's sliders (and turn Random start off so the rolled
/// look is what runs).
unsafe fn reroll(h: HWND) {
    let mut rng = fastrand::Rng::new();
    // SAFETY: control ids from our template.
    unsafe {
        for (i, c) in general_choices().iter().enumerate() {
            if c.appearance && !c.options.is_empty() {
                let (v, _) = &c.options[rng.usize(0..c.options.len())];
                set_choice(h, ID_COMBO + i as i32, ID_VALUE + i as i32, c, v);
            }
        }
        CheckDlgButton(h, ID_RANDOM, 0);
        enable_look(h);
        enable_inline(h);
    }
    // and every slider of the Tuning dialog (its look settings too)
    UI.with(|u| {
        let mut u = u.borrow_mut();
        for p in [Panel::Tuning, Panel::Background, Panel::Lights, Panel::Halo] {
            // (of the dynamic lights, their colours)
            for c in panel_choices(p).iter().filter(|c| p != Panel::Lights || c.key == "dyn_palette").filter(|c| !c.options.is_empty()) {
                let (v, _) = &c.options[rng.usize(0..c.options.len())];
                u.panel_values.retain(|(k, _)| *k != c.key);
                u.panel_values.push((c.key, v.clone()));
            }
            for t in panel_tunables(p) {
                let v = t.value_at(rng.u32(0..=t.steps()));
                u.tuning.retain(|(k, _)| *k != t.key);
                u.tuning.push((t.key, v));
            }
        }
    });
    tuning_label(h);
    status(h, "Rolled random Appearance, Background options and Tuning settings (not saved until OK or Apply).");
}

/// Open secondary dialog `p` over the main dialog `h`; OK keeps its edits.
unsafe fn open_panel(h: HWND, p: Panel) {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.tuning_edit = u.tuning.clone();
        u.panel_edit = u.panel_values.clone();
        u.panel = Some(p);
        // SAFETY: control id from our template.
        u.random_look = unsafe { IsDlgButtonChecked(h, ID_RANDOM) } == 1;
    });
    // the dialog shows only the chosen floor pattern's, layout's and
    // camera's settings (with a random look, every one's)
    let chosen = |key: &str| -> Option<String> {
        if UI.with(|u| u.borrow().random_look) {
            return None;
        }
        let general = general_choices();
        let i = general.iter().position(|c| c.key == key)?;
        // SAFETY: control id from our template.
        Some(unsafe { get_choice(h, ID_COMBO + i as i32, &general[i]) })
    };
    let modes = screensaver::Modes {
        pattern: chosen("bg_pattern").and_then(|v| v.parse().ok()),
        layout: chosen("layout").and_then(|v| v.parse().ok()),
        camera: chosen("camera").and_then(|v| v.parse().ok()),
    };
    UI.with(|u| u.borrow_mut().modes = modes);
    let (tpl, _) = panel_template(p);
    // SAFETY: a valid DWORD-aligned template; the procedure matches DLGPROC.
    let ok = unsafe { DialogBoxIndirectParamW(GetModuleHandleW(std::ptr::null()), tpl.as_ptr() as *const u16, h, Some(tuning_dialog), 0) } == 1;
    if ok {
        UI.with(|u| {
            let mut u = u.borrow_mut();
            u.tuning = std::mem::take(&mut u.tuning_edit);
            u.panel_values = std::mem::take(&mut u.panel_edit);
        });
        tuning_label(h);
        status(h, &format!("{} changed (saved with OK).", panel_title(p)));
    }
    // (the preview showed the edits live: it keeps them, or goes back)
    UI.with(|u| u.borrow_mut().panel = None);
    // SAFETY: `h` is our dialog.
    unsafe { sync_preview(h) };
}

/// Grey out the look settings while the look is random.
unsafe fn enable_look(h: HWND) {
    // SAFETY: control ids from our template.
    unsafe {
        let chosen = (IsDlgButtonChecked(h, ID_RANDOM) != 1) as i32;
        for (i, c) in general_choices().iter().enumerate() {
            if c.look {
                EnableWindow(GetDlgItem(h, ID_COMBO + i as i32), chosen);
                let v = GetDlgItem(h, ID_VALUE + i as i32);
                if v != 0 {
                    EnableWindow(v, chosen);
                }
            }
        }
    }
}

/// Grey out each row whose inline check box takes over its setting (the
/// CPU budget while overdrive is on).
unsafe fn enable_inline(h: HWND) {
    for (row, k, _) in INLINE_TOGGLES.into_iter().filter(|t| t.2) {
        let (Some(row_id), Some(box_id)) = (choice_id(row), choice_id(k)) else { continue };
        // SAFETY: control ids from our template.
        unsafe {
            let on = (IsDlgButtonChecked(h, box_id) != 1) as i32;
            EnableWindow(GetDlgItem(h, row_id), on);
            EnableWindow(GetDlgItem(h, row_id - ID_COMBO + ID_VALUE), on);
        }
    }
}

unsafe fn enable_shift(h: HWND) {
    // SAFETY: control ids from our template.
    unsafe {
        let on = (IsDlgButtonChecked(h, ID_SHIFT) == 1) as i32;
        for id in [ID_SHIFT_MIN, ID_SHIFT_MAX, ID_RADIUS, ID_RADIUS_VALUE] {
            EnableWindow(GetDlgItem(h, id), on);
        }
    }
}

unsafe fn read(h: HWND) -> Result<ScrSettings, String> {
    let mut map: Vec<(String, String)> = Vec::new();
    // SAFETY: control ids from our template.
    unsafe {
        for (i, c) in general_choices().iter().enumerate() {
            map.push((c.key.to_string(), get_choice(h, ID_COMBO + i as i32, c)));
        }
        let r = radius_choice();
        map.push((r.key.to_string(), get_choice(h, ID_RADIUS, &r)));
    }
    // SAFETY: control ids from our template; `ok` is a valid out pointer.
    let (shift, min, max) = unsafe {
        let (mut ok_min, mut ok_max) = (0, 0);
        let min = GetDlgItemInt(h, ID_SHIFT_MIN, &mut ok_min, 0);
        let max = GetDlgItemInt(h, ID_SHIFT_MAX, &mut ok_max, 0);
        let shift = IsDlgButtonChecked(h, ID_SHIFT) == 1;
        if shift && (ok_min == 0 || ok_max == 0) {
            return Err("Enter the burn-in shift interval as two whole numbers of frames.".into());
        }
        (shift, min, max)
    };
    if shift && !(1..=SHIFT_FRAMES_MAX).contains(&min) || shift && !(1..=SHIFT_FRAMES_MAX).contains(&max) {
        return Err(format!("Burn-in shift frames must be between 1 and {SHIFT_FRAMES_MAX}."));
    }
    if shift && min > max {
        return Err("The first burn-in shift interval must not be larger than the second.".into());
    }
    // SAFETY: control id from our template.
    let random = unsafe { IsDlgButtonChecked(h, ID_RANDOM) } == 1;
    map.push(("random".into(), if random { "on" } else { "off" }.into()));
    map.push(("shift".into(), if shift { "on" } else { "off" }.into()));
    map.push(("shift_min_frames".into(), min.to_string()));
    map.push(("shift_max_frames".into(), max.to_string()));
    // (a secondary dialog's working copy while it is open: the preview shows its edits live)
    let (values, tuning, metrics) = UI.with(|u| {
        let u = u.borrow();
        let open = u.panel.is_some();
        (if open { &u.panel_edit } else { &u.panel_values }.clone(), if open { &u.tuning_edit } else { &u.tuning }.clone(), u.metrics_edit.clone())
    });
    map.extend(values.iter().map(|(k, v)| (k.to_string(), v.clone())));
    let mut s = settings_from(&map);
    s.tuning = tuning;
    if let Some(m) = metrics {
        s.solids = m.solids;
        s.delta_period = m.period;
        s.split_cpu = m.split_cpu;
    }
    Ok(s)
}

/// What logging a save did.
enum Logged {
    /// A new entry with this title.
    Added(String),
    /// The same settings are already logged under this title.
    Duplicate(String),
}

/// After a successful save: log it (with the random look off, so the
/// entry holds the look as chosen), unless the same settings are already
/// logged; pinned entries are kept.
fn log_save(s: &ScrSettings) -> Result<Logged, String> {
    let settings = pairs_of(&ScrSettings { random: false, ..s.clone() });
    UI.with(|u| {
        let mut u = u.borrow_mut();
        let u = &mut *u;
        if let Some(e) = scrlog::find_same(&u.log, &settings) {
            let (id, title, hidden) = (e.id, e.title.clone(), e.hidden);
            if hidden {
                // saved again: put the hidden entry back on the list
                for e in u.log.iter_mut().chain(u.prefs.pinned.iter_mut()).filter(|e| e.id == id) {
                    e.hidden = false;
                }
                write_text(&log_path(), &scrlog::render_log(&u.log))?;
                write_text(&prefs_path(), &scrlog::render_prefs(&u.prefs))?;
            }
            return Ok(Logged::Duplicate(title));
        }
        let (id, time) = now_text();
        let title = scrlog::random_word(&mut fastrand::Rng::new()).to_string();
        let entry = LogEntry { id, title: title.clone(), time, args: launch_args(), settings, pinned: false, hidden: false };
        scrlog::push(&mut u.log, entry);
        write_text(&log_path(), &scrlog::render_log(&u.log)).map(|_| Logged::Added(title))
    })
}

/// Show the log's entries in the rows (newest first), hiding unused rows.
fn refresh_log(h: HWND) {
    let rows: Vec<(String, bool)> = UI.with(|u| {
        let mut u = u.borrow_mut();
        let ids: Vec<u64> = scrlog::listed(&u.log).take(LOG_ROWS_MAX).map(|e| e.id).collect();
        u.rows = ids;
        scrlog::listed(&u.log).take(LOG_ROWS_MAX).map(|e| (e.label(), e.pinned)).collect()
    });
    // SAFETY: control ids from our template.
    unsafe {
        for k in 0..LOG_ROWS_MAX {
            let k = k as i32;
            let ctls = [GetDlgItem(h, ID_ROW + k), GetDlgItem(h, ID_PIN + k), GetDlgItem(h, ID_HIDE + k)];
            let show = match rows.get(k as usize) {
                Some((label, pinned)) => {
                    SetDlgItemTextW(h, ID_ROW + k, wide(label).as_ptr());
                    SetDlgItemTextW(h, ID_PIN + k, wide(pin_text(*pinned)).as_ptr());
                    SW_SHOW
                }
                None => SW_HIDE,
            };
            for c in ctls {
                ShowWindow(c, show);
            }
        }
        ShowWindow(GetDlgItem(h, ID_EMPTY), if rows.is_empty() { SW_SHOW } else { SW_HIDE });
        fit_details(h, rows.len());
    }
}

/// Top of the details box, dialog units, with `rows` log rows shown: just
/// under the last row (or under the "no entries" note), so the box takes
/// all the room the unused rows would.
fn details_top(rows: usize) -> i16 {
    LOG_TOP + 12 + rows.clamp(2, LOG_ROWS_MAX) as i16 * 12 + 2
}

/// Stretch the details box up to [`details_top`]; its bottom stays put.
unsafe fn fit_details(h: HWND, rows: usize) {
    // SAFETY: `h` is our dialog and the details box one of its controls;
    // the rects are valid out pointers.
    unsafe {
        let d = GetDlgItem(h, ID_DETAILS);
        if d == 0 {
            return;
        }
        let mut r = Rect::default();
        GetWindowRect(d, &mut r);
        MapWindowPoints(0, h, &mut r, 2);
        let mut top = Rect { t: details_top(rows) as i32, ..Rect::default() };
        MapDialogRect(h, &mut top);
        if top.t < r.b - 20 {
            MoveWindow(d, r.l, top.t, r.r - r.l, r.b - top.t, 1);
        }
    }
}

/// Save the dialog's settings and log them; the status line says what
/// happened. Returns false when the settings could not be read or saved.
unsafe fn save_and_log(h: HWND) -> bool {
    // SAFETY: `h` is our dialog.
    match unsafe { read(h) }.and_then(|s| save(&s).map(|_| s)) {
        Ok(s) => {
            match log_save(&s) {
                Ok(Logged::Added(t)) => status(h, &format!("Saved, and logged as \"{t}\".")),
                Ok(Logged::Duplicate(t)) => status(h, &format!("Saved; these settings are already logged as \"{t}\".")),
                Err(e) => status(h, &format!("Saved, but the log was not: {e}")),
            }
            true
        }
        Err(e) => {
            // SAFETY: valid strings; `h` is our dialog.
            unsafe { MessageBoxW(h, wide(&e).as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING) };
            false
        }
    }
}

/// The text of control `id`.
fn dlg_text(h: HWND, id: i32) -> String {
    // SAFETY: control id from our template; the buffer holds `len + 1` units.
    unsafe {
        let len = SendDlgItemMessageW(h, id, WM_GETTEXTLENGTH, 0, 0).max(0) as usize;
        let mut buf = vec![0u16; len + 1];
        let n = GetDlgItemTextW(h, id, buf.as_mut_ptr(), buf.len() as i32) as usize;
        String::from_utf16_lossy(&buf[..n.min(len)])
    }
}

/// The settings in the details box's text: the `key=value` lines after its
/// `[platomon]` line (every such line when there is none).
fn details_settings(text: &str) -> Vec<(String, String)> {
    let header = format!("[{INI_SECTION}]");
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let start = lines.iter().position(|l| l.eq_ignore_ascii_case(&header)).map_or(0, |i| i + 1);
    lines[start..]
        .iter()
        .filter(|l| !l.starts_with(';') && !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| !k.is_empty() && !k.contains(' '))
        .collect()
}

fn entry_at(row: usize) -> Option<LogEntry> {
    UI.with(|u| {
        let u = u.borrow();
        let id = *u.rows.get(row)?;
        u.log.iter().find(|e| e.id == id).cloned()
    })
}

/// The configuration dialog procedure, named as the Win32 screen saver
/// interface (`scrnsave.h`) names it.
///
/// # Safety
/// Called by the dialog manager with a valid dialog window handle.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn ScreenSaverConfigureDialog(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY (whole fn): `h` is our dialog; control ids come from our template.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                UI.with(|u| u.borrow_mut().main = h);
                for (i, c) in general_choices().iter().enumerate() {
                    let id = ID_COMBO + i as i32;
                    match kind(c) {
                        Kind::Combo => {
                            for (_, label) in &c.options {
                                SendDlgItemMessageW(h, id, CB_ADDSTRING, 0, wide(&shown(label)).as_ptr() as isize);
                            }
                        }
                        Kind::Slider => {
                            let max = c.options.len().saturating_sub(1) as isize;
                            SendDlgItemMessageW(h, id, TBM_SETRANGE, 1, max << 16);
                        }
                        Kind::Toggle => {}
                    }
                }
                let r = radius_choice();
                SendDlgItemMessageW(h, ID_RADIUS, TBM_SETRANGE, 1, (r.options.len().saturating_sub(1) as isize) << 16);
                let (saved, trouble) = stored();
                fill(h, &saved);
                if let Some(e) = trouble {
                    status(h, &format!("Can't read the settings file, so nothing will be saved: {e}"));
                }
                refresh_log(h);
                add_tips(h, &main_tips());
                SetTimer(h, PREVIEW_TIMER, 500, 0);
                1
            }
            WM_TIMER => {
                // notice a preview that was closed
                if UI.with(|u| u.borrow().preview.is_some()) {
                    sync_preview(h);
                }
                0
            }
            WM_DESTROY => {
                KillTimer(h, PREVIEW_TIMER);
                stop_preview();
                0
            }
            WM_HSCROLL => {
                let id = GetDlgCtrlID(l as HWND);
                let general = general_choices();
                if id == ID_RADIUS {
                    let pos = SendDlgItemMessageW(h, id, TBM_GETPOS, 0, 0).max(0) as usize;
                    show_slider(h, ID_RADIUS_VALUE, &radius_choice(), pos);
                } else if let Some(c) = (id - ID_COMBO >= 0).then(|| general.get((id - ID_COMBO) as usize)).flatten() {
                    let pos = SendDlgItemMessageW(h, id, TBM_GETPOS, 0, 0).max(0) as usize;
                    show_slider(h, ID_VALUE + (id - ID_COMBO), c, pos);
                }
                sync_preview(h);
                0
            }
            WM_COMMAND => {
                let (id, code) = ((w & 0xFFFF) as i32, (w >> 16) & 0xFFFF);
                // every edit goes to a running preview
                let r = match id {
                    ID_PREVIEW if code == BN_CLICKED => {
                        start_preview(h);
                        1
                    }
                    IDOK => {
                        if save_and_log(h) {
                            EndDialog(h, 1);
                        }
                        1
                    }
                    ID_APPLY => {
                        if save_and_log(h) {
                            refresh_log(h);
                        }
                        1
                    }
                    IDCANCEL => {
                        EndDialog(h, 0);
                        1
                    }
                    ID_REROLL if code == BN_CLICKED => {
                        reroll(h);
                        1
                    }
                    ID_LAYOUT if code == BN_CLICKED => {
                        open_panel(h, Panel::Layout);
                        1
                    }
                    ID_LIGHTS if code == BN_CLICKED => {
                        open_panel(h, Panel::Lights);
                        1
                    }
                    ID_INPUTS if code == BN_CLICKED => {
                        open_panel(h, Panel::Inputs);
                        1
                    }
                    ID_RENDERING if code == BN_CLICKED => {
                        open_panel(h, Panel::Rendering);
                        1
                    }
                    ID_CUSTOM_COLOR if code == BN_CLICKED => {
                        open_custom_color(h);
                        1
                    }
                    ID_BG_OPTIONS if code == BN_CLICKED => {
                        open_panel(h, Panel::Background);
                        1
                    }
                    ID_HALO if code == BN_CLICKED => {
                        open_panel(h, Panel::Halo);
                        1
                    }
                    ID_METRICS if code == BN_CLICKED => {
                        open_metrics(h);
                        1
                    }
                    ID_TUNING if code == BN_CLICKED => {
                        open_panel(h, Panel::Tuning);
                        1
                    }
                    ID_SAVE_CONF if code == BN_CLICKED => {
                        let pairs = details_settings(&dlg_text(h, ID_DETAILS));
                        if pairs.is_empty() {
                            status(h, "Nothing to save: pick a log entry or type key=value lines in the box.");
                        } else {
                            match log_save(&settings_from(&pairs)) {
                                Ok(Logged::Added(t)) => status(h, &format!("Saved the box's settings to the log as \"{t}\".")),
                                Ok(Logged::Duplicate(t)) => status(h, &format!("These settings are already logged as \"{t}\".")),
                                Err(e) => status(h, &e),
                            }
                            refresh_log(h);
                        }
                        1
                    }
                    ID_LOAD => {
                        // the box's key=value lines, as the user may have edited them
                        let pairs = details_settings(&dlg_text(h, ID_DETAILS));
                        let e = UI.with(|u| {
                            let u = u.borrow();
                            u.selected.and_then(|id| u.log.iter().find(|e| e.id == id).cloned())
                        });
                        match (pairs.is_empty(), e) {
                            (true, _) => status(h, "Pick a log entry first (or type key=value lines in the box)."),
                            (false, Some(e)) if pairs == e.settings => {
                                fill(h, &settings_from(&pairs));
                                status(h, &format!("Loaded \"{}\" from {} (not saved until OK).", e.title, e.time));
                            }
                            (false, _) => {
                                fill(h, &settings_from(&pairs));
                                status(h, "Loaded the settings from the box (not saved until OK).");
                            }
                        }
                        1
                    }
                    _ if (ID_ROW..ID_ROW + LOG_ROWS_MAX as i32).contains(&id) && code == BN_CLICKED => {
                        if let Some(e) = entry_at((id - ID_ROW) as usize) {
                            UI.with(|u| u.borrow_mut().selected = Some(e.id));
                            SetDlgItemTextW(h, ID_DETAILS, wide(&e.details()).as_ptr());
                        }
                        1
                    }
                    _ if (ID_PIN..ID_PIN + LOG_ROWS_MAX as i32).contains(&id) && code == BN_CLICKED => {
                        if let Some(e) = entry_at((id - ID_PIN) as usize) {
                            let r = UI.with(|u| {
                                let mut u = u.borrow_mut();
                                let u = &mut *u;
                                let now = scrlog::toggle_pin(&mut u.log, &mut u.prefs, e.id);
                                write_text(&prefs_path(), &scrlog::render_prefs(&u.prefs))
                                    .and_then(|_| write_text(&log_path(), &scrlog::render_log(&u.log)))
                                    .map(|_| now)
                            });
                            match r {
                                Ok(now) => {
                                    SetDlgItemTextW(h, id, wide(pin_text(now)).as_ptr());
                                    status(
                                        h,
                                        &if now {
                                            format!("\"{}\" kept: saved to configuration.log.", e.title)
                                        } else {
                                            format!("\"{}\" no longer kept.", e.title)
                                        },
                                    );
                                }
                                Err(err) => status(h, &err),
                            }
                        }
                        1
                    }
                    _ if (ID_HIDE..ID_HIDE + LOG_ROWS_MAX as i32).contains(&id) && code == BN_CLICKED => {
                        if let Some(e) = entry_at((id - ID_HIDE) as usize) {
                            let r = UI.with(|u| {
                                let mut u = u.borrow_mut();
                                let u = &mut *u;
                                scrlog::hide(&mut u.log, &mut u.prefs, e.id);
                                if u.selected == Some(e.id) {
                                    u.selected = None;
                                }
                                write_text(&log_path(), &scrlog::render_log(&u.log))
                                    .and_then(|_| if e.pinned { write_text(&prefs_path(), &scrlog::render_prefs(&u.prefs)) } else { Ok(()) })
                            });
                            refresh_log(h);
                            match r {
                                Ok(()) => status(h, &format!("\"{}\" taken off the list (still in the configuration log).", e.title)),
                                Err(err) => status(h, &err),
                            }
                        }
                        1
                    }
                    ID_SHIFT if code == BN_CLICKED => {
                        enable_shift(h);
                        1
                    }
                    ID_RANDOM if code == BN_CLICKED => {
                        enable_look(h);
                        1
                    }
                    _ => 0,
                };
                if !matches!(id, IDOK | IDCANCEL) {
                    if code == BN_CLICKED && INLINE_TOGGLES.iter().any(|(_, k, _)| choice_id(k) == Some(id)) {
                        enable_inline(h);
                    }
                    sync_preview(h);
                }
                r
            }
            _ => 0,
        }
    }
}

// ------------------------------------------------------------------ tuning dialog

/// The value shown for tunable `t`: set, or `auto (default)`.
fn tune_text(t: &Tunable, set: Option<f32>) -> String {
    match set {
        Some(v) => t.show(v),
        None => format!("auto {}", t.show(t.snap(screensaver::tunable_auto(t.key)))),
    }
}

/// Slider row `k` of the open dialog, showing tunable `t`.
unsafe fn tune_row(h: HWND, k: usize, t: &Tunable) {
    let set = UI.with(|u| u.borrow().tuning_edit.iter().find(|(key, _)| *key == t.key).map(|&(_, v)| v));
    let shown_v = set.unwrap_or_else(|| screensaver::tunable_auto(t.key));
    // SAFETY: control ids from the panel template.
    unsafe {
        SendDlgItemMessageW(h, ID_TUNE + k as i32, TBM_SETPOS, 1, t.pos_of(shown_v) as isize);
        SetDlgItemTextW(h, ID_TUNE_VALUE + k as i32, wide(&tune_text(t, set)).as_ptr());
    }
}

/// Show the open dialog's choices from its working copy.
unsafe fn panel_fill(h: HWND, p: Panel) {
    let values = UI.with(|u| u.borrow().panel_edit.clone());
    for (k, c) in shown_choices(p).iter().enumerate() {
        let v = values.iter().find(|(key, _)| *key == c.key).map(|(_, v)| v.clone()).unwrap_or_default();
        // SAFETY: control ids from the panel template.
        unsafe { set_choice(h, ID_PANEL_CHOICE + k as i32, ID_PANEL_VALUE + k as i32, c, &v) };
    }
    if p == Panel::Inputs {
        let now = sound_edit();
        let i = UI.with(|u| u.borrow().sound_opts.iter().position(|s| *s == now)).unwrap_or(0);
        // SAFETY: a control id from the Inputs template.
        unsafe { SendDlgItemMessageW(h, ID_SOUND_SOURCE, CB_SETCURSEL, i, 0) };
    }
}

/// Grey out the open dialog `h` (showing `p`)'s settings that do nothing
/// with the rest of it as set ([`screensaver::idle_in_dialog`]), and bring
/// back the others (look settings stay greyed while Random start is on).
unsafe fn enable_panel(h: HWND, p: Panel) {
    let values = UI.with(|u| u.borrow().panel_edit.clone());
    let random_look = UI.with(|u| u.borrow().random_look);
    // (and the main dialog's floor pattern, which the Background options' depend on)
    let pattern = UI.with(|u| u.borrow().modes.pattern).map(|p| p.id().to_string()).unwrap_or_default();
    let value = |key: &str| match key {
        "bg_pattern" => pattern.clone(),
        _ => values.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone()).unwrap_or_default(),
    };
    // SAFETY (both loops): control ids from the panel template; a missing one is 0 and ignored.
    for (k, c) in shown_choices(p).iter().enumerate() {
        let on = !(c.look && random_look) && !screensaver::idle_in_dialog(c.key, value);
        for id in [ID_PANEL_CHOICE, ID_PANEL_LABEL, ID_PANEL_VALUE] {
            unsafe { EnableWindow(GetDlgItem(h, id + k as i32), on as i32) };
        }
    }
    for (k, t) in shown_tunables(p).iter().enumerate() {
        let on = !screensaver::idle_in_dialog(t.key, value);
        for id in [ID_TUNE, ID_TUNE_LABEL, ID_TUNE_VALUE, ID_TUNE_RESET] {
            unsafe { EnableWindow(GetDlgItem(h, id + k as i32), on as i32) };
        }
    }
}

/// The open dialog's choices into its working copy.
unsafe fn panel_take(h: HWND, p: Panel) {
    for (k, c) in shown_choices(p).iter().enumerate() {
        // SAFETY: control ids from the panel template.
        let v = unsafe { get_choice(h, ID_PANEL_CHOICE + k as i32, c) };
        UI.with(|u| {
            let mut u = u.borrow_mut();
            u.panel_edit.retain(|(key, _)| *key != c.key);
            u.panel_edit.push((c.key, v));
        });
    }
    if p == Panel::Inputs {
        // SAFETY: a control id from the Inputs template.
        let i = unsafe { SendDlgItemMessageW(h, ID_SOUND_SOURCE, CB_GETCURSEL, 0, 0) };
        let s = UI.with(|u| u.borrow().sound_opts.get(usize::try_from(i).unwrap_or(0)).cloned());
        if let Some(s) = s {
            set_sound_edit(&s);
        }
    }
}

/// Reset all: dialog `p`'s sliders back to auto and its choices back to
/// their defaults, in the working copy.
fn reset_panel_edit(p: Panel) {
    let defaults = ScrSettings::default().to_pairs();
    // worked out before borrowing UI mutably: both read UI themselves
    // (the floor pattern), and a nested borrow panics, which aborts the
    // dialog's callback and the whole program
    let tunables = shown_tunables(p);
    let choices = shown_choices(p);
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.tuning_edit.retain(|(key, _)| !tunables.iter().any(|t| t.key == *key));
        for c in &choices {
            u.panel_edit.retain(|(key, _)| *key != c.key);
            if let Some((_, v)) = defaults.iter().find(|(k, _)| *k == c.key) {
                u.panel_edit.push((c.key, v.clone()));
            }
        }
    });
}

/// The custom ramp in the open dialog's working copy: (on, ramp).
fn ramp_edit() -> (bool, String) {
    UI.with(|u| {
        let u = u.borrow();
        let get = |k: &str| u.panel_edit.iter().find(|(key, _)| *key == k).map(|(_, v)| v.clone());
        let on = get("custom_ramp").is_some_and(|v| v == "on");
        let ramp = get("ramp").and_then(|v| screensaver::parse_ramp(&v)).unwrap_or_else(|| ScrSettings::default().ramp);
        (on, ramp)
    })
}

fn set_ramp_edit(on: bool, ramp: &str) {
    UI.with(|u| {
        let mut u = u.borrow_mut();
        u.panel_edit.retain(|(k, _)| !RAMP_KEYS.contains(k));
        u.panel_edit.push(("custom_ramp", if on { "on" } else { "off" }.into()));
        // stored as the settings write it (quoted)
        u.panel_edit.push(("ramp", format!("\"{ramp}\"")));
    });
}

/// The Rendering dialog's line about the custom ramp.
fn ramp_summary(h: HWND) {
    let (on, ramp) = ramp_edit();
    let text = if on { format!("Custom, {} glyphs", ramp.chars().count()) } else { "Off (luminosity levels)".to_string() };
    // SAFETY: control id from the panel template.
    unsafe { SetDlgItemTextW(h, ID_RAMP_SUMMARY, wide(&text).as_ptr()) };
}

/// The Character ramp dialog: an on/off box, the ramp, and the built-in
/// ramps to start from.
fn ramp_template() -> Vec<u32> {
    let mut t = Template::new("Character ramp", 260, 118);
    t.item(
        0,
        (10, 6, 240, 18),
        ID_STATIC,
        STATIC,
        "The glyphs drawn from darkest to brightest, instead of the luminosity levels' ramp. Start with a space for black.",
    );
    t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (10, 28, 240, 10), ID_RAMP_ON as u16, BUTTON, "&Use this custom ramp");
    t.item(ES_AUTOHSCROLL | WS_BORDER | WS_TABSTOP, (10, 42, 240, 13), ID_RAMP_EDIT as u16, EDIT, "");
    t.item(0, (10, 58, 240, 10), ID_RAMP_INFO as u16, STATIC, "");
    t.item(0, (10, 76, 44, 10), ID_STATIC, STATIC, "Start from:");
    for (k, (label, _)) in RAMP_PRESETS.iter().enumerate() {
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (56 + k as i16 * 48, 74, 44, 13), (ID_RAMP_PRESET + k as i32) as u16, BUTTON, label);
    }
    t.item(BS_DEFPUSHBUTTON | WS_TABSTOP, (140, 98, 55, 14), IDOK as u16, BUTTON, "OK");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (200, 98, 55, 14), IDCANCEL as u16, BUTTON, "Cancel");
    t.finish()
}

/// The line under the ramp: its length, or what is wrong with it.
fn ramp_info(ramp: &str) -> String {
    match screensaver::ramp_problem(ramp) {
        Some(why) => why,
        None => {
            let n = ramp.chars().count();
            let dark = if ramp.starts_with(' ') { "darkest: a space" } else { "darkest first" };
            format!("{n} glyphs ({dark}).")
        }
    }
}

/// # Safety
/// Called by the dialog manager with a valid dialog window handle.
unsafe extern "system" fn ramp_dialog(h: HWND, msg: u32, w: usize, _l: isize) -> isize {
    // SAFETY (whole fn): `h` is our dialog; control ids come from our template.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                let (on, ramp) = ramp_edit();
                CheckDlgButton(h, ID_RAMP_ON, on as u32);
                SendDlgItemMessageW(h, ID_RAMP_EDIT, EM_SETLIMITTEXT, screensaver::RAMP_MAX, 0);
                SetDlgItemTextW(h, ID_RAMP_EDIT, wide(&ramp).as_ptr());
                SetDlgItemTextW(h, ID_RAMP_INFO, wide(&ramp_info(&ramp)).as_ptr());
                add_tips(
                    h,
                    &[
                        (ID_RAMP_ON, help("custom_ramp").to_string()),
                        (ID_RAMP_EDIT, help("ramp").to_string()),
                        (ID_RAMP_PRESET, "Start from the 8-level ramp.".to_string()),
                        (ID_RAMP_PRESET + 1, "Start from the 16-level ramp.".to_string()),
                        (ID_RAMP_PRESET + 2, "Start from the 32-level ramp.".to_string()),
                    ],
                );
                1
            }
            WM_COMMAND => {
                let id = (w & 0xFFFF) as i32;
                match id {
                    ID_RAMP_EDIT if (w >> 16) == EN_CHANGE => {
                        SetDlgItemTextW(h, ID_RAMP_INFO, wide(&ramp_info(&dlg_text(h, ID_RAMP_EDIT))).as_ptr());
                        1
                    }
                    _ if (ID_RAMP_PRESET..ID_RAMP_PRESET + RAMP_PRESETS.len() as i32).contains(&id) => {
                        let ramp = RAMP_PRESETS[(id - ID_RAMP_PRESET) as usize].1;
                        SetDlgItemTextW(h, ID_RAMP_EDIT, wide(ramp).as_ptr());
                        1
                    }
                    IDOK => {
                        let on = IsDlgButtonChecked(h, ID_RAMP_ON) == 1;
                        let ramp = dlg_text(h, ID_RAMP_EDIT);
                        match screensaver::ramp_problem(&ramp) {
                            Some(why) if on => {
                                MessageBoxW(h, wide(&why).as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING);
                            }
                            // off with an unusable ramp: keep the last good one
                            Some(_) => {
                                set_ramp_edit(false, &ramp_edit().1);
                                EndDialog(h, 1);
                            }
                            None => {
                                set_ramp_edit(on, &ramp);
                                EndDialog(h, 1);
                            }
                        }
                        1
                    }
                    IDCANCEL => {
                        EndDialog(h, 0);
                        1
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}

/// The secondary dialogs' procedure (Tuning, Layout, Rendering...): drop-downs
/// and check boxes, then sliders over the dialog's [`TUNABLES`].
///
/// # Safety
/// Called by the dialog manager with a valid dialog window handle.
unsafe extern "system" fn tuning_dialog(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY (whole fn): `h` is our dialog; control ids come from our template.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                let p = UI.with(|u| u.borrow().panel).unwrap_or(Panel::Tuning);
                let random_look = UI.with(|u| u.borrow().random_look);
                for (k, c) in shown_choices(p).iter().enumerate() {
                    let id = ID_PANEL_CHOICE + k as i32;
                    match kind(c) {
                        Kind::Combo => {
                            for (_, label) in &c.options {
                                // the full option names: this dialog has the room
                                SendDlgItemMessageW(h, id, CB_ADDSTRING, 0, wide(label).as_ptr() as isize);
                            }
                        }
                        Kind::Slider => {
                            SendDlgItemMessageW(h, id, TBM_SETRANGE, 1, (c.options.len().saturating_sub(1) as isize) << 16);
                        }
                        Kind::Toggle => {}
                    }
                    // look settings are greyed out while Random start is on
                    if c.look && random_look {
                        EnableWindow(GetDlgItem(h, id), 0);
                        EnableWindow(GetDlgItem(h, ID_PANEL_VALUE + k as i32), 0);
                    }
                }
                if p == Panel::Inputs {
                    let opts = sound_options(crate::audio::sound_devices(), &sound_edit());
                    for (_, text) in &opts {
                        SendDlgItemMessageW(h, ID_SOUND_SOURCE, CB_ADDSTRING, 0, wide(text).as_ptr() as isize);
                    }
                    UI.with(|u| u.borrow_mut().sound_opts = opts.into_iter().map(|o| o.0).collect());
                }
                panel_fill(h, p);
                for (k, t) in shown_tunables(p).iter().enumerate() {
                    SendDlgItemMessageW(h, ID_TUNE + k as i32, TBM_SETRANGE, 1, (t.steps() as isize) << 16);
                    tune_row(h, k, t);
                }
                if p == Panel::Rendering {
                    ramp_summary(h);
                }
                enable_panel(h, p);
                add_tips(h, &panel_tips(p));
                1
            }
            WM_HSCROLL => {
                let p = UI.with(|u| u.borrow().panel).unwrap_or(Panel::Tuning);
                let id = GetDlgCtrlID(l as HWND);
                let choices = shown_choices(p);
                if let Some(c) = (id >= ID_PANEL_CHOICE).then(|| choices.get((id - ID_PANEL_CHOICE) as usize)).flatten() {
                    let pos = SendDlgItemMessageW(h, id, TBM_GETPOS, 0, 0).max(0) as usize;
                    show_slider(h, ID_PANEL_VALUE + (id - ID_PANEL_CHOICE), c, pos);
                    panel_live(h, p);
                    return 0;
                }
                let k = (id - ID_TUNE) as usize;
                let list = shown_tunables(p);
                if let Some(t) = list.get(k).filter(|_| id >= ID_TUNE) {
                    let pos = SendDlgItemMessageW(h, id, TBM_GETPOS, 0, 0).max(0) as u32;
                    let v = t.value_at(pos);
                    UI.with(|u| {
                        let mut u = u.borrow_mut();
                        u.tuning_edit.retain(|(key, _)| *key != t.key);
                        u.tuning_edit.push((t.key, v));
                    });
                    SetDlgItemTextW(h, ID_TUNE_VALUE + k as i32, wide(&tune_text(t, Some(v))).as_ptr());
                }
                panel_live(h, p);
                0
            }
            WM_COMMAND => {
                let id = (w & 0xFFFF) as i32;
                let p = UI.with(|u| u.borrow().panel).unwrap_or(Panel::Tuning);
                let list = shown_tunables(p);
                if !matches!(id, IDOK | IDCANCEL) {
                    // (after the command below has run)
                    let r = tuning_command(h, id, p, &list);
                    panel_live(h, p);
                    return r;
                }
                tuning_command(h, id, p, &list)
            }
            _ => 0,
        }
    }
}

/// The secondary dialog `h` (showing `p`)'s command `id`.
unsafe fn tuning_command(h: HWND, id: i32, p: Panel, list: &[&'static Tunable]) -> isize {
    // SAFETY (whole fn): `h` is our dialog; control ids come from our template.
    unsafe {
        match id {
            IDOK => {
                panel_take(h, p);
                let values = UI.with(|u| u.borrow().panel_edit.clone());
                if p == Panel::Inputs && MetricKind::ALL.into_iter().all(|k| switched_off(&values, k)) {
                    MessageBoxW(h, wide("Leave at least one metric ticked.").as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING);
                    return 1;
                }
                EndDialog(h, 1);
                1
            }
            IDCANCEL => {
                EndDialog(h, 0);
                1
            }
            ID_RAMP_BUTTON => {
                let tpl = ramp_template();
                // SAFETY: a valid DWORD-aligned template; the procedure matches DLGPROC.
                DialogBoxIndirectParamW(GetModuleHandleW(std::ptr::null()), tpl.as_ptr() as *const u16, h, Some(ramp_dialog), 0);
                ramp_summary(h);
                1
            }
            ID_TUNE_RESET_ALL => {
                reset_panel_edit(p);
                if p == Panel::Inputs {
                    set_sound_edit(&SoundSource::default());
                }
                if p == Panel::Rendering {
                    // the custom ramp goes off; its text is kept for next time
                    set_ramp_edit(false, &ramp_edit().1);
                    ramp_summary(h);
                }
                panel_fill(h, p);
                for (k, t) in list.iter().enumerate() {
                    tune_row(h, k, t);
                }
                1
            }
            _ if (ID_TUNE_RESET..ID_TUNE_RESET + list.len() as i32).contains(&id) => {
                let k = (id - ID_TUNE_RESET) as usize;
                UI.with(|u| u.borrow_mut().tuning_edit.retain(|(key, _)| *key != list[k].key));
                tune_row(h, k, list[k]);
                1
            }
            _ => 0,
        }
    }
}

/// Send the open secondary dialog `h` (showing `p`)'s edits to a running
/// preview as they are made.
unsafe fn panel_live(h: HWND, p: Panel) {
    // SAFETY: `h` is the open secondary dialog.
    unsafe {
        panel_take(h, p);
        enable_panel(h, p);
    }
    let main = UI.with(|u| u.borrow().main);
    if main != 0 {
        // SAFETY: the main dialog, open under this one.
        unsafe { sync_preview(main) };
    }
}

// ------------------------------------------------------------------ custom colour dialog

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateSolidBrush(color: u32) -> isize;
    fn DeleteObject(obj: isize) -> i32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn InvalidateRect(h: HWND, r: *const Rect, erase: i32) -> i32;
}

/// CHOOSECOLORW.
#[repr(C)]
struct ChooseColor {
    size: u32,
    owner: HWND,
    instance: isize,
    result: u32,
    custom: *mut u32,
    flags: u32,
    data: isize,
    hook: isize,
    template: *const u16,
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn ChooseColorW(c: *mut ChooseColor) -> i32;
}

const CC_RGBINIT: u32 = 0x1;
const CC_FULLOPEN: u32 = 0x2;
const WM_CTLCOLORSTATIC: u32 = 0x0138;
/// Cells in the Custom colour dialog's gradient preview.
const CC_STRIP: usize = 40;

/// The Custom colour dialog's working state.
#[derive(Default)]
struct CustomColor {
    /// Every row's colour (rows past `count` keep theirs for later).
    stops: [u32; screensaver::CUSTOM_STOPS_MAX],
    count: usize,
    /// The colour picker's own 16 custom colours (kept while the dialog runs).
    picker: [u32; 16],
    /// Brushes painting the swatches and the preview: (COLORREF, brush).
    brushes: Vec<(u32, isize)>,
    /// The main dialog (its Colour drop-down).
    main: HWND,
}

thread_local! {
    static CC: RefCell<CustomColor> = RefCell::new(CustomColor::default());
}

/// 0xRRGGBB as a Win32 COLORREF (0x00BBGGRR), and back.
fn colorref(c: u32) -> u32 {
    (c & 0xff) << 16 | (c & 0xff00) | (c >> 16) & 0xff
}

/// A brush of colour `c` (0xRRGGBB), made once per colour while the dialog runs.
fn brush(c: u32) -> isize {
    let cr = colorref(c);
    CC.with(|cc| {
        let mut cc = cc.borrow_mut();
        if let Some(&(_, b)) = cc.brushes.iter().find(|(k, _)| *k == cr) {
            return b;
        }
        // SAFETY: plain GDI call; the brush is deleted when the dialog closes.
        let b = unsafe { CreateSolidBrush(cr) };
        cc.brushes.push((cr, b));
        b
    })
}

/// The gradient being made, as the renderer will sample it.
fn cc_gradient() -> crate::color::Gradient {
    let (stops, n) = CC.with(|cc| (cc.borrow().stops, cc.borrow().count));
    crate::color::Gradient::from_stops(&stops[..n.clamp(2, stops.len())])
}

/// The Custom colour dialog: colour count, a row per colour (swatch, hex,
/// Pick), generators and presets on the right, the preview strip, and
/// what to use it for.
fn custom_color_template() -> (Vec<u32>, usize) {
    let rows = screensaver::CUSTOM_STOPS_MAX as i16;
    let top = 44;
    let strip_y = top + rows * 16 + 6;
    let cy = strip_y + 64;
    let mut t = Template::new("Custom colour", 330, cy);
    t.item(
        0,
        (10, 6, 310, 18),
        ID_STATIC,
        STATIC,
        "A gradient of your own, darkest first: the solids and background are coloured along it. Type #rrggbb, Pick a colour, or generate one.",
    );
    t.item(0, (10, 28, 40, 10), ID_STATIC, STATIC, "Colours:");
    t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (52, 26, 40, 120), ID_CC_COUNT as u16, COMBOBOX, "");
    for k in 0..rows {
        let y = top + k * 16;
        let k = k as i32;
        // an empty static painted in the stop's colour (WM_CTLCOLORSTATIC)
        t.item(SS_NOTIFY | WS_BORDER, (10, y, 26, 12), (ID_CC_SWATCH + k) as u16, STATIC, "");
        t.item(ES_AUTOHSCROLL | WS_BORDER | WS_TABSTOP, (40, y, 52, 12), (ID_CC_HEX + k) as u16, EDIT, "");
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (96, y, 40, 12), (ID_CC_PICK + k) as u16, BUTTON, "Pick...");
    }
    t.item(0, (160, 28, 160, 10), ID_STATIC, STATIC, "Generate from colour 1:");
    for (k, how) in screensaver::Harmony::ALL.iter().enumerate() {
        let (x, y) = (160 + (k % 2) as i16 * 82, top + (k / 2) as i16 * 18);
        t.item(BS_PUSHBUTTON | WS_TABSTOP, (x, y, 78, 14), (ID_CC_GEN + k as i32) as u16, BUTTON, how.label());
    }
    let gy = top + 3 * 18;
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (242, gy - 18, 78, 14), (ID_CC_GEN + 5) as u16, BUTTON, "Re&verse");
    t.item(0, (160, gy + 8, 160, 10), ID_STATIC, STATIC, "Start from a preset:");
    t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (160, gy + 20, 112, 160), ID_CC_PRESET as u16, COMBOBOX, "");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (276, gy + 20, 44, 13), ID_CC_LOAD as u16, BUTTON, "L&oad");
    // the preview: the gradient sampled in cells
    let w = 310 / CC_STRIP as i16;
    for i in 0..CC_STRIP as i16 {
        t.item(0, (10 + i * w, strip_y, w, 14), (ID_CC_STRIP + i as i32) as u16, STATIC, "");
    }
    let uy = strip_y + 20;
    t.item(0, (10, uy + 1, 36, 10), ID_STATIC, STATIC, "Use for:");
    t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (48, uy, 90, 10), ID_CC_USE_SOLIDS as u16, BUTTON, "&Solids (Colour)");
    t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (140, uy, 90, 10), ID_CC_USE_BG as u16, BUTTON, "&Background");
    t.item(0, (10, uy + 13, 200, 20), ID_CC_NOTE as u16, STATIC, "");
    t.item(BS_DEFPUSHBUTTON | WS_TABSTOP, (210, cy - 20, 55, 14), IDOK as u16, BUTTON, "OK");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (268, cy - 20, 55, 14), IDCANCEL as u16, BUTTON, "Cancel");
    let n = t.count();
    (t.finish(), n)
}

/// Show the working stops in the dialog: the count, each row's hex text
/// (unused rows greyed out) and the swatches and preview repainted.
unsafe fn cc_show(h: HWND, with_text: bool) {
    let (stops, n) = CC.with(|cc| (cc.borrow().stops, cc.borrow().count));
    // SAFETY: control ids from the custom colour template.
    unsafe {
        SendDlgItemMessageW(h, ID_CC_COUNT, CB_SETCURSEL, n - 2, 0);
        for (k, c) in stops.iter().enumerate() {
            let k32 = k as i32;
            if with_text {
                SetDlgItemTextW(h, ID_CC_HEX + k32, wide(&format!("#{c:06x}")).as_ptr());
            }
            let on = (k < n) as i32;
            for id in [ID_CC_HEX, ID_CC_PICK, ID_CC_SWATCH] {
                EnableWindow(GetDlgItem(h, id + k32), on);
            }
            InvalidateRect(GetDlgItem(h, ID_CC_SWATCH + k32), std::ptr::null(), 1);
        }
        for i in 0..CC_STRIP as i32 {
            InvalidateRect(GetDlgItem(h, ID_CC_STRIP + i), std::ptr::null(), 1);
        }
    }
}

/// Note under the Use for boxes: what a Random start means for them.
unsafe fn cc_note(h: HWND) {
    let random = UI.with(|u| u.borrow().random_look);
    let text = if random {
        "Random start is on: each run picks its own colours, so this gradient shows only once it is off."
    } else {
        ""
    };
    // SAFETY: control id from the custom colour template.
    unsafe { SetDlgItemTextW(h, ID_CC_NOTE, wide(text).as_ptr()) };
}

/// # Safety
/// Called by the dialog manager with a valid dialog window handle.
unsafe extern "system" fn custom_color_dialog(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY (whole fn): `h` is our dialog; control ids come from our template.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                for n in 2..=screensaver::CUSTOM_STOPS_MAX {
                    SendDlgItemMessageW(h, ID_CC_COUNT, CB_ADDSTRING, 0, wide(&n.to_string()).as_ptr() as isize);
                }
                for (id, _, _) in crate::color::PRESETS {
                    SendDlgItemMessageW(h, ID_CC_PRESET, CB_ADDSTRING, 0, wide(&capitalise(id)).as_ptr() as isize);
                }
                SendDlgItemMessageW(h, ID_CC_PRESET, CB_SETCURSEL, 0, 0);
                for k in 0..screensaver::CUSTOM_STOPS_MAX as i32 {
                    SendDlgItemMessageW(h, ID_CC_HEX + k, EM_SETLIMITTEXT, 7, 0);
                }
                let main = CC.with(|cc| cc.borrow().main);
                let colour_custom = general_choices()
                    .iter()
                    .position(|c| c.key == "color")
                    .is_some_and(|i| get_choice(main, ID_COMBO + i as i32, &general_choices()[i]) == screensaver::CUSTOM);
                let bg_custom = UI.with(|u| u.borrow().panel_values.iter().any(|(k, v)| *k == "bg_color" && v == screensaver::CUSTOM));
                CheckDlgButton(h, ID_CC_USE_SOLIDS, colour_custom as u32);
                CheckDlgButton(h, ID_CC_USE_BG, bg_custom as u32);
                cc_show(h, true);
                cc_note(h);
                let mut tips: Vec<(i32, String)> = vec![
                    (ID_CC_COUNT, "How many colours the gradient has (2 to 8).".into()),
                    (ID_CC_LOAD, "Replace the colours with the chosen preset's.".into()),
                    (ID_CC_PRESET, "A built-in gradient to start from (Load).".into()),
                    (ID_CC_USE_SOLIDS, "Colour the solids with this gradient (sets Colour to Custom).".into()),
                    (ID_CC_USE_BG, "Colour the floor and sky with this gradient (sets Background colour to Custom).".into()),
                    (ID_CC_GEN + 5, "Turn the gradient round: the brightest colour first.".into()),
                ];
                let gen_tips = [
                    "Random hues, dark to light.",
                    "Hues next to colour 1's, dark to light.",
                    "From colour 1's hue across the colour wheel to its opposite, dark to light.",
                    "Colour 1's hue and the two a third of the wheel away, dark to light.",
                    "Colour 1's own shades: from near black through it to near white.",
                ];
                tips.extend(gen_tips.iter().enumerate().map(|(k, t)| (ID_CC_GEN + k as i32, t.to_string())));
                for k in 0..screensaver::CUSTOM_STOPS_MAX as i32 {
                    tips.push((ID_CC_HEX + k, "This colour as #rrggbb (or #rgb).".into()));
                    tips.push((ID_CC_PICK + k, "Choose this colour in the colour picker.".into()));
                    tips.push((ID_CC_SWATCH + k, "This colour; click it to choose another.".into()));
                }
                add_tips(h, &tips);
                1
            }
            WM_CTLCOLORSTATIC => {
                let id = GetDlgCtrlID(l as HWND);
                let (stops, n) = CC.with(|cc| (cc.borrow().stops, cc.borrow().count));
                let c = if (ID_CC_SWATCH..ID_CC_SWATCH + n as i32).contains(&id) {
                    Some(stops[(id - ID_CC_SWATCH) as usize])
                } else if (ID_CC_STRIP..ID_CC_STRIP + CC_STRIP as i32).contains(&id) {
                    let t = (id - ID_CC_STRIP) as f32 / (CC_STRIP - 1) as f32;
                    Some(cc_gradient().sample(t, 1.0))
                } else {
                    None
                };
                match c {
                    Some(c) => brush(c),
                    None => 0,
                }
            }
            WM_DESTROY => {
                CC.with(|cc| {
                    for (_, b) in cc.borrow_mut().brushes.drain(..) {
                        DeleteObject(b);
                    }
                });
                0
            }
            WM_COMMAND => {
                let (id, code) = ((w & 0xFFFF) as i32, (w >> 16) & 0xFFFF);
                let max = screensaver::CUSTOM_STOPS_MAX as i32;
                match id {
                    ID_CC_COUNT if code == CBN_SELCHANGE => {
                        let n = SendDlgItemMessageW(h, ID_CC_COUNT, CB_GETCURSEL, 0, 0).max(0) as usize + 2;
                        CC.with(|cc| cc.borrow_mut().count = n.min(max as usize));
                        cc_show(h, false);
                        1
                    }
                    _ if (ID_CC_HEX..ID_CC_HEX + max).contains(&id) && code == EN_CHANGE => {
                        if let Some(c) = screensaver::parse_hex_color(&dlg_text(h, id)) {
                            CC.with(|cc| cc.borrow_mut().stops[(id - ID_CC_HEX) as usize] = c);
                            cc_show(h, false);
                        }
                        1
                    }
                    _ if ((ID_CC_PICK..ID_CC_PICK + max).contains(&id) || (ID_CC_SWATCH..ID_CC_SWATCH + max).contains(&id))
                        && code == BN_CLICKED =>
                    {
                        let k = if id >= ID_CC_PICK { id - ID_CC_PICK } else { id - ID_CC_SWATCH } as usize;
                        let mut picker = CC.with(|cc| cc.borrow().picker);
                        let mut cc = ChooseColor {
                            size: std::mem::size_of::<ChooseColor>() as u32,
                            owner: h,
                            instance: 0,
                            result: colorref(CC.with(|c| c.borrow().stops[k])),
                            custom: picker.as_mut_ptr(),
                            flags: CC_RGBINIT | CC_FULLOPEN,
                            data: 0,
                            hook: 0,
                            template: std::ptr::null(),
                        };
                        if ChooseColorW(&mut cc) != 0 {
                            // COLORREF back to 0xRRGGBB (the swap is its own inverse)
                            let c = colorref(cc.result);
                            CC.with(|s| {
                                let mut s = s.borrow_mut();
                                s.stops[k] = c;
                                s.picker = picker;
                            });
                            SetDlgItemTextW(h, ID_CC_HEX + k as i32, wide(&format!("#{c:06x}")).as_ptr());
                            cc_show(h, false);
                        }
                        1
                    }
                    _ if (ID_CC_GEN..ID_CC_GEN + 6).contains(&id) => {
                        CC.with(|cc| {
                            let mut cc = cc.borrow_mut();
                            let n = cc.count;
                            if id == ID_CC_GEN + 5 {
                                cc.stops[..n].reverse();
                            } else {
                                let how = screensaver::Harmony::ALL[(id - ID_CC_GEN) as usize];
                                let g = screensaver::generate_gradient(how, cc.stops[0], n, &mut fastrand::Rng::new());
                                cc.stops[..n].copy_from_slice(&g);
                            }
                        });
                        cc_show(h, true);
                        1
                    }
                    ID_CC_LOAD => {
                        let i = SendDlgItemMessageW(h, ID_CC_PRESET, CB_GETCURSEL, 0, 0).max(0) as usize;
                        if let Some((_, _, stops)) = crate::color::PRESETS.get(i) {
                            CC.with(|cc| {
                                let mut cc = cc.borrow_mut();
                                let n = stops.len().min(max as usize);
                                cc.stops[..n].copy_from_slice(&stops[..n]);
                                cc.count = n;
                            });
                            cc_show(h, true);
                        }
                        1
                    }
                    IDOK => {
                        // every used row must hold a colour
                        let n = CC.with(|cc| cc.borrow().count);
                        if let Some(k) = (0..n).find(|&k| screensaver::parse_hex_color(&dlg_text(h, ID_CC_HEX + k as i32)).is_none()) {
                            let why = format!("Colour {} is not a colour: type it as #rrggbb (e.g. #ff8800) or #rgb.", k + 1);
                            MessageBoxW(h, wide(&why).as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING);
                            return 1;
                        }
                        let (stops, main) = CC.with(|cc| (cc.borrow().stops[..n].to_vec(), cc.borrow().main));
                        let (solids, bg) = (IsDlgButtonChecked(h, ID_CC_USE_SOLIDS) == 1, IsDlgButtonChecked(h, ID_CC_USE_BG) == 1);
                        UI.with(|u| {
                            let mut u = u.borrow_mut();
                            u.panel_values.retain(|(k, _)| *k != screensaver::CUSTOM_GRADIENT_KEY);
                            u.panel_values.push((screensaver::CUSTOM_GRADIENT_KEY, screensaver::gradient_text(&stops)));
                            // the background colour: custom, or back to auto if it was
                            let was = u.panel_values.iter().any(|(k, v)| *k == "bg_color" && v == screensaver::CUSTOM);
                            if bg || was {
                                u.panel_values.retain(|(k, _)| *k != "bg_color");
                                u.panel_values.push(("bg_color", if bg { screensaver::CUSTOM } else { "auto" }.to_string()));
                            }
                        });
                        // the solids' colour in the main dialog: custom, or back to the default if it was
                        if let Some(i) = general_choices().iter().position(|c| c.key == "color") {
                            let c = &general_choices()[i];
                            let was = get_choice(main, ID_COMBO + i as i32, c) == screensaver::CUSTOM;
                            if solids || was {
                                let v = if solids { screensaver::CUSTOM.to_string() } else { ScrSettings::default().color };
                                set_choice(main, ID_COMBO + i as i32, ID_VALUE + i as i32, c, &v);
                            }
                        }
                        EndDialog(h, 1);
                        1
                    }
                    IDCANCEL => {
                        EndDialog(h, 0);
                        1
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}

/// A name capitalised for a drop-down: "inferno" → "Inferno".
fn capitalise(id: &str) -> String {
    let mut c = id.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// Open the Custom colour dialog over the main dialog `h`.
unsafe fn open_custom_color(h: HWND) {
    let stops = UI.with(|u| {
        let u = u.borrow();
        u.panel_values
            .iter()
            .find(|(k, _)| *k == screensaver::CUSTOM_GRADIENT_KEY)
            .and_then(|(_, v)| screensaver::parse_gradient(v))
            .unwrap_or_else(|| screensaver::CUSTOM_GRADIENT_DEFAULT.to_vec())
    });
    // SAFETY: control id from our template.
    let random = unsafe { IsDlgButtonChecked(h, ID_RANDOM) } == 1;
    UI.with(|u| u.borrow_mut().random_look = random);
    CC.with(|cc| {
        let mut cc = cc.borrow_mut();
        // unused rows start as the gradient's own colours further along
        let g = crate::color::Gradient::from_stops(&stops);
        for (k, s) in cc.stops.iter_mut().enumerate() {
            *s = stops.get(k).copied().unwrap_or_else(|| g.sample(k as f32 / 7.0, 1.0));
        }
        cc.count = stops.len();
        cc.main = h;
    });
    let (tpl, _) = custom_color_template();
    // SAFETY: a valid DWORD-aligned template; the procedure matches DLGPROC.
    let ok = unsafe { DialogBoxIndirectParamW(GetModuleHandleW(std::ptr::null()), tpl.as_ptr() as *const u16, h, Some(custom_color_dialog), 0) } == 1;
    if ok {
        tuning_label(h);
        status(h, "Custom colour changed (saved with OK).");
    }
}

// ------------------------------------------------------------------ metrics dialog

/// A floor pattern's name as the drop-down shows it.
fn pattern_name(p: Pattern) -> String {
    capitalise(p.id())
}

/// The Metrics button's text with nothing counted yet.
const METRICS_TEXT: &str = "M&etrics...";

/// The metrics every input drop-down offers: (key, shown text); `off` first.
const METRIC_CHOICES: [(&str, &str); 20] = [
    ("off", "Off"),
    ("cpu", "CPU"),
    ("ram", "RAM"),
    ("disk", "Disk"),
    ("net", "Network"),
    ("gpu", "GPU"),
    ("nic", "Adapter"),
    ("disk-dev", "Disk dev"),
    ("cpu-temp", "CPU temp"),
    ("gpu-temp", "GPU temp"),
    ("cpu-freq", "CPU freq"),
    ("gpu-freq", "GPU freq"),
    ("cpu-volt", "CPU volts"),
    ("gpu-volt", "GPU volts"),
    ("disk-temp", "Disk temp"),
    ("sound", "Sound"),
    ("sound-bass", "Sound bass"),
    ("sound-mid", "Sound mid"),
    ("sound-treble", "Sound treble"),
    ("sound-pitch", "Sound pitch"),
];

/// The channels each sound metric is offered on besides the Inputs
/// dialog's (others show when a solid already uses them).
const SOUND_CHOICE_CHANNELS: [SoundChannel; 2] = [SoundChannel::Ch(0), SoundChannel::Ch(1)];

/// This machine's disks, as `disk-dev:` and `disk-temp:` take them (the
/// mount point where there is one), and whether each has a temperature;
/// `None` until the background look started by [`configure`] is done.
static DISKS: std::sync::Mutex<Option<Vec<(String, bool)>>> = std::sync::Mutex::new(None);

/// Look up the disks in the background (asking the metrics daemon takes a
/// moment), for the Metrics dialog's drop-downs.
fn find_disks() {
    if DISKS.lock().is_ok_and(|d| d.is_some()) {
        return;
    }
    let _ = std::thread::Builder::new().name("platomon-disks".into()).spawn(|| {
        // a daemon just started reads the disks' temperatures a little
        // later: look again a few times while some disk has none
        for round in 0..4 {
            if round > 0 {
                std::thread::sleep(std::time::Duration::from_secs(8));
            }
            let found: Vec<(String, bool)> = crate::collector::probe()
                .map(|(_, catalog, sample)| {
                    let raw = crate::collector::wire::from_wire(&catalog, &sample.readings);
                    raw.disks.into_iter().map(|d| (d.alt.unwrap_or(d.name), d.temp.is_some())).collect()
                })
                .unwrap_or_default();
            if found.is_empty() && round > 0 {
                // (the daemon went away: keep what was found)
                break;
            }
            let done = found.is_empty() || found.iter().all(|d| d.1);
            if let Ok(mut d) = DISKS.lock() {
                // (a disk keeps a temperature once seen)
                let old = d.take().unwrap_or_default();
                *d = Some(found.into_iter().map(|(n, t)| (n.clone(), t || old.iter().any(|o| o.0 == n && o.1))).collect());
            }
            if done {
                break;
            }
        }
    });
}

/// Metrics dialog layout, dialog units: the rows' top and pitch, each
/// input column's left edge and pitch, the dialog's size.
const MET_TOP: i16 = 48;
const MET_ROW: i16 = 15;
const MET_IN_X: i16 = 136;
const MET_IN_W: i16 = 78;
/// The size column's explode box (after its delta box), which widens it by as much.
const MET_EXPLODE_X: i16 = MET_IN_X + 74;
const MET_EXPLODE_W: i16 = 14;
/// Input column `d`'s left edge (the size column is the wider).
const fn met_in_x(d: i16) -> i16 {
    MET_IN_X + d * MET_IN_W + if d > 0 { MET_EXPLODE_W } else { 0 }
}
/// The curvature column: slider, its value, then its input and Δ box.
const MET_CURVE_X: i16 = met_in_x(4);
const MET_CURVE_IN_X: i16 = MET_CURVE_X + 84;
/// The ± box, after the curvature input's Δ box.
const MET_BOTH_X: i16 = MET_CURVE_IN_X + 76;
/// The truncation column: slider, its value, its input and Δ box, its ± box.
const MET_TRUNC_X: i16 = MET_BOTH_X + 20;
const MET_TRUNC_IN_X: i16 = MET_TRUNC_X + 88;
const MET_INV_X: i16 = MET_TRUNC_IN_X + 76;
const MET_W: i16 = MET_INV_X + 18 + 6;

/// What the Metrics dialog edits: the solids, the delta period and Split CPU.
#[derive(Debug, Clone, PartialEq)]
struct MetricsEdit {
    solids: Vec<Binding>,
    period: u32,
    split_cpu: bool,
}

impl MetricsEdit {
    fn of(s: &ScrSettings) -> Self {
        Self { solids: s.solids.clone(), period: s.delta_period, split_cpu: s.split_cpu }
    }
}

/// The Metrics dialog's settings in the settings `values` (as the main
/// dialog keeps them): its solid keys in order, unparsable ones skipped.
fn metrics_edit_from(values: &[(&'static str, String)]) -> MetricsEdit {
    MetricsEdit::of(&settings_from(&values.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<Vec<_>>()))
}

/// The Metrics dialog: per row a check box, the shape, four inputs each
/// with its Δ box, and the curvature slider with its input and Δ box; the
/// delta period, Defaults and Split CPU below.
fn metrics_template() -> (Vec<u32>, usize) {
    let rows = screensaver::MAX_SOLIDS as i16;
    let cy = MET_TOP + rows * MET_ROW + 46;
    let mut t = Template::new("Metrics", MET_W, cy);
    t.item(
        0,
        (8, 6, MET_W - 16, 26),
        ID_STATIC,
        STATIC,
        "Up to 12 solids, each with the metrics that drive its size, spin, colour (with Colour by set to Load) and complexity (its shape), \
         its curvature (-10 dishes the faces in, +10 rounds it into a sphere) and its truncation (0 = none, 1 = every corner cut to the edges' \
         midpoints). With an input, curvature and truncation are none when it is idle and reach the slider's value at full load (\u{b1}: both \
         ways for curvature, inverted for truncation). Tick \u{394} to use a metric's change over the delta period instead of its value.",
    );
    let hy = MET_TOP - 12;
    t.item(0, (8, hy, 26, 10), ID_STATIC, STATIC, "Solid");
    t.item(0, (36, hy, 96, 10), ID_STATIC, STATIC, "Shape");
    for (d, drive) in Drive::ALL[..4].iter().enumerate() {
        t.item(0, (met_in_x(d as i16), hy, 58, 10), ID_STATIC, STATIC, drive.label());
        t.item(0, (met_in_x(d as i16) + 60, hy, 14, 10), ID_STATIC, STATIC, "\u{394}");
    }
    t.item(0, (MET_EXPLODE_X, hy, MET_EXPLODE_W, 10), ID_STATIC, STATIC, "\u{229b}");
    t.item(0, (MET_CURVE_X, hy, 82, 10), ID_STATIC, STATIC, "Curvature (-10 to +10)");
    t.item(0, (MET_CURVE_IN_X, hy, 58, 10), ID_STATIC, STATIC, "Curvature by");
    t.item(0, (MET_CURVE_IN_X + 60, hy, 14, 10), ID_STATIC, STATIC, "\u{394}");
    t.item(0, (MET_BOTH_X, hy, 14, 10), ID_STATIC, STATIC, "\u{b1}");
    t.item(0, (MET_TRUNC_X, hy, 86, 10), ID_STATIC, STATIC, "Truncation (0 to 1)");
    t.item(0, (MET_TRUNC_IN_X, hy, 58, 10), ID_STATIC, STATIC, "Truncation by");
    t.item(0, (MET_TRUNC_IN_X + 60, hy, 14, 10), ID_STATIC, STATIC, "\u{394}");
    t.item(0, (MET_INV_X, hy, 14, 10), ID_STATIC, STATIC, "\u{b1}");
    for k in 0..rows {
        let y = MET_TOP + k * MET_ROW;
        let k32 = k as i32;
        t.item(BS_AUTOCHECKBOX | WS_TABSTOP | WS_GROUP, (8, y + 1, 26, 10), (ID_MET_ON + k32) as u16, BUTTON, &(k + 1).to_string());
        t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (36, y, 96, 200), (ID_MET_SHAPE + k32) as u16, COMBOBOX, "");
        for d in 0..INS {
            let x = match d {
                0..4 => met_in_x(d as i16),
                4 => MET_CURVE_IN_X,
                _ => MET_TRUNC_IN_X,
            };
            let i = k32 * INS + d;
            if d == 4 {
                t.slider(TBS_NOTICKS, (MET_CURVE_X, y, 64, 12), ID_MET_CURVE + k32);
                t.item(0, (MET_CURVE_X + 66, y + 2, 16, 10), (ID_MET_CURVE_VAL + k32) as u16, STATIC, "0");
            }
            if d == 5 {
                t.slider(TBS_NOTICKS, (MET_TRUNC_X, y, 64, 12), ID_MET_TRUNC + k32);
                t.item(0, (MET_TRUNC_X + 66, y + 2, 20, 10), (ID_MET_TRUNC_VAL + k32) as u16, STATIC, "0");
            }
            t.item(CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, (x, y, 58, 160), (ID_MET_IN + i) as u16, COMBOBOX, "");
            t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (x + 60, y + 1, 14, 10), (ID_MET_DELTA + i) as u16, BUTTON, "");
            if d == 0 {
                t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (MET_EXPLODE_X, y + 1, MET_EXPLODE_W, 10), (ID_MET_EXPLODE + k32) as u16, BUTTON, "");
            }
            if d == 4 {
                t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (MET_BOTH_X, y + 1, 14, 10), (ID_MET_CURVE_BOTH + k32) as u16, BUTTON, "");
            }
            if d == 5 {
                t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (MET_INV_X, y + 1, 14, 10), (ID_MET_TRUNC_INV + k32) as u16, BUTTON, "");
            }
        }
    }
    let py = MET_TOP + rows * MET_ROW + 6;
    t.item(SS_NOTIFY, (8, py + 2, 62, 10), ID_STATIC, STATIC, "\u{394} period (s):");
    t.item(ES_NUMBER | ES_AUTOHSCROLL | WS_BORDER | WS_TABSTOP, (72, py, 32, 12), ID_MET_PERIOD as u16, EDIT, "");
    t.item(
        0,
        (110, py + 2, MET_W - 118, 10),
        ID_STATIC,
        STATIC,
        "\u{394} inputs compare with this many seconds ago (1 to 600).",
    );
    let by = cy - 20;
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (8, by, 76, 14), ID_MET_DEFAULTS as u16, BUTTON, "&Reset to defaults");
    t.item(BS_AUTOCHECKBOX | WS_TABSTOP, (92, by + 2, 110, 10), ID_MET_SPLIT as u16, BUTTON, "&Split CPU into cores");
    t.item(BS_DEFPUSHBUTTON | WS_TABSTOP, (MET_W - 122, by, 55, 14), IDOK as u16, BUTTON, "OK");
    t.item(BS_PUSHBUTTON | WS_TABSTOP, (MET_W - 62, by, 55, 14), IDCANCEL as u16, BUTTON, "Cancel");
    let n = t.count();
    (t.finish(), n)
}

/// A shape's name for the drop-down: "truncated-cube" → "Truncated cube".
fn shape_name(k: SolidKind) -> String {
    let s = k.id().replace('-', " ");
    let mut c = s.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// The metric drop-downs' options: the built-in ones, the sound metrics
/// on the left and right channels, each disk found, then any other named
/// instance (`nic:Ethernet 2`) the solids use.
fn metric_options(solids: &[Binding]) -> Vec<String> {
    let disks = DISKS.lock().ok().and_then(|d| d.clone()).unwrap_or_default();
    metric_options_with(solids, &disks)
}

fn metric_options_with(solids: &[Binding], disks: &[(String, bool)]) -> Vec<String> {
    let mut opts: Vec<String> = METRIC_CHOICES.iter().map(|(k, _)| k.to_string()).collect();
    for kind in MetricKind::ALL.into_iter().filter(|k| k.is_sound()) {
        opts.extend(SOUND_CHOICE_CHANNELS.iter().map(|c| format!("{}:{}", kind.id(), c.id())));
    }
    for (name, _) in disks {
        opts.push(MetricSpec { kind: MetricKind::DiskDev, instance: Some(name.clone()) }.key());
    }
    for (name, _) in disks.iter().filter(|d| d.1) {
        opts.push(MetricSpec { kind: MetricKind::DiskTemp, instance: Some(name.clone()) }.key());
    }
    for b in solids {
        for i in &b.inputs {
            if let Some(m) = &i.metric
                && !opts.contains(&m.key())
            {
                opts.push(m.key());
            }
        }
    }
    opts
}

/// A metric drop-down option's text: `nic:Ethernet 2` → `Adapter Ethernet 2`.
fn metric_text(key: &str) -> String {
    if let Some((_, t)) = METRIC_CHOICES.iter().find(|(k, _)| *k == key) {
        return t.to_string();
    }
    match key.split_once(':') {
        Some((kind, name)) if let Some(ch) = SoundChannel::parse(name) && MetricKind::from_id(kind).is_some_and(MetricKind::is_sound) => {
            let kind = METRIC_CHOICES.iter().find(|(k, _)| *k == kind).map_or(kind, |(_, t)| t);
            format!("{kind} ({})", ch.short())
        }
        Some((kind, name)) => {
            let kind = METRIC_CHOICES.iter().find(|(k, _)| *k == kind).map_or(kind, |(_, t)| t);
            format!("{kind} {name}")
        }
        None => key.to_string(),
    }
}

/// Show `e` in the open Metrics dialog (unused rows unticked, ready with
/// CPU on size, spin and colour).
unsafe fn metrics_fill(h: HWND, e: &MetricsEdit) {
    let (solids, period) = (&e.solids, e.period);
    let opts = UI.with(|u| u.borrow().metric_opts.clone());
    let spare = Binding::parse("auto|cpu").expect("built-in binding");
    // SAFETY: control ids from the metrics template.
    unsafe {
        for k in 0..screensaver::MAX_SOLIDS {
            let k32 = k as i32;
            let b = solids.get(k).unwrap_or(&spare);
            CheckDlgButton(h, ID_MET_ON + k32, (k < solids.len()) as u32);
            let (solid, truncation) = listed_shape(b);
            let shape = solid.and_then(|s| SolidKind::listed().position(|x| x == s)).map_or(0, |i| i + 1);
            SendDlgItemMessageW(h, ID_MET_SHAPE + k32, CB_SETCURSEL, shape, 0);
            set_curve(h, k32, b.curvature);
            CheckDlgButton(h, ID_MET_CURVE_BOTH + k32, b.curve_both as u32);
            set_trunc(h, k32, truncation);
            CheckDlgButton(h, ID_MET_TRUNC_INV + k32, b.trunc_invert as u32);
            CheckDlgButton(h, ID_MET_EXPLODE + k32, b.explode as u32);
            for (d, input) in b.inputs.iter().enumerate() {
                let i = k32 * INS + d as i32;
                let key = input.metric.as_ref().map_or_else(|| "off".to_string(), |m| m.key());
                input_show(h, ID_MET_IN + i, opts.iter().position(|o| *o == key).unwrap_or(0));
                CheckDlgButton(h, ID_MET_DELTA + i, input.delta as u32);
            }
        }
        SetDlgItemInt(h, ID_MET_PERIOD, period, 0);
        CheckDlgButton(h, ID_MET_SPLIT, e.split_cpu as u32);
        metrics_enable(h);
    }
}

// The Metrics dialog's 72 input drop-downs get their options when first
// used (focused or dropped down): filling all of them made it slow to open.
// Until then one holds only its choice. Each item's data is its option's
// place in `metric_opts`.

/// Input drop-down `id`'s choice: its option's place.
unsafe fn input_pick(h: HWND, id: i32) -> usize {
    // SAFETY: a control id from the metrics template.
    unsafe {
        let sel = SendDlgItemMessageW(h, id, CB_GETCURSEL, 0, 0);
        if sel < 0 { 0 } else { SendDlgItemMessageW(h, id, CB_GETITEMDATA, sel as usize, 0).max(0) as usize }
    }
}

/// Show option `pick` in input drop-down `id`.
unsafe fn input_show(h: HWND, id: i32, pick: usize) {
    let texts = UI.with(|u| u.borrow().metric_texts.clone());
    // SAFETY: a control id from the metrics template.
    unsafe {
        if SendDlgItemMessageW(h, id, CB_GETCOUNT, 0, 0) == texts.len() as isize {
            SendDlgItemMessageW(h, id, CB_SETCURSEL, pick, 0);
            return;
        }
        SendDlgItemMessageW(h, id, CB_RESETCONTENT, 0, 0);
        let text = texts.get(pick).map_or("", String::as_str);
        let at = SendDlgItemMessageW(h, id, CB_ADDSTRING, 0, wide(text).as_ptr() as isize);
        if at >= 0 {
            SendDlgItemMessageW(h, id, CB_SETITEMDATA, at as usize, pick as isize);
            SendDlgItemMessageW(h, id, CB_SETCURSEL, at as usize, 0);
        }
    }
}

/// Give input drop-down `id` all its options (once), keeping its choice.
unsafe fn input_fill(h: HWND, id: i32) {
    let texts = UI.with(|u| u.borrow().metric_texts.clone());
    // SAFETY: a control id from the metrics template.
    unsafe {
        if SendDlgItemMessageW(h, id, CB_GETCOUNT, 0, 0) == texts.len() as isize {
            return;
        }
        let pick = input_pick(h, id);
        let ctl = GetDlgItem(h, id);
        fill_quietly(ctl, || {
            SendMessageW(ctl, CB_RESETCONTENT, 0, 0);
            for (i, t) in texts.iter().enumerate() {
                let at = SendMessageW(ctl, CB_ADDSTRING, 0, wide(t).as_ptr() as isize);
                if at >= 0 {
                    SendMessageW(ctl, CB_SETITEMDATA, at as usize, i as isize);
                }
            }
        });
        SendMessageW(ctl, CB_SETCURSEL, pick, 0);
        InvalidateRect(ctl, std::ptr::null(), 1);
    }
}

/// Run `f` (adding a drop-down's items) with control `ctl` not redrawing:
/// with its scroll bar redrawn for each item, filling takes three times
/// as long.
unsafe fn fill_quietly(ctl: HWND, f: impl FnOnce()) {
    // SAFETY: a control of ours.
    unsafe {
        SendMessageW(ctl, WM_SETREDRAW, 0, 0);
        f();
        SendMessageW(ctl, WM_SETREDRAW, 1, 0);
    }
}

/// The curvature sliders' half range (0..=20 for -10..=10).
const CURVE_MAX: isize = 10;

/// Show `c` on row `k`'s curvature slider and its value.
unsafe fn set_curve(h: HWND, k: i32, c: f32) {
    let pos = (c.round() as isize).clamp(-CURVE_MAX, CURVE_MAX) + CURVE_MAX;
    // SAFETY: control ids from the metrics template.
    unsafe {
        SendDlgItemMessageW(h, ID_MET_CURVE + k, TBM_SETPOS, 1, pos);
        SetDlgItemTextW(h, ID_MET_CURVE_VAL + k, wide(&curve_label(pos - CURVE_MAX)).as_ptr());
    }
}

/// Row `k`'s curvature slider's value.
unsafe fn get_curve(h: HWND, k: i32) -> f32 {
    // SAFETY: a control id from the metrics template.
    (unsafe { SendDlgItemMessageW(h, ID_MET_CURVE + k, TBM_GETPOS, 0, 0) }.clamp(0, 2 * CURVE_MAX) - CURVE_MAX) as f32
}

/// A curvature slider's value as shown beside it: `+4`, `0`, `-10`.
fn curve_label(v: isize) -> String {
    if v > 0 { format!("+{v}") } else { v.to_string() }
}

/// The truncation sliders' steps (0..=100 for 0..=1).
const TRUNC_STEPS: isize = 100;

/// A solid's shape and truncation as the drop-down shows them: a truncated
/// solid (not listed) is its parent at the truncation that makes it, unless
/// the solid sets a truncation of its own.
fn listed_shape(b: &Binding) -> (Option<SolidKind>, f32) {
    match b.solid.and_then(SolidKind::truncation_of) {
        Some((parent, t)) if b.truncation == 0.0 && b.inputs[5].metric.is_none() => (Some(parent), t),
        Some((parent, _)) => (Some(parent), b.truncation),
        None => (b.solid, b.truncation),
    }
}

/// Show `t` on row `k`'s truncation slider and its value.
unsafe fn set_trunc(h: HWND, k: i32, t: f32) {
    let pos = ((t * TRUNC_STEPS as f32).round() as isize).clamp(0, TRUNC_STEPS);
    // SAFETY: control ids from the metrics template.
    unsafe {
        SendDlgItemMessageW(h, ID_MET_TRUNC + k, TBM_SETPOS, 1, pos);
        SetDlgItemTextW(h, ID_MET_TRUNC_VAL + k, wide(&trunc_label(pos)).as_ptr());
    }
}

/// Row `k`'s truncation slider's value.
unsafe fn get_trunc(h: HWND, k: i32) -> f32 {
    // SAFETY: a control id from the metrics template.
    (unsafe { SendDlgItemMessageW(h, ID_MET_TRUNC + k, TBM_GETPOS, 0, 0) }.clamp(0, TRUNC_STEPS)) as f32 / TRUNC_STEPS as f32
}

/// A truncation slider's value as shown beside it: `0`, `0.35`, `1`.
fn trunc_label(pos: isize) -> String {
    crate::drive::truncation_text(pos as f32 / TRUNC_STEPS as f32)
}

/// Grey out unticked rows, and Δ (and ±) boxes whose input is off.
unsafe fn metrics_enable(h: HWND) {
    // SAFETY: control ids from the metrics template.
    unsafe {
        for k in 0..screensaver::MAX_SOLIDS as i32 {
            let on = IsDlgButtonChecked(h, ID_MET_ON + k) == 1;
            EnableWindow(GetDlgItem(h, ID_MET_SHAPE + k), on as i32);
            EnableWindow(GetDlgItem(h, ID_MET_CURVE + k), on as i32);
            EnableWindow(GetDlgItem(h, ID_MET_CURVE_VAL + k), on as i32);
            EnableWindow(GetDlgItem(h, ID_MET_TRUNC + k), on as i32);
            EnableWindow(GetDlgItem(h, ID_MET_TRUNC_VAL + k), on as i32);
            for d in 0..INS {
                let i = k * INS + d;
                EnableWindow(GetDlgItem(h, ID_MET_IN + i), on as i32);
                let set = input_pick(h, ID_MET_IN + i) > 0;
                EnableWindow(GetDlgItem(h, ID_MET_DELTA + i), (on && set) as i32);
                if d == 0 {
                    // explode only means something with a size input
                    EnableWindow(GetDlgItem(h, ID_MET_EXPLODE + k), (on && set) as i32);
                }
                if d == 4 {
                    // ± only means something with a curvature input
                    EnableWindow(GetDlgItem(h, ID_MET_CURVE_BOTH + k), (on && set) as i32);
                }
                if d == 5 {
                    // ± (inverted) only means something with a truncation input
                    EnableWindow(GetDlgItem(h, ID_MET_TRUNC_INV + k), (on && set) as i32);
                }
            }
        }
    }
}

/// The ticked rows as solids (with the period and Split CPU), or why they
/// can't be used.
unsafe fn metrics_take(h: HWND) -> Result<MetricsEdit, String> {
    let opts = UI.with(|u| u.borrow().metric_opts.clone());
    let mut solids = Vec::new();
    // SAFETY: control ids from the metrics template; `ok` is a valid out pointer.
    unsafe {
        for k in 0..screensaver::MAX_SOLIDS as i32 {
            if IsDlgButtonChecked(h, ID_MET_ON + k) != 1 {
                continue;
            }
            let shape = SendDlgItemMessageW(h, ID_MET_SHAPE + k, CB_GETCURSEL, 0, 0);
            let solid = (shape > 0).then(|| SolidKind::listed().nth(shape as usize - 1)).flatten();
            let mut inputs: [Input; INPUTS] = Default::default();
            for (d, input) in inputs.iter_mut().enumerate() {
                let i = k * INS + d as i32;
                let sel = input_pick(h, ID_MET_IN + i);
                let key = opts.get(sel).map_or("off", String::as_str);
                let delta = key != "off" && IsDlgButtonChecked(h, ID_MET_DELTA + i) == 1;
                *input = Input::parse(key).map_err(|e| format!("Solid {}: {e}", k + 1))?;
                input.delta = delta;
            }
            if inputs.iter().all(|i| i.metric.is_none()) {
                return Err(format!("Solid {} has every input off: give it at least one metric, or untick it.", k + 1));
            }
            let curve_both = inputs[4].metric.is_some() && IsDlgButtonChecked(h, ID_MET_CURVE_BOTH + k) == 1;
            let trunc_invert = inputs[5].metric.is_some() && IsDlgButtonChecked(h, ID_MET_TRUNC_INV + k) == 1;
            let explode = inputs[0].metric.is_some() && IsDlgButtonChecked(h, ID_MET_EXPLODE + k) == 1;
            solids.push(Binding { solid, inputs, curvature: get_curve(h, k), curve_both, truncation: get_trunc(h, k), trunc_invert, explode });
        }
        if solids.is_empty() {
            return Err("Tick at least one solid.".into());
        }
        let mut ok = 0;
        let period = GetDlgItemInt(h, ID_MET_PERIOD, &mut ok, 0);
        let (lo, hi) = (screensaver::DELTA_PERIOD_RANGE.0 as u32, screensaver::DELTA_PERIOD_RANGE.1 as u32);
        if ok == 0 || !(lo..=hi).contains(&period) {
            return Err(format!("The \u{394} period must be a whole number of seconds from {lo} to {hi}."));
        }
        Ok(MetricsEdit { solids, period, split_cpu: IsDlgButtonChecked(h, ID_MET_SPLIT) == 1 })
    }
}

/// # Safety
/// Called by the dialog manager with a valid dialog window handle.
unsafe extern "system" fn metrics_dialog(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    // SAFETY (whole fn): `h` is our dialog; control ids come from our template.
    unsafe {
        match msg {
            WM_INITDIALOG => {
                let edit = metrics_edit_from(&UI.with(|u| u.borrow().panel_values.clone()));
                let opts = metric_options(&edit.solids);
                let values = UI.with(|u| u.borrow().panel_values.clone());
                // (a metric the Inputs dialog has off says so)
                let text = |key: &str| {
                    let off = MetricSpec::parse(key).is_ok_and(|m| switched_off(&values, m.kind));
                    format!("{}{}", metric_text(key), if off { " (off)" } else { "" })
                };
                let shapes: Vec<Vec<u16>> =
                    std::iter::once("Auto".to_string()).chain(SolidKind::listed().map(shape_name)).map(|s| wide(&s)).collect();
                for k in 0..screensaver::MAX_SOLIDS as i32 {
                    let shape = GetDlgItem(h, ID_MET_SHAPE + k);
                    fill_quietly(shape, || {
                        for s in &shapes {
                            SendMessageW(shape, CB_ADDSTRING, 0, s.as_ptr() as isize);
                        }
                    });
                    SendMessageW(shape, CB_SETDROPPEDWIDTH, 200, 0);
                    SendDlgItemMessageW(h, ID_MET_CURVE + k, TBM_SETRANGE, 1, (2 * CURVE_MAX) << 16);
                    SendDlgItemMessageW(h, ID_MET_TRUNC + k, TBM_SETRANGE, 1, TRUNC_STEPS << 16);
                    SendDlgItemMessageW(h, ID_MET_TRUNC + k, TBM_SETPAGESIZE, 0, 5);
                    for d in 0..INS {
                        // (the options come when it is first used: input_fill)
                        SendDlgItemMessageW(h, ID_MET_IN + k * INS + d, CB_SETDROPPEDWIDTH, 140, 0);
                    }
                }
                let texts = opts.iter().map(|o| text(o)).collect();
                UI.with(|u| {
                    let mut u = u.borrow_mut();
                    u.metric_opts = opts;
                    u.metric_texts = texts;
                });
                metrics_fill(h, &edit);
                let mut tips: Vec<(i32, String)> = Vec::new();
                for k in 0..screensaver::MAX_SOLIDS as i32 {
                    tips.push((ID_MET_ON + k, help("metric_on").into()));
                    tips.push((ID_MET_SHAPE + k, help("metric_shape").into()));
                    tips.push((ID_MET_CURVE + k, help("metric_curvature").into()));
                    tips.push((ID_MET_CURVE_BOTH + k, help("metric_curvature_both").into()));
                    tips.push((ID_MET_TRUNC + k, help("metric_truncation").into()));
                    tips.push((ID_MET_TRUNC_INV + k, help("metric_truncation_invert").into()));
                    tips.push((ID_MET_EXPLODE + k, "solids explode beyond range".into()));
                    let inputs = ["metric_size", "metric_spin", "metric_colour", "metric_complexity", "metric_curvature_input", "metric_truncation_input"];
                    for (d, key) in inputs.iter().enumerate() {
                        let i = k * INS + d as i32;
                        tips.push((ID_MET_IN + i, help(key).into()));
                        tips.push((ID_MET_DELTA + i, help("metric_delta").into()));
                    }
                }
                tips.push((ID_MET_PERIOD, help("delta_period").into()));
                tips.push((ID_MET_SPLIT, help("split_cpu").into()));
                tips.push((ID_MET_DEFAULTS, "Fill all 12 rows with the default solids: the 12 simplest shapes in order of complexity, each with its own component (CPU, RAM, GPU, disk, network, CPU and GPU temperature, frequency and voltage, disk temperature) driving its size, spin, colour, curvature and truncation, complexity off. OK keeps them; Cancel leaves your solids as they were.".into()));
                tips.push((IDOK, "Keep these solids (saved with OK in the main dialog).".into()));
                tips.push((IDCANCEL, "Discard changes to the solids.".into()));
                add_tips(h, &tips);
                1
            }
            WM_HSCROLL => {
                // a curvature or truncation slider moved: show its value
                let id = GetDlgCtrlID(l as HWND);
                let rows = 0..screensaver::MAX_SOLIDS as i32;
                if rows.contains(&(id - ID_MET_CURVE)) {
                    set_curve(h, id - ID_MET_CURVE, get_curve(h, id - ID_MET_CURVE));
                } else if rows.contains(&(id - ID_MET_TRUNC)) {
                    set_trunc(h, id - ID_MET_TRUNC, get_trunc(h, id - ID_MET_TRUNC));
                }
                metrics_live(h);
                0
            }
            WM_COMMAND => {
                let (id, code) = ((w & 0xFFFF) as i32, (w >> 16) & 0xFFFF);
                match id {
                    IDOK => {
                        match metrics_take(h) {
                            Ok(e) => {
                                UI.with(|u| {
                                    let mut u = u.borrow_mut();
                                    let mine = |k: &str| {
                                        screensaver::SOLID_KEYS.contains(&k) || k == screensaver::DELTA_PERIOD_KEY || k == screensaver::SPLIT_CPU_KEY
                                    };
                                    u.panel_values.retain(|(k, _)| !mine(k));
                                    for (key, b) in screensaver::SOLID_KEYS.iter().zip(&e.solids) {
                                        u.panel_values.push((key, b.text()));
                                    }
                                    u.panel_values.push((screensaver::DELTA_PERIOD_KEY, e.period.to_string()));
                                    u.panel_values.push((screensaver::SPLIT_CPU_KEY, if e.split_cpu { "on" } else { "off" }.into()));
                                });
                                EndDialog(h, 1);
                            }
                            Err(e) => {
                                MessageBoxW(h, wide(&e).as_ptr(), wide("platomon").as_ptr(), MB_ICONWARNING);
                            }
                        }
                        1
                    }
                    IDCANCEL => {
                        EndDialog(h, 0);
                        1
                    }
                    ID_MET_DEFAULTS => {
                        metrics_fill(h, &MetricsEdit::of(&ScrSettings::default()));
                        metrics_live(h);
                        1
                    }
                    _ if (ID_MET_ON..ID_MET_ON + screensaver::MAX_SOLIDS as i32).contains(&id) && code == BN_CLICKED => {
                        metrics_enable(h);
                        metrics_live(h);
                        1
                    }
                    _ if (ID_MET_IN..ID_MET_IN + INS * screensaver::MAX_SOLIDS as i32).contains(&id)
                        && matches!(code, CBN_SETFOCUS | CBN_DROPDOWN) =>
                    {
                        input_fill(h, id);
                        0
                    }
                    _ if (ID_MET_IN..ID_MET_IN + INS * screensaver::MAX_SOLIDS as i32).contains(&id) && code == CBN_SELCHANGE => {
                        metrics_enable(h);
                        metrics_live(h);
                        1
                    }
                    // any other edit (a shape, a Δ or ± box, Split CPU, the period)
                    _ if matches!(code, BN_CLICKED | CBN_SELCHANGE | EN_CHANGE) => {
                        metrics_live(h);
                        0
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }
}

/// Send the open Metrics dialog `h`'s edits to a running preview as they
/// are made (while they can be used: every ticked solid has an input).
unsafe fn metrics_live(h: HWND) {
    // SAFETY: `h` is the Metrics dialog.
    let Ok(e) = (unsafe { metrics_take(h) }) else { return };
    let main = UI.with(|u| {
        let mut u = u.borrow_mut();
        u.metrics_edit = Some(e);
        u.main
    });
    if main != 0 {
        // SAFETY: the main dialog, open under this one.
        unsafe { sync_preview(main) };
    }
}

/// Open the Metrics dialog over the main dialog `h`; OK keeps its solids.
unsafe fn open_metrics(h: HWND) {
    let (tpl, _) = metrics_template();
    // SAFETY: a valid DWORD-aligned template; the procedure matches DLGPROC.
    let ok = unsafe { DialogBoxIndirectParamW(GetModuleHandleW(std::ptr::null()), tpl.as_ptr() as *const u16, h, Some(metrics_dialog), 0) } == 1;
    if ok {
        tuning_label(h);
        status(h, "Metrics changed (saved with OK).");
    }
    // (the preview showed the edits live: it keeps them, or goes back)
    UI.with(|u| u.borrow_mut().metrics_edit = None);
    // SAFETY: `h` is our dialog.
    unsafe { sync_preview(h) };
}

/// Show the configuration dialog (owned by `owner`, 0 = none). Returns true
/// when the user saved the settings.
pub fn configure(owner: isize) -> bool {
    let prefs = load_prefs();
    let log = load_log(&prefs);
    let tpl = build_template();
    find_disks();
    UI.with(|u| *u.borrow_mut() = Ui { log, prefs, ..Ui::default() });
    let icc = InitCommonControls { size: std::mem::size_of::<InitCommonControls>() as u32, icc: ICC_BAR_CLASSES | ICC_TAB_CLASSES };
    // SAFETY: a valid DWORD-aligned template; the procedure matches DLGPROC;
    // `icc` is a valid INITCOMMONCONTROLSEX.
    unsafe {
        InitCommonControlsEx(&icc);
        DialogBoxIndirectParamW(
            GetModuleHandleW(std::ptr::null()),
            tpl.as_ptr() as *const u16,
            owner,
            Some(ScreenSaverConfigureDialog),
            0,
        ) == 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_choices_offer_sound_channels_and_each_disk() {
        let solids = vec![Binding::parse("auto|sound-mid:rear-left|nic:Ethernet 2").unwrap()];
        let disks = vec![("C:\\".to_string(), true), ("PhysicalDrive1".to_string(), false)];
        let o = metric_options_with(&solids, &disks);
        for k in ["sound", "sound-pitch", "sound-bass:left", "sound-treble:right", "disk-dev:C:\\", "disk-dev:PhysicalDrive1", "disk-temp:C:\\"] {
            assert!(o.iter().any(|x| x == k), "{k} in {o:?}");
        }
        assert!(!o.iter().any(|x| x == "disk-temp:PhysicalDrive1"), "no temperature, no choice");
        // what solids use stays offered, once
        assert_eq!(o.iter().filter(|x| *x == "sound-mid:rear-left").count(), 1);
        assert_eq!(o.iter().filter(|x| *x == "nic:Ethernet 2").count(), 1);
        // every option reads back as itself
        for k in &o[1..] {
            assert_eq!(&MetricSpec::parse(k).unwrap().key(), k);
        }
        assert_eq!(metric_text("sound-bass:left"), "Sound bass (L)");
        assert_eq!(metric_text("sound-mid:rear-left"), "Sound mid (RL)");
        assert_eq!(metric_text("disk-dev:C:\\"), "Disk dev C:\\");
        assert_eq!(metric_text("sound"), "Sound");
        // the Inputs dialog's Sound switch covers its parts
        let off = vec![("use_sound", "off".to_string())];
        assert!(switched_off(&off, MetricKind::SoundTreble) && !switched_off(&off, MetricKind::Cpu));
    }

    fn header(t: &[u32]) -> (u32, usize, i16) {
        let w: Vec<u16> = t.iter().flat_map(|d| [*d as u16, (*d >> 16) as u16]).collect();
        (w[0] as u32 | (w[1] as u32) << 16, w[4] as usize, w[8] as i16)
    }

    #[test]
    fn reset_all_puts_every_panel_back_without_a_nested_borrow() {
        let defaults = ScrSettings::default().to_pairs();
        for p in PANELS {
            let tunables = panel_tunables(p);
            let choices = panel_choices(p);
            UI.with(|u| {
                let mut u = u.borrow_mut();
                u.modes.pattern = Some(Pattern::Polka);
                u.tuning_edit = tunables.iter().map(|t| (t.key, t.value_at(1))).collect();
                u.tuning_edit.push(("not_on_this_panel", 1.0));
                u.panel_edit = choices.iter().map(|c| (c.key, "changed".to_string())).collect();
            });
            reset_panel_edit(p); // panicked here (RefCell already borrowed) before the fix
            let shown_t = shown_tunables(p);
            let shown_c = shown_choices(p);
            UI.with(|u| {
                let u = u.borrow();
                assert!(u.tuning_edit.iter().all(|(k, _)| !shown_t.iter().any(|t| t.key == *k)), "{p:?} sliders back to auto");
                assert!(u.tuning_edit.iter().any(|(k, _)| *k == "not_on_this_panel"), "other dialogs' sliders kept");
                for c in &shown_c {
                    let v = u.panel_edit.iter().find(|(k, _)| *k == c.key).map(|(_, v)| v.as_str());
                    assert_eq!(v, defaults.iter().find(|(k, _)| *k == c.key).map(|(_, v)| v.as_str()), "{p:?} {} to its default", c.key);
                }
            });
        }
        UI.with(|u| *u.borrow_mut() = Ui::default());
    }

    #[test]
    fn templates_are_well_formed() {
        let (t, n) = build_template_counted();
        let (style, items, cy) = header(&t);
        assert!(style & DS_SETFONT != 0 && style & WS_CAPTION != 0);
        assert_eq!(items, n);
        assert!(cy > 200 && cy < 600, "height {cy}");
        for p in PANELS {
            let (t, n) = panel_template(p);
            let (_, items, _) = header(&t);
            assert_eq!(items, n);
            let choices: usize = panel_choices(p)
                .iter()
                .map(|c| match kind(c) {
                    Kind::Toggle => 1,
                    Kind::Combo => 2,
                    Kind::Slider => 3,
                })
                .sum();
            // Rendering: the custom ramp's label, summary and button
            let ramp_row = if p == Panel::Rendering { 3 } else { 0 };
            // Inputs: two groups, the sound source and its label, a note
            let inputs = if p == Panel::Inputs { 5 } else { 0 };
            assert_eq!(n, 1 + choices + panel_tunables(p).len() * 4 + 3 + ramp_row + inputs, "{p:?}");
        }
        // the Character ramp dialog: intro, box, edit, info, label, 3 presets, OK, Cancel
        let ramp = ramp_template();
        let (_, items, cy) = header(&ramp);
        assert_eq!(items, 10);
        assert!(cy > 80, "height {cy}");
        // the Metrics dialog: intro, 2 + 4 x 2 headers, per row a box, a
        // shape and 4 x (input, delta), the period's label, edit and note,
        // Defaults, Split CPU, OK, Cancel
        let (met, n) = metrics_template();
        let (_, items, cy) = header(&met);
        assert_eq!(items, n);
        // (plus the curvature and truncation columns: 4 headers each; per
        // row a slider, its value, an input and Δ box and a ± box each)
        // (and the size column's explode box: a header and per row a box)
        assert_eq!(n, 1 + 19 + screensaver::MAX_SOLIDS * 21 + 3 + 4);
        assert_eq!((curve_label(4), curve_label(0), curve_label(-10)), ("+4".to_string(), "0".to_string(), "-10".to_string()));
        assert_eq!((trunc_label(0), trunc_label(35), trunc_label(100)), ("0".to_string(), "0.35".to_string(), "1".to_string()));
        let rows = screensaver::MAX_SOLIDS as i32;
        assert!(ID_MET_IN + INS * rows <= ID_MET_DELTA, "input ids don't run into the Δ boxes");
        assert!(ID_MET_DELTA + INS * rows <= 3800, "nor the Δ boxes into anything else");
        assert!(ID_MET_CURVE_BOTH + rows <= ID_MET_TRUNC && ID_MET_TRUNC_INV + rows <= ID_MET_EXPLODE && ID_MET_EXPLODE + rows <= ID_MET_IN);
        // (at 1.76 pixels a dialog unit, as on a 125% display, 1470 pixels)
        const { assert!(MET_W < 840, "the Metrics dialog fits a 1600-pixel-wide screen") };
        // the truncated solids are left out of the shape drop-down, shown as
        // their parent at the truncation that makes them
        assert_eq!(SolidKind::listed().count(), 10);
        let b = Binding::parse("truncated-cube|cpu").unwrap();
        let (s, t) = listed_shape(&b);
        assert_eq!(s, Some(SolidKind::Cube));
        assert!((t - 0.586).abs() < 1e-3, "{t}");
        assert_eq!(listed_shape(&Binding::parse("truncated-cube|cpu|cpu|cpu|off|0|0.2").unwrap()), (Some(SolidKind::Cube), 0.2), "its own truncation");
        assert_eq!(listed_shape(&Binding::parse("cube|cpu|cpu|cpu|off|0|0.2").unwrap()), (Some(SolidKind::Cube), 0.2));
        assert_eq!(metric_text("cpu:3"), "CPU 3");
        assert_eq!(metric_text("gpu-volt"), "GPU volts");
        for (k, _) in &METRIC_CHOICES[1..] {
            assert!(crate::metrics::MetricSpec::parse(k).is_ok(), "{k}");
        }
        let values = vec![(screensaver::SPLIT_CPU_KEY, "on".to_string())];
        assert!(metrics_edit_from(&values).split_cpu);
        assert!(panel_keys().contains(&screensaver::SPLIT_CPU_KEY), "kept with the other Metrics settings");
        assert!(cy > 200 && cy < 400, "height {cy}");
        assert_eq!(metric_text("nic:Ethernet 2"), "Adapter Ethernet 2");
        assert_eq!(metric_text("disk-dev"), "Disk dev");
        let solids = [Binding::parse("auto|nic:Wi-Fi|cpu").unwrap()];
        assert_eq!(metric_options(&solids).last().map(String::as_str), Some("nic:Wi-Fi"));
        // every slider is in exactly one dialog, every dialog has something
        assert_eq!(PANELS.iter().map(|&p| panel_tunables(p).len()).sum::<usize>(), TUNABLES.len());
        assert!(PANELS.iter().all(|&p| !panel_tunables(p).is_empty() || !panel_choices(p).is_empty()));
        assert!(panel_choices(Panel::Layout).iter().any(|c| c.key == "ordering"));
        assert!(general_choices().iter().all(|c| c.panel.is_none()), "secondary settings stay out of the main dialog");
    }

    #[test]
    fn controls_suit_their_settings_and_labels_are_short_and_distinct() {
        let by_key = |k: &str| screensaver::choices().into_iter().find(|c| c.key == k).unwrap();
        // the Appearance sliders are in the Tuning dialog
        for k in ["halo_swing", "halo_bands", "halo_color"] {
            assert_eq!(by_key(k).panel, Some(Panel::Halo), "{k}: in Halo options");
        }
        assert_eq!(by_key("sound").panel, None, "Sound halo stays in Appearance");
        // the background's settings are in Background options
        for k in ["bg_color", "bg_lum", "bg_waves", "bg_wave_speed"] {
            assert_eq!(by_key(k).panel, Some(Panel::Background), "{k}");
        }
        for k in ["bg_contrast", "bg_scale", "bg_sway", "bg_sway_period", "bg_rotate_period", "bg_drops"] {
            assert!(panel_tunables(Panel::Background).iter().any(|t| t.key == k), "{k}");
        }
        assert!(!panel_tunables(Panel::Tuning).iter().any(|t| t.key.starts_with("bg_")));
        assert!(general_choices().iter().filter(|c| c.appearance).all(|c| kind(c) != Kind::Slider));
        for k in ["wireframe", "stats", "fps_invert", "sound", "halo_bands", "tags", "overdrive"] {
            assert_eq!(kind(&by_key(k)), Kind::Toggle, "{k}");
        }
        for k in ["bg_lum", "bg_waves", "bg_wave_speed", "budget", "levels", "colors", "halo_swing"] {
            assert_eq!(kind(&by_key(k)), Kind::Slider, "{k}");
        }
        for k in ["layout", "camera", "color", "color_by", "bg_color", "bg_pattern", "fps_cap", "density", "tag_color", "tag_text"] {
            assert_eq!(kind(&by_key(k)), Kind::Combo, "{k}");
        }
        assert_eq!(kind(&radius_choice()), Kind::Slider);
        assert_eq!(shown("Resonance: orbit, 3 waves of 20 degrees per turn"), "Resonance");
        assert_eq!(shown("Focus on busiest"), "Focus");
        assert_eq!(shown("30 fps"), "30 fps");
        for c in screensaver::choices() {
            let labels: Vec<String> = c.options.iter().map(|(_, l)| shown(l)).collect();
            let uniq: std::collections::HashSet<&String> = labels.iter().collect();
            assert_eq!(uniq.len(), labels.len(), "{}: shown labels stay distinct: {labels:?}", c.key);
            // (the rendering resolutions' drop-down is wide enough for "Boiler mode")
            let most = if c.key == "density" { 17 } else { 14 };
            assert!(labels.iter().all(|l| l.chars().count() <= most), "{}: {labels:?}", c.key);
        }
    }

    #[test]
    fn the_dynamic_lights_and_inputs_are_in_their_dialogs() {
        let lights: Vec<&str> = panel_choices(Panel::Lights).iter().map(|c| c.key).collect();
        assert_eq!(lights, ["dyn_lights", "dyn_palette", "dyn_motion", "dyn_style", "dyn_intensity", "dyn_react", "solar_sun"]);
        assert!(general_choices().iter().any(|c| c.key == "dynamic" && !c.appearance), "Dynamic mode: Performance & Features");
        assert!(INLINE_BUTTONS.iter().any(|b| b.0 == "layout" && b.1 == ID_LAYOUT && b.3), "Layout: in Appearance, after its drop-down");
        assert!(panel_keys().contains(&screensaver::SOUND_SOURCE_KEY));
        for (key, kind, _) in screensaver::METRIC_SWITCHES {
            assert!(panel_choices(Panel::Inputs).iter().any(|c| c.key == key), "{key}");
            assert!(switched_off(&[(key, "off".into())], kind) && !switched_off(&[(key, "on".into())], kind));
        }
        // a device that is gone stays chosen
        let mic = SoundSource::InputDevice("{m}".into());
        let there = vec![SoundDevice { source: SoundSource::OutputDevice("{o}".into()), name: "Speakers".into() }];
        let opts = sound_options(there.clone(), &mic);
        assert_eq!(opts.len(), 5);
        assert_eq!(opts[3].1, "Playing on: Speakers");
        assert_eq!(opts[4], (mic, "Input: a device that isn't connected".to_string()));
        assert_eq!(sound_options(there, &SoundSource::Off).len(), 4);
    }

    #[test]
    fn layout_and_tuning_show_only_the_chosen_layouts_and_cameras_settings() {
        use crate::scene::{Layout, camera::CameraMode};
        let keys = |p: Panel, modes: screensaver::Modes| {
            UI.with(|u| u.borrow_mut().modes = modes);
            let mut k: Vec<&str> = shown_choices(p).iter().map(|c| c.key).collect();
            k.extend(shown_tunables(p).iter().map(|t| t.key));
            k
        };
        let layout = |l| screensaver::Modes { layout: Some(l), ..Default::default() };
        let camera = |c| screensaver::Modes { camera: Some(c), ..Default::default() };
        let solar = keys(Panel::Layout, layout(Layout::Solar));
        for k in ["ordering", "spacing_exp", "orbit_velocity", "orbit_inclination", "orbit_variation", "solar_planet_inner", "solar_planet_outer", "solar_moon"] {
            assert!(solar.contains(&k), "solar shows {k}");
        }
        for k in ["orbit_center", "orbit_eccentricity", "distance_scale", "bounce_mode", "bounce_height", "bounce_offset"] {
            assert!(!solar.contains(&k), "solar hides {k}");
        }
        let bounce = keys(Panel::Layout, layout(Layout::Bounce));
        assert!(bounce.contains(&"bounce_mode") && bounce.contains(&"bounce_offset") && !bounce.iter().any(|k| k.starts_with("orbit_") || k.starts_with("solar_")));
        let rings = keys(Panel::Layout, layout(Layout::Rings));
        assert_eq!(rings, ["ordering", "spacing_exp", "distance_scale"]);
        let orbit = keys(Panel::Layout, layout(Layout::Orbit));
        assert!(orbit.contains(&"orbit_center") && orbit.contains(&"orbit_eccentricity") && !orbit.contains(&"solar_moon"));
        // the dialog is built from the same rows
        UI.with(|u| u.borrow_mut().modes = layout(Layout::Rings));
        let (_, n) = panel_template(Panel::Layout);
        assert_eq!(n, 1 + 2 + 2 * 4 + 3, "the text, a choice, two sliders and the buttons");
        // Tuning: the camera's settings and the layout's
        let stat = keys(Panel::Tuning, camera(CameraMode::Static));
        assert!(!stat.iter().any(|k| k.starts_with("orbit_") || k.starts_with("focus_")), "{stat:?}");
        let focus = keys(Panel::Tuning, camera(CameraMode::Focus));
        assert!(focus.contains(&"focus_zoom") && focus.contains(&"focus_tau") && !focus.contains(&"orbit_period"));
        let tilt = keys(Panel::Tuning, camera(CameraMode::Tilt));
        assert!(tilt.contains(&"orbit_period") && !tilt.contains(&"orbit_bob"));
        assert!(keys(Panel::Tuning, camera(CameraMode::Orbit)).contains(&"orbit_bob"));
        assert!(!keys(Panel::Tuning, layout(Layout::Rings)).contains(&"bounce_period"));
        assert!(keys(Panel::Tuning, layout(Layout::Bounce)).contains(&"bounce_response"));
        // the Dynamic sun only with the solar layout
        assert!(!keys(Panel::Lights, layout(Layout::Rings)).contains(&"solar_sun"));
        assert!(keys(Panel::Lights, layout(Layout::Solar)).contains(&"solar_sun"));
        // a random look: everything
        let all = keys(Panel::Layout, Default::default());
        assert_eq!(all.len(), panel_choices(Panel::Layout).len() + panel_tunables(Panel::Layout).len());
        // and every setting shows with some layout and camera
        for p in [Panel::Layout, Panel::Tuning, Panel::Lights, Panel::Rendering, Panel::Inputs] {
            let mut every: Vec<&str> = panel_choices(p).iter().map(|c| c.key).collect();
            every.extend(panel_tunables(p).iter().map(|t| t.key));
            for k in every {
                let some = Layout::ALL.iter().any(|&l| CameraMode::ALL.iter().any(|&c| screensaver::applies(k, &screensaver::Modes { layout: Some(l), camera: Some(c), pattern: None })));
                assert!(some, "{k} never shows");
            }
        }
        UI.with(|u| u.borrow_mut().modes = Default::default());
    }

    #[test]
    fn background_options_show_only_the_patterns_settings() {
        let keys = |pat| {
            UI.with(|u| u.borrow_mut().modes.pattern = pat);
            let mut k: Vec<&str> = shown_choices(Panel::Background).iter().map(|c| c.key).collect();
            k.extend(shown_tunables(Panel::Background).iter().map(|t| t.key));
            // the dialog is built from the same rows
            let (_, n) = panel_template(Panel::Background);
            let rows: usize = shown_choices(Panel::Background).iter().map(|c| match kind(c) {
                    Kind::Combo => 2,
                    Kind::Slider => 3,
                    Kind::Toggle => 1,
                })
                .sum();
            assert_eq!(n, 1 + rows + shown_tunables(Panel::Background).len() * 4 + 3, "{pat:?}");
            k
        };
        assert_eq!(keys(Some(Pattern::Solid)), ["bg_color", "bg_lum"]);
        let rain = keys(Some(Pattern::Rain));
        for k in ["bg_color", "bg_lum", "bg_wave_speed", "bg_contrast", "bg_scale", "bg_scroll_x", "bg_drops", "bg_ripple", "bg_drop_life"] {
            assert!(rain.contains(&k), "rain: {k}");
        }
        for k in ["bg_waves", "bg_wind", "bg_julia_iter", "bg_sectors", "bg_octaves"] {
            assert!(!rain.contains(&k), "rain: no {k}");
        }
        let checker = keys(Some(Pattern::Checker));
        assert!(!checker.contains(&"bg_wave_speed"), "a still pattern has no flow");
        assert!(keys(Some(Pattern::Radial)).contains(&"bg_sectors"));
        assert!(keys(Some(Pattern::Ocean)).contains(&"bg_chop"));
        let polka = keys(Some(Pattern::Polka));
        for k in ["bg_dot_size", "bg_dot_spacing", "bg_dot_variability", "bg_invert_half", "bg_contrast", "bg_scale"] {
            assert!(polka.contains(&k), "polka: {k}");
        }
        assert!(!polka.contains(&"bg_wave_speed") && !keys(Some(Pattern::Checker)).contains(&"bg_dot_size"));
        assert_eq!(kind(&screensaver::choices().into_iter().find(|c| c.key == "bg_invert_half").unwrap()), Kind::Toggle);
        // every pattern's setting is shown for some pattern, and all with a random look
        let all = keys(None);
        assert_eq!(all.len(), panel_choices(Panel::Background).len() + panel_tunables(Panel::Background).len());
        for k in &all {
            assert!(Pattern::ALL.iter().any(|&p| screensaver::bg_applies(k, Some(p))), "{k}");
        }
        UI.with(|u| u.borrow_mut().modes = Default::default());
    }

    #[test]
    fn edited_details_text_loads_its_settings() {
        let e = LogEntry {
            id: 1,
            title: "amber".into(),
            time: "2026-11-22 10:00:00".into(),
            args: "/c:12 a=b".into(),
            settings: vec![("camera".into(), "tilt".into()), ("density".into(), "2".into())],
            pinned: false,
            hidden: false,
        };
        // the box as shown: only the lines after [platomon] count
        assert_eq!(details_settings(&e.details()), e.settings);
        // as edited by hand
        let edited = e.details().replace("density=2", "density = 6").replace("camera=tilt", "; camera=tilt");
        assert_eq!(details_settings(&edited), [("density".to_string(), "6".to_string())]);
        assert_eq!(settings_from(&details_settings(&edited)).density, 6);
        // no header: every key=value line
        assert_eq!(details_settings("layout=line\r\nnonsense\r\n"), [("layout".to_string(), "line".to_string())]);
        assert!(details_settings("Pick an entry to see its settings.").is_empty());
    }

    #[test]
    fn every_control_has_a_tooltip() {
        for c in screensaver::choices() {
            // (the rendering resolution's tooltip is a short joke, as asked)
            assert!(help(c.key).len() > 20 || c.key == "density", "{}: tooltip", c.key);
        }
        for k in ["random", "shift", "shift_min_frames", "shift_max_frames"] {
            assert!(!help(k).is_empty(), "{k}");
        }
        assert!(TUNABLES.iter().all(|t| t.help.len() > 20));
        for p in PANELS {
            let tips = panel_tips(p);
            let ramp_row = if p == Panel::Rendering { 3 } else { 0 };
            let sound = if p == Panel::Inputs { 2 } else { 0 };
            assert_eq!(tips.len(), panel_choices(p).len() * 2 + panel_tunables(p).len() * 4 + 3 + ramp_row + sound);
            assert!(tips.iter().all(|(_, t)| !t.is_empty()), "{p:?}");
        }
        assert!(main_tips().iter().all(|(_, t)| !t.is_empty()));
        assert_eq!(TIP_DELAY_MS, 2000);
    }

    #[test]
    fn preview_button_reads_restart_only_when_the_full_screen_choice_changed() {
        assert_eq!(preview_button_text(None, false), "&Preview", "nothing running");
        assert_eq!(preview_button_text(None, true), "&Preview");
        assert_eq!(preview_button_text(Some(false), false), "&Preview", "every setting shows live, the text size too");
        assert_eq!(preview_button_text(Some(false), true), "&Restart", "full-screen choice changed");
        assert_eq!(preview_button_text(Some(true), true), "&Preview");
    }

    #[test]
    fn files_live_together_under_appdata() {
        let p = ini_path();
        assert!(p.ends_with(r"platomon\screensaver.ini"));
        assert_eq!(log_path().parent(), p.parent());
        assert_eq!(settings::path().unwrap(), p.with_file_name("config.toml"));
        assert!(prefs_path().ends_with(r"platomon\configuration.log"));
    }
}

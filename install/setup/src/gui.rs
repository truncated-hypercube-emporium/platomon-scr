//! The setup window: a small wizard. Welcome, then what to install (the
//! sensor subsystem and the Defender exclusions are choices), then the steps
//! as they go, then how it went. Uninstalling asks once, then the same.
//!
//! It runs without administrator rights until Install (or Uninstall) is
//! clicked; then Windows is asked to start it again as administrator with
//! what was chosen (`--run`), and that one does it, showing the steps.

use std::cell::RefCell;
use std::ffi::c_void;

use crate::{
    APP_KEY, Dest, SENSORS_ABOUT, Ui, VERSION, admin, dest_dir, elevate, install, install_steps, installed_service, intel, machine_value,
    open_screensaver_settings, pawnio, system_dir, uninstall, uninstall_steps, wide,
};

type DlgProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

#[repr(C)]
#[derive(Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct LogFont {
    height: i32,
    width: i32,
    escapement: i32,
    orientation: i32,
    weight: i32,
    italic: u8,
    underline: u8,
    strike_out: u8,
    char_set: u8,
    out_precision: u8,
    clip_precision: u8,
    quality: u8,
    pitch_and_family: u8,
    face: [u16; 32],
}

#[repr(C)]
struct ActCtx {
    size: u32,
    flags: u32,
    source: *const u16,
    arch: u16,
    lang: u16,
    dir: *const u16,
    resource: *const u16,
    app: *const u16,
    module: isize,
}

#[repr(C)]
struct Icc {
    size: u32,
    classes: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn DialogBoxIndirectParamW(inst: isize, tpl: *const c_void, parent: isize, proc_: Option<DlgProc>, param: isize) -> isize;
    fn EndDialog(h: isize, result: isize) -> i32;
    fn GetDlgItem(h: isize, id: i32) -> isize;
    fn SendMessageW(h: isize, msg: u32, w: usize, l: isize) -> isize;
    fn PostMessageW(h: isize, msg: u32, w: usize, l: isize) -> i32;
    fn SetDlgItemTextW(h: isize, id: i32, text: *const u16) -> i32;
    fn ShowWindow(h: isize, cmd: i32) -> i32;
    fn EnableWindow(h: isize, on: i32) -> i32;
    fn MessageBoxW(h: isize, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn MapDialogRect(h: isize, r: *mut Rect) -> i32;
    fn GetClientRect(h: isize, r: *mut Rect) -> i32;
    fn FillRect(dc: isize, r: *const Rect, brush: isize) -> i32;
    fn GetSysColorBrush(index: i32) -> isize;
    fn GetDlgCtrlID(h: isize) -> i32;
    fn SetWindowLongPtrW(h: isize, index: i32, value: isize) -> isize;
    fn SetFocus(h: isize) -> isize;
    #[cfg(debug_assertions)]
    fn SetWindowTextW(h: isize, text: *const u16) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetStockObject(index: i32) -> isize;
    fn GetObjectW(h: isize, size: i32, out: *mut c_void) -> i32;
    fn CreateFontIndirectW(lf: *const LogFont) -> isize;
    fn SetBkMode(dc: isize, mode: i32) -> i32;
    fn DeleteObject(h: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
    fn CreateActCtxW(ctx: *const ActCtx) -> isize;
    fn ActivateActCtx(ctx: isize, cookie: *mut usize) -> i32;
    fn AttachConsole(pid: u32) -> i32;
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn InitCommonControlsEx(icc: *const Icc) -> i32;
}

// styles
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_MINIMIZEBOX: u32 = 0x0002_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_EX_CLIENTEDGE: u32 = 0x200;
const DS_SETFONT: u32 = 0x40;
const DS_MODALFRAME: u32 = 0x80;
const DS_CENTER: u32 = 0x800;
const BS_DEFPUSHBUTTON: u32 = 1;
const BS_AUTOCHECKBOX: u32 = 3;
const BS_MULTILINE: u32 = 0x2000;
const BS_TOP: u32 = 0x400;
const SS_ETCHEDHORZ: u32 = 0x10;
const SS_NOPREFIX: u32 = 0x80;
const ES_MULTILINE: u32 = 4;
const ES_AUTOVSCROLL: u32 = 0x40;
const ES_READONLY: u32 = 0x800;

// messages
const WM_CLOSE: u32 = 0x10;
const WM_ERASEBKGND: u32 = 0x14;
const WM_SETFONT: u32 = 0x30;
const WM_GETFONT: u32 = 0x31;
const WM_INITDIALOG: u32 = 0x110;
const WM_COMMAND: u32 = 0x111;
const WM_CTLCOLORSTATIC: u32 = 0x138;
const WM_GETTEXTLENGTH: u32 = 0x0E;
const BM_GETCHECK: u32 = 0xF0;
const BM_SETCHECK: u32 = 0xF1;
const BCM_SETSHIELD: u32 = 0x160C;
const EM_SETSEL: u32 = 0xB1;
const EM_REPLACESEL: u32 = 0xC2;
const EM_SETLIMITTEXT: u32 = 0xC5;
const PBM_SETPOS: u32 = 0x402;
const PBM_SETSTEP: u32 = 0x404;
const PBM_STEPIT: u32 = 0x405;
const PBM_SETRANGE32: u32 = 0x406;
const WM_LOG: u32 = 0x8001;
const WM_STEP: u32 = 0x8002;
const WM_DONE: u32 = 0x8003;

// controls
const NEXT: i32 = 1;
const CANCEL: i32 = 2;
const BACK: i32 = 10;
const TITLE: i32 = 100;
const SUB: i32 = 101;
const BODY: i32 = 102;
const CORE: i32 = 110;
const SENSORS: i32 = 111;
const ABOUT: i32 = 112;
const NOTE: i32 = 113;
const DEFENDER: i32 = 114;
const PROGRESS: i32 = 120;
const LOG: i32 = 121;
const RESULT: i32 = 122;
const OPEN: i32 = 130;

/// The dialog's size and its white band's height, in dialog units.
const W: i16 = 320;
const H: i16 = 222;
const BAND: i32 = 40;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Welcome,
    Components,
    Confirm,
    Progress,
    Done,
}

struct State {
    mode: Mode,
    page: Page,
    run_now: bool,
    sensors: bool,
    defender: bool,
    failed: usize,
    title_font: isize,
    #[cfg(debug_assertions)]
    dry_run: bool,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    STATE.with(|s| f(s.borrow_mut().as_mut().expect("the setup window's state")))
}

/// Write to the console this was started from, if any (the program has no
/// console of its own).
pub fn console() {
    // SAFETY: no pointers.
    unsafe { AttachConsole(u32::MAX) };
}

/// Add `text` to the window's log (from any thread).
pub fn log(h: isize, text: &str) {
    let p = Box::into_raw(Box::new(text.to_string()));
    // SAFETY: the window takes the box back (WM_LOG); if the message isn't
    // posted, it is dropped here.
    if unsafe { PostMessageW(h, WM_LOG, 0, p as isize) } == 0 {
        drop(unsafe { Box::from_raw(p) });
    }
}

/// One step done (from any thread).
pub fn stepped(h: isize) {
    // SAFETY: no pointers.
    unsafe { PostMessageW(h, WM_STEP, 0, 0) };
}

// ------------------------------------------------------------------ template

/// A dialog template in memory (DLGTEMPLATE and its DLGITEMTEMPLATEs).
struct Template {
    words: Vec<u16>,
    items: u16,
}

enum Class {
    Atom(u16),
    Name(&'static str),
}

const BUTTON: Class = Class::Atom(0x80);
const EDIT: Class = Class::Atom(0x81);
const STATIC: Class = Class::Atom(0x82);

impl Template {
    fn new(style: u32, title: &str) -> Self {
        let mut t = Self { words: Vec::new(), items: 0 };
        t.u32(style);
        t.u32(0);
        t.words.push(0); // items, filled in by `done`
        for v in [0, 0, W, H] {
            t.words.push(v as u16);
        }
        t.words.extend([0, 0]); // no menu, the dialog class
        t.text(title);
        t.words.push(9);
        t.text("Segoe UI");
        t
    }

    fn u32(&mut self, v: u32) {
        self.words.extend([v as u16, (v >> 16) as u16]);
    }

    fn text(&mut self, s: &str) {
        self.words.extend(s.encode_utf16());
        self.words.push(0);
    }

    #[allow(clippy::too_many_arguments)]
    fn item(&mut self, class: Class, id: i32, style: u32, ex: u32, (x, y, w, h): (i16, i16, i16, i16), text: &str) {
        if self.words.len() % 2 == 1 {
            self.words.push(0);
        }
        self.u32(style | WS_CHILD | WS_VISIBLE);
        self.u32(ex);
        for v in [x, y, w, h] {
            self.words.push(v as u16);
        }
        self.words.push(id as u16);
        match class {
            Class::Atom(a) => self.words.extend([0xFFFF, a]),
            Class::Name(n) => self.text(n),
        }
        self.text(text);
        self.words.push(0);
        self.items += 1;
    }

    fn done(mut self) -> Vec<u16> {
        self.words[4] = self.items;
        self.words
    }
}

/// The window's controls, all of them (each page shows some).
fn template() -> Vec<u16> {
    let mut t = Template::new(WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | DS_MODALFRAME | DS_SETFONT | DS_CENTER, "platomon setup");
    let text = SS_NOPREFIX;
    t.item(STATIC, TITLE, text, 0, (12, 8, 296, 14), &format!("platomon {VERSION}"));
    t.item(STATIC, SUB, text, 0, (20, 24, 288, 10), "");
    t.item(STATIC, -1, SS_ETCHEDHORZ, 0, (0, BAND as i16, W, 1), "");
    // welcome, and what uninstalling removes
    t.item(STATIC, BODY, text, 0, (12, 50, 296, 134), "");
    // what to install
    let check = BS_AUTOCHECKBOX | BS_MULTILINE | BS_TOP | WS_TABSTOP;
    t.item(BUTTON, CORE, check, 0, (12, 48, 296, 18), "platomon (required): the screensaver and its settings, the terminal monitor and the metrics daemon");
    t.item(BUTTON, SENSORS, check, 0, (12, 72, 296, 10), "Sensor subsystem (optional): PawnIO and the platomon sensors service");
    t.item(STATIC, ABOUT, text, 0, (24, 84, 284, 58), SENSORS_ABOUT);
    t.item(STATIC, NOTE, text, 0, (24, 144, 284, 18), "");
    t.item(
        BUTTON,
        DEFENDER,
        check,
        0,
        (12, 166, 296, 18),
        "Add Windows Defender exclusions for the screensaver's files and the metrics daemon (so scans don't slow or flag them)",
    );
    // the steps
    t.item(Class::Name("msctls_progress32"), PROGRESS, 0, 0, (12, 50, 296, 10), "");
    t.item(STATIC, RESULT, text, 0, (12, 48, 296, 18), "");
    t.item(EDIT, LOG, ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY | WS_VSCROLL | WS_TABSTOP, WS_EX_CLIENTEDGE, (12, 68, 296, 116), "");
    // the buttons
    t.item(STATIC, -1, SS_ETCHEDHORZ, 0, (0, 191, W, 1), "");
    t.item(BUTTON, OPEN, BS_AUTOCHECKBOX | WS_TABSTOP, 0, (12, 201, 134, 10), "Open Screen Saver Settings");
    t.item(BUTTON, BACK, WS_TABSTOP, 0, (150, 199, 50, 14), "< &Back");
    t.item(BUTTON, NEXT, BS_DEFPUSHBUTTON | WS_TABSTOP, 0, (202, 199, 54, 14), "&Next >");
    t.item(BUTTON, CANCEL, WS_TABSTOP, 0, (260, 199, 50, 14), "Cancel");
    t.done()
}

// ------------------------------------------------------------------ texts

fn welcome() -> String {
    let place = |d: Dest| dest_dir(d).map_or_else(|e| e, |p| p.display().to_string());
    let installed = match machine_value(APP_KEY, "DisplayVersion") {
        Some(v) => format!("platomon {v} is installed; setup updates it.\n\n"),
        None => String::new(),
    };
    format!(
        "platomon is a system monitor that shows each metric as a spinning polyhedron, as a Windows \
         screensaver and in a terminal.\n\nSetup puts\n\
         \u{2022}  the screensaver and its settings in {}\n\
         \u{2022}  the terminal monitor and the uninstaller in {}\n\
         \u{2022}  the metrics daemon in {}\n\n\
         {installed}Next, choose whether to add the optional sensor subsystem.",
        place(Dest::System),
        place(Dest::Programs),
        place(Dest::Sensors),
    )
}

fn confirm() -> String {
    let place = |d: Dest| dest_dir(d).map_or_else(|e| e, |p| p.display().to_string());
    format!(
        "This removes platomon from this computer:\n\
         \u{2022}  the screensaver and its settings from {}\n\
         \u{2022}  the terminal monitor, the metrics daemon and the sensor service from {}\n\
         \u{2022}  its entry in Settings \u{203a} Apps\n\n\
         PawnIO stays (remove it in Settings \u{203a} Apps if nothing else uses it), as do your settings \
         in %APPDATA%\\platomon.",
        place(Dest::System),
        place(Dest::Programs),
    )
}

/// What the sensor subsystem would do here, under its description.
fn sensor_note() -> String {
    if !intel() {
        return "Not available on this computer: the sensor service reads Intel CPUs only so far.".into();
    }
    let mut note = match pawnio() {
        Some(_) => "PawnIO is already installed.".to_string(),
        None => "PawnIO isn't installed yet: its setup is downloaded, and opens, during installation.".to_string(),
    };
    if let Some(exe) = installed_service() {
        note += &format!(" The sensor service is installed ({}).", exe.parent().map_or_else(String::new, |p| p.display().to_string()));
    }
    note
}

// ------------------------------------------------------------------ the window

fn item(h: isize, id: i32) -> isize {
    // SAFETY: no pointers.
    unsafe { GetDlgItem(h, id) }
}

fn set_text(h: isize, id: i32, text: &str) {
    // SAFETY: a NUL-terminated string that outlives the call.
    unsafe { SetDlgItemTextW(h, id, wide(text).as_ptr()) };
}

fn checked(h: isize, id: i32) -> bool {
    // SAFETY: no pointers.
    unsafe { SendMessageW(item(h, id), BM_GETCHECK, 0, 0) == 1 }
}

fn check(h: isize, id: i32, on: bool) {
    // SAFETY: no pointers.
    unsafe { SendMessageW(item(h, id), BM_SETCHECK, usize::from(on), 0) };
}

fn show(h: isize, id: i32, on: bool) {
    // SAFETY: no pointers.
    unsafe { ShowWindow(item(h, id), if on { 5 } else { 0 }) };
}

fn enable(h: isize, id: i32, on: bool) {
    // SAFETY: no pointers.
    unsafe { EnableWindow(item(h, id), i32::from(on)) };
}

fn message(h: isize, text: &str, kind: u32) -> i32 {
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe { MessageBoxW(h, wide(text).as_ptr(), wide("platomon setup").as_ptr(), kind) }
}

fn turn_to(h: isize, page: Page) {
    let (mode, failed) = with(|s| {
        s.page = page;
        (s.mode, s.failed)
    });
    let install = mode == Mode::Install;
    let on = |ids: &[i32], yes: bool| ids.iter().for_each(|&id| show(h, id, yes));
    on(&[BODY], matches!(page, Page::Welcome | Page::Confirm));
    on(&[CORE, SENSORS, ABOUT, NOTE, DEFENDER], page == Page::Components);
    on(&[PROGRESS], page == Page::Progress);
    on(&[LOG], matches!(page, Page::Progress | Page::Done));
    on(&[RESULT], page == Page::Done);
    on(&[OPEN], page == Page::Done && install && failed == 0);
    on(&[BACK], matches!(page, Page::Welcome | Page::Components));
    on(&[CANCEL], page != Page::Done);
    enable(h, BACK, page == Page::Components);
    enable(h, CANCEL, page != Page::Progress);
    enable(h, NEXT, page != Page::Progress);
    let (sub, next) = match page {
        Page::Welcome => ("Welcome: this installs platomon on this computer", "&Next >"),
        Page::Components => ("Choose what to install", "&Install"),
        Page::Confirm => ("Remove platomon", "&Uninstall"),
        Page::Progress if install => ("Installing\u{2026}", "&Next >"),
        Page::Progress => ("Removing\u{2026}", "&Next >"),
        Page::Done if failed > 0 => ("Finished, with problems", "&Finish"),
        Page::Done => ("Finished", "&Finish"),
    };
    set_text(h, SUB, sub);
    set_text(h, NEXT, next);
    // (the shield: clicking it asks Windows for administrator rights)
    let shield = matches!(page, Page::Components | Page::Confirm) && !admin();
    // SAFETY: no pointers.
    unsafe {
        SendMessageW(item(h, NEXT), BCM_SETSHIELD, 0, isize::from(shield));
        SetFocus(item(h, NEXT));
    }
    if page == Page::Done {
        let result = match (install, failed) {
            (true, 0) => "platomon is installed. Pick \u{201c}platomon\u{201d} in Settings \u{203a} Personalization \u{203a} Lock screen \u{203a} Screen saver.",
            (false, 0) => "platomon was removed.",
            _ => "Some steps failed (marked FAILED below); what they say may help. Running setup again retries them.",
        };
        set_text(h, RESULT, result);
    }
}

/// Install (or uninstall) what was chosen: here if this is administrator,
/// else in a copy Windows starts as administrator.
fn go(h: isize) {
    let (mode, sensors, defender) = with(|s| {
        s.sensors = checked(h, SENSORS);
        s.defender = checked(h, DEFENDER);
        (s.mode, s.sensors, s.defender)
    });
    #[cfg(debug_assertions)]
    let dry = with(|s| s.dry_run);
    #[cfg(not(debug_assertions))]
    let dry = false;
    if admin() || dry {
        start(h);
        return;
    }
    let mut args = vec![if mode == Mode::Uninstall { "uninstall" } else { "install" }.to_string(), "--run".into()];
    if !sensors {
        args.push("--no-sensors".into());
    }
    if !defender {
        args.push("--no-defender".into());
    }
    if elevate(&args) {
        // SAFETY: this dialog.
        unsafe { EndDialog(h, 0) };
    } else {
        message(h, "Windows didn't start setup as administrator, which it needs to install, so nothing was changed.", 0x30);
    }
}

/// Do it, on a thread of its own; the window follows.
fn start(h: isize) {
    turn_to(h, Page::Progress);
    let (mode, sensors, defender) = with(|s| (s.mode, s.sensors, s.defender));
    let steps = if mode == Mode::Install { install_steps(sensors, defender) } else { uninstall_steps() };
    // SAFETY: no pointers.
    unsafe {
        SendMessageW(item(h, PROGRESS), PBM_SETRANGE32, 0, steps as isize);
        SendMessageW(item(h, PROGRESS), PBM_SETSTEP, 1, 0);
    }
    #[cfg(debug_assertions)]
    if with(|s| s.dry_run) {
        std::thread::spawn(move || dry_run(h, steps));
        return;
    }
    std::thread::spawn(move || {
        let mut ui = Ui { window: Some(h), sensors, defender, failed: Vec::new() };
        if mode == Mode::Install { install(&mut ui) } else { uninstall(&mut ui) }
        if !ui.failed.is_empty() {
            ui.say(&format!("\nFinished with problems: {}", ui.failed.join("; ")));
        }
        // SAFETY: no pointers.
        unsafe { PostMessageW(h, WM_DONE, ui.failed.len(), 0) };
    });
}

/// (Debug builds, `--dry-run`: the window's steps, without doing any.)
#[cfg(debug_assertions)]
fn dry_run(h: isize, steps: u32) {
    let mut ui = Ui { window: Some(h), sensors: true, defender: true, failed: Vec::new() };
    ui.say(&format!("platomon {VERSION} setup (a dry run: nothing is changed)\n"));
    // (`--dry-fail`: one step fails, to show how that looks)
    let fail = std::env::args().any(|a| a == "--dry-fail");
    for k in 0..steps {
        ui.step(&format!("step {}", k + 1), || {
            std::thread::sleep(std::time::Duration::from_millis(60));
            if fail && k == 3 { Err("this one fails, to show how that looks".into()) } else { Ok(String::new()) }
        });
    }
    // SAFETY: no pointers.
    unsafe { PostMessageW(h, WM_DONE, ui.failed.len(), 0) };
}

fn init(h: isize) {
    let (mode, run_now) = with(|s| (s.mode, s.run_now));
    // the title, bold and larger
    // SAFETY: `lf` is a LOGFONTW GetObjectW fills; the font made is the
    // window's until it closes.
    unsafe {
        let font = SendMessageW(h, WM_GETFONT, 0, 0);
        let mut lf: LogFont = std::mem::zeroed();
        if font != 0 && GetObjectW(font, size_of::<LogFont>() as i32, &mut lf as *mut LogFont as *mut c_void) != 0 {
            lf.weight = 700;
            lf.height = lf.height * 3 / 2;
            let title = CreateFontIndirectW(&lf);
            if title != 0 {
                SendMessageW(item(h, TITLE), WM_SETFONT, title as usize, 0);
                with(|s| s.title_font = title);
            }
        }
        SendMessageW(item(h, LOG), EM_SETLIMITTEXT, 0, 0);
    }
    set_text(h, BODY, &if mode == Mode::Install { welcome() } else { confirm() });
    check(h, CORE, true);
    enable(h, CORE, false);
    let sensors_here = intel();
    check(h, SENSORS, sensors_here && with(|s| s.sensors));
    enable(h, SENSORS, sensors_here);
    enable(h, ABOUT, sensors_here);
    set_text(h, NOTE, &sensor_note());
    check(h, DEFENDER, with(|s| s.defender));
    check(h, OPEN, true);
    #[cfg(debug_assertions)]
    if with(|s| s.dry_run) {
        // SAFETY: a NUL-terminated string that outlives the call.
        unsafe { SetWindowTextW(h, wide("platomon setup (dry run)").as_ptr()) };
    }
    if run_now {
        start(h);
    } else {
        turn_to(h, if mode == Mode::Install { Page::Welcome } else { Page::Confirm });
    }
}

fn finish(h: isize) {
    let (page, failed, mode) = with(|s| (s.page, s.failed, s.mode));
    if page == Page::Done && mode == Mode::Install && failed == 0 && checked(h, OPEN) {
        open_screensaver_settings();
    }
    // SAFETY: this dialog.
    unsafe { EndDialog(h, isize::from(failed > 0)) };
}

unsafe extern "system" fn proc_(h: isize, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_INITDIALOG => {
            init(h);
            0
        }
        WM_COMMAND => {
            let page = with(|s| s.page);
            match (w & 0xFFFF) as i32 {
                NEXT => match page {
                    Page::Welcome => turn_to(h, Page::Components),
                    Page::Components | Page::Confirm => go(h),
                    Page::Done => finish(h),
                    Page::Progress => {}
                },
                BACK if page == Page::Components => turn_to(h, Page::Welcome),
                // (nothing has changed before the steps start)
                CANCEL if page != Page::Progress => finish(h),
                _ => return 0,
            }
            1
        }
        WM_CLOSE => {
            if with(|s| s.page) != Page::Progress {
                finish(h);
            }
            1
        }
        WM_LOG => {
            // SAFETY: `log` posted this box.
            let text = unsafe { Box::from_raw(l as *mut String) };
            let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
            let log = item(h, LOG);
            // SAFETY: a NUL-terminated string that outlives the call.
            unsafe {
                let end = SendMessageW(log, WM_GETTEXTLENGTH, 0, 0) as usize;
                SendMessageW(log, EM_SETSEL, end, end as isize);
                SendMessageW(log, EM_REPLACESEL, 0, wide(&text).as_ptr() as isize);
            }
            1
        }
        WM_STEP => {
            // SAFETY: no pointers.
            unsafe { SendMessageW(item(h, PROGRESS), PBM_STEPIT, 0, 0) };
            1
        }
        WM_DONE => {
            with(|s| s.failed = w);
            // SAFETY: no pointers.
            unsafe { SendMessageW(item(h, PROGRESS), PBM_SETPOS, 1 << 30, 0) };
            turn_to(h, Page::Done);
            1
        }
        WM_ERASEBKGND => {
            // the white band at the top, the usual face below
            let mut r = Rect::default();
            let mut band = Rect { left: 0, top: 0, right: 0, bottom: BAND };
            // SAFETY: `w` is the device context to paint; valid rects.
            unsafe {
                GetClientRect(h, &mut r);
                MapDialogRect(h, &mut band);
                FillRect(w as isize, &r, GetSysColorBrush(15));
                let top = Rect { bottom: band.bottom, ..r };
                FillRect(w as isize, &top, GetStockObject(0));
                SetWindowLongPtrW(h, 0, 1);
            }
            1
        }
        WM_CTLCOLORSTATIC => {
            // (the band's texts on white)
            // SAFETY: `w` is the control's device context.
            let id = unsafe { GetDlgCtrlID(l) };
            if id == TITLE || id == SUB {
                unsafe {
                    SetBkMode(w as isize, 1);
                    GetStockObject(0)
                }
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// Themed controls (common controls 6), from the manifest Windows' own
/// shell32 carries for that, since this program has none.
fn themed() {
    let shell32 = wide(system_dir().join("shell32.dll"));
    let ctx = ActCtx {
        size: size_of::<ActCtx>() as u32,
        flags: 0x8, // ACTCTX_FLAG_RESOURCE_NAME_VALID
        source: shell32.as_ptr(),
        arch: 0,
        lang: 0,
        dir: std::ptr::null(),
        resource: 124 as *const u16,
        app: std::ptr::null(),
        module: 0,
    };
    let mut cookie = 0usize;
    // SAFETY: `ctx` and the path it names outlive the call; the context
    // stays active for the program's life.
    unsafe {
        let h = CreateActCtxW(&ctx);
        if h != -1 {
            ActivateActCtx(h, &mut cookie);
        }
    }
}

/// Sharp text at the display's scale (Windows 10 1703 and later; else
/// Windows scales the window).
fn dpi_aware() {
    type SetContext = unsafe extern "system" fn(isize) -> i32;
    // SAFETY: a NUL-terminated name; the function has that signature.
    unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        let f = GetProcAddress(user32, c"SetProcessDpiAwarenessContext".as_ptr().cast());
        if !f.is_null() {
            let set: SetContext = std::mem::transmute(f);
            set(-2); // DPI_AWARENESS_CONTEXT_SYSTEM_AWARE
        }
    }
}

/// Show the window until it closes; the program's exit code.
pub fn run(mode: Mode, run_now: bool, sensors: bool, defender: bool) -> i32 {
    if run_now && !admin() {
        message(0, "Setup was started to install without administrator rights; nothing was changed.", 0x10);
        return 1;
    }
    dpi_aware();
    themed();
    // SAFETY: the struct outlives the call.
    unsafe { InitCommonControlsEx(&Icc { size: size_of::<Icc>() as u32, classes: 0x20 | 0x4000 }) };
    STATE.with(|s| {
        *s.borrow_mut() = Some(State {
            mode,
            page: Page::Welcome,
            run_now,
            sensors,
            defender,
            failed: 0,
            title_font: 0,
            #[cfg(debug_assertions)]
            dry_run: std::env::args().any(|a| a == "--dry-run"),
        })
    });
    let tpl = template();
    // SAFETY: the template outlives the dialog; `proc_` handles its messages.
    let r = unsafe { DialogBoxIndirectParamW(GetModuleHandleW(std::ptr::null()), tpl.as_ptr() as *const c_void, 0, Some(proc_), 0) };
    let font = with(|s| s.title_font);
    if font != 0 {
        // SAFETY: the font made for the title, no longer used.
        unsafe { DeleteObject(font) };
    }
    if r == 1 { 1 } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_holds_every_control() {
        let words = template();
        // 17 controls; the dialog is the size the layout assumes
        assert_eq!(words[4], 17);
        assert_eq!((words[7], words[8]), (W as u16, H as u16));
        let text: String = String::from_utf16_lossy(&words);
        for s in ["Segoe UI", "Sensor subsystem (optional)", "msctls_progress32", "Open Screen Saver Settings", "Windows Defender"] {
            assert!(text.contains(s), "{s}");
        }
    }

    #[test]
    fn the_texts_name_where_things_go() {
        let w = welcome();
        assert!(w.contains("sensors") && w.to_lowercase().contains("system32"), "{w}");
        assert!(confirm().contains("PawnIO stays"));
        assert!(!sensor_note().is_empty());
    }
}

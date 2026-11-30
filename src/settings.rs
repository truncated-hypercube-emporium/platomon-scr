//! The settings file every part of platomon shares, `config.toml` in the
//! platform's configuration folder: platomon's own keys ([`Config`]) and,
//! in its `[screensaver]` table, the settings dialog's
//! ([`crate::screensaver::ScrSettings`]).
//!
//! The dialog changes only that table. The rest of the file, comments and
//! all, stays as it is; a file that can't be read is never overwritten.
//!
//! [`Config`]: crate::config::Config

use std::io::Write;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

/// The dialog's table.
pub const TABLE: &str = "screensaver";
/// In the table, the solids in order (the pairs' `solid1`, `solid2`, ...).
const SOLIDS: &str = "solids";
const RAMP: &str = "ramp";
/// Larger than any settings file.
const MAX_BYTES: u64 = 1 << 20;

/// `%APPDATA%\platomon` on Windows, `~/.config/platomon` (XDG) on Linux,
/// `~/Library/Application Support/platomon` on macOS.
pub fn dir() -> Option<PathBuf> {
    let base = if cfg!(windows) { std::env::var_os("APPDATA").map(PathBuf::from).filter(|p| p.is_absolute()) } else { None };
    base.or_else(dirs::config_dir).map(|d| d.join("platomon"))
}

/// The settings file.
pub fn path() -> Option<PathBuf> {
    dir().map(|d| d.join("config.toml"))
}

/// The file's text (`""` when there is none).
pub fn read(p: &Path) -> Result<String, String> {
    let fail = |e: std::io::Error| format!("cannot read {}: {e}", p.display());
    match std::fs::metadata(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(fail(e)),
        Ok(m) if m.len() > MAX_BYTES => return Err(format!("{} is too large", p.display())),
        Ok(_) => {}
    }
    std::fs::read_to_string(p).map_err(fail)
}

/// Replace the file in one step: a crash or a full disk leaves the old one.
pub fn write(p: &Path, text: &str) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("cannot write {}: {e}", p.display());
    let dir = p.parent().ok_or("no folder for the settings file")?;
    std::fs::create_dir_all(dir).map_err(fail)?;
    let tmp = dir.join(format!("config.toml.{}.tmp", std::process::id()));
    let done = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, p)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done.map_err(fail)
}

fn parse(text: &str) -> Result<Table, String> {
    text.trim_start_matches('\u{feff}').parse::<Table>().map_err(|e| e.to_string())
}

/// The dialog's settings in the file, as its key/value pairs (`None`: it has
/// none yet).
pub fn screensaver(text: &str) -> Result<Option<Vec<(String, String)>>, String> {
    let all = parse(text)?;
    let Some(t) = all.get(TABLE) else { return Ok(None) };
    let t = t.as_table().ok_or(format!("{TABLE} is not a table"))?;
    let mut pairs = Vec::new();
    for (k, v) in t {
        match (k.as_str(), v) {
            (SOLIDS, Value::Array(a)) => {
                let list = a.iter().filter_map(Value::as_str);
                pairs.extend(list.enumerate().map(|(i, s)| (format!("solid{}", i + 1), s.to_string())));
            }
            // (quoted, as the pairs have it, so its spaces count)
            (RAMP, Value::String(s)) => pairs.push((k.clone(), format!("\"{s}\""))),
            (_, Value::Boolean(b)) => pairs.push((k.clone(), if *b { "on" } else { "off" }.into())),
            (_, Value::String(s)) => pairs.push((k.clone(), s.clone())),
            (_, Value::Integer(n)) => pairs.push((k.clone(), n.to_string())),
            (_, Value::Float(f)) => pairs.push((k.clone(), f.to_string())),
            // (nothing of the dialog's: left out, so its default applies)
            _ => {}
        }
    }
    Ok(Some(pairs))
}

/// A pair's value as TOML: a number where it is one, true or false for the
/// keys `is_flag` says are, else text.
fn value(key: &str, v: &str, is_flag: bool) -> Value {
    if key == RAMP {
        let s = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v);
        return Value::String(s.into());
    }
    match v {
        "on" | "off" if is_flag => return Value::Boolean(v == "on"),
        _ => {}
    }
    if let Some(n) = v.parse::<i64>().ok().filter(|n| n.to_string() == v) {
        return Value::Integer(n);
    }
    // (only if it reads back as the very same text)
    if let Some(f) = v.parse::<f64>().ok().filter(|f| f.is_finite() && v.contains('.') && f.to_string() == v) {
        return Value::Float(f);
    }
    Value::String(v.into())
}

/// The pairs as the `[screensaver]` table (empty ones are left out).
fn table(pairs: &[(&str, String)], is_flag: impl Fn(&str) -> bool) -> Table {
    let mut t = Table::new();
    let mut solids = Vec::new();
    for (k, v) in pairs.iter().filter(|(_, v)| !v.is_empty()) {
        if k.strip_prefix("solid").is_some_and(|n| n.parse::<u32>().is_ok()) {
            solids.push(Value::String(v.clone()));
        } else {
            t.insert((*k).into(), value(k, v, is_flag(k)));
        }
    }
    if !solids.is_empty() {
        t.insert(SOLIDS.into(), Value::Array(solids));
    }
    t
}

/// Whether a line starts a table (`[x]`, `[[x]]`), and its name.
fn header(line: &str) -> Option<&str> {
    let l = line.trim();
    let inner = l.strip_prefix('[')?;
    let inner = inner.strip_prefix('[').unwrap_or(inner);
    Some(inner.split(']').next().unwrap_or("").trim())
}

/// `text` with its `[screensaver]` table replaced by (or given) `pairs`, the
/// rest untouched. Refused, with the reason, if the file can't be read or
/// anything else in it would change.
pub fn with_screensaver(text: &str, pairs: &[(&str, String)], is_flag: impl Fn(&str) -> bool) -> Result<String, String> {
    let before = parse(text)?;
    let t = table(pairs, is_flag);
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut block = format!("[{TABLE}]{nl}# platomon's settings dialog writes this table{nl}");
    for line in toml::to_string(&t).map_err(|e| e.to_string())?.lines() {
        block += line;
        block += nl;
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = match lines.iter().position(|l| header(l) == Some(TABLE) && !l.trim_start().starts_with("[[")) {
        Some(start) => {
            let rest = &lines[start + 1..];
            // up to the next table, whose own comments stay with it
            let mut len = rest.iter().position(|l| header(l).is_some()).unwrap_or(rest.len());
            if len < rest.len() {
                while len > 0 && (rest[len - 1].trim().is_empty() || rest[len - 1].trim_start().starts_with('#')) {
                    len -= 1;
                }
            }
            let mut out: String = lines[..start].concat();
            out += &block;
            out += &rest[len..].concat();
            out
        }
        None if text.trim().is_empty() => block,
        None => {
            let gap = if text.ends_with('\n') { nl.to_string() } else { format!("{nl}{nl}") };
            format!("{text}{gap}{block}")
        }
    };
    if !out.ends_with('\n') {
        out += nl;
    }
    // the proof: the same file, but for that table
    let mut after = parse(&out)?;
    let mut want = before;
    want.remove(TABLE);
    let ours = after.remove(TABLE);
    if after != want || ours != Some(Value::Table(t)) {
        return Err(format!("the {TABLE} settings in it are written in a way the dialog can't change; write them as a [{TABLE}] table"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screensaver::ScrSettings;

    fn flag(k: &str) -> bool {
        crate::screensaver::is_flag(k)
    }

    fn back(text: &str) -> ScrSettings {
        let pairs = screensaver(text).unwrap().unwrap();
        ScrSettings::from_lookup(|k| pairs.iter().find(|(pk, _)| pk == k).map(|(_, v)| v.clone()))
    }

    /// Every kind of setting, away from its default.
    fn odd() -> ScrSettings {
        let pairs = [
            ("random", "off"),
            ("layout", "solar"),
            ("color", "custom"),
            ("bg_color", "off"),
            ("bg_rotate", "off"),
            ("custom_gradient", "#000000:#ff8800:#ffffff"),
            ("bg_wave_speed", "0.3"),
            ("fps_cap", "144"),
            ("levels", "32"),
            ("custom_ramp", "on"),
            ("ramp", "\" 0123456789\""),
            ("dyn_style", "gradient"),
            ("dyn_intensity", "9"),
            ("tag_color", "#12ab34"),
            ("renderer", "pixels"),
            ("solid1", "cube|cpu:3|cpu|cpu|off|-10"),
            ("solid2", "auto|nic:Ethernet \"2\"|ram"),
            ("tune_orbit_period", "47"),
            ("tune_bg_scroll_x", "0.25"),
            ("split_cpu", "on"),
            ("shift", "off"),
        ];
        ScrSettings::from_lookup(|k| pairs.iter().find(|(pk, _)| *pk == k).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn settings_survive_the_file() {
        for s in [ScrSettings::default(), odd()] {
            let text = with_screensaver("", &s.to_pairs(), flag).unwrap();
            assert_eq!(back(&text), s, "{text}");
            // and again over themselves
            let again = with_screensaver(&text, &s.to_pairs(), flag).unwrap();
            assert_eq!(again, text);
        }
        let text = with_screensaver("", &odd().to_pairs(), flag).unwrap();
        for line in ["random = false", "bg_color = \"off\"", "bg_rotate = \"off\"", "fps_cap = 144", "dyn_intensity = 9"] {
            assert!(text.contains(line), "{line} in\n{text}");
        }
        assert!(text.contains(" 0123456789") && !text.contains("\\\" 0123"), "the ramp as it is: {text}");
    }

    #[test]
    fn the_rest_of_the_file_stays() {
        let file = "# mine\nlayout = \"sphere\"   # a note\nbg_lum = 3.7\n\n[weights]\ncpu = 2.0\n\n# about solids\n[solids]\ncpu = \"cube\"\n";
        let a = with_screensaver(file, &ScrSettings::default().to_pairs(), flag).unwrap();
        assert!(a.starts_with(file), "appended: {a}");
        let b = with_screensaver(&a, &odd().to_pairs(), flag).unwrap();
        assert!(b.starts_with(file));
        assert_eq!(back(&b), odd());
        // between other tables, with comments round it
        let mid = format!("[weights]\ncpu = 2.0\n\n[ {TABLE} ] # old\nrandom = true\n\n# about solids\n[solids]\ncpu = \"cube\"\n");
        let c = with_screensaver(&mid, &odd().to_pairs(), flag).unwrap();
        assert!(c.starts_with("[weights]\ncpu = 2.0\n\n[screensaver]") && c.ends_with("\n# about solids\n[solids]\ncpu = \"cube\"\n"), "{c}");
        assert_eq!(back(&c), odd());
        // Windows line ends stay
        let d = with_screensaver(&file.replace('\n', "\r\n"), &odd().to_pairs(), flag).unwrap();
        assert!(!d.replace("\r\n", "").contains('\n'));
        assert_eq!(back(&d), odd());
        // a byte order mark, no newline at the end
        assert!(with_screensaver("\u{feff}layout = \"line\"", &odd().to_pairs(), flag).is_ok());
        // platomon's own loader takes all of them
        for t in [&a, &b, &c, &d] {
            assert!(crate::config::Config::from_toml(t).is_ok(), "{t}");
        }
    }

    #[test]
    fn what_cant_be_changed_safely_is_refused() {
        let p = ScrSettings::default().to_pairs();
        for bad in [
            "layout = ",
            "screensaver = 3\n",
            "screensaver = { random = true }\n",
            "screensaver.random = true\n",
            "[screensaver.more]\nx = 1\n",
            "[screensaver]\nx = 1\n[screensaver.more]\ny = 2\n",
            "[[screensaver]]\nx = 1\n",
            "t = \"\"\"\n[screensaver]\n\"\"\"\n",
        ] {
            assert!(with_screensaver(bad, &p, flag).is_err(), "{bad}");
        }
        assert_eq!(screensaver("layout = \"line\"\n"), Ok(None));
        assert!(screensaver("x = [").is_err());
        assert!(screensaver("screensaver = 3").is_err());
        // junk inside the table: the defaults
        assert_eq!(back("[screensaver]\nlayout = 7\nsolids = 3\ndyn_lights = -1\nx = {}\nramp = 5\n"), ScrSettings::default());
    }

    #[test]
    fn the_file_is_replaced_in_one_step() {
        let dir = std::env::temp_dir().join(format!("platomon-settings-{}", std::process::id()));
        let p = dir.join("config.toml");
        assert_eq!(read(&p), Ok(String::new()), "none yet");
        write(&p, "a = 1\n").unwrap();
        write(&p, "a = 2\n").unwrap();
        assert_eq!(read(&p).unwrap(), "a = 2\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "nothing left beside it");
        // it can't be written: the reason, and nothing left either
        let blocked = p.join("config.toml");
        assert!(write(&blocked, "x").is_err());
        assert_eq!(read(&p).unwrap(), "a = 2\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

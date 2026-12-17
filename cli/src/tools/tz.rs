//! Time zones by their IANA name (`Asia/Tokyo`), read from the computer's own time zone database: the
//! TZif files of Linux and macOS (`/usr/share/zoneinfo`), or Android's single `tzdata` file. Only the
//! offset at one moment is needed, so this reads the transitions and, past the last one, the rule at the
//! end of the file (`EST5EDT,M3.2.0,M11.1.0`).

use std::path::PathBuf;

use chrono::{Datelike, FixedOffset, NaiveDate, TimeZone, Utc};

/// Folders with one TZif file per zone.
fn zone_dirs() -> Vec<PathBuf> {
    let mut out = vec![];
    if let Some(d) = std::env::var_os("TZDIR").filter(|d| !d.is_empty()) {
        out.push(PathBuf::from(d));
    }
    for d in ["/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/usr/share/lib/zoneinfo", "/etc/zoneinfo"] {
        out.push(PathBuf::from(d));
    }
    out
}

/// Android's database: every zone in one file, with an index.
const ANDROID_TZDATA: [&str; 3] =
    ["/apex/com.android.tzdata/etc/tz/tzdata", "/system/usr/share/zoneinfo/tzdata", "/data/misc/zoneinfo/current/tzdata"];

/// Whether [name] reads as a zone name (and cannot leave the folder).
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 64
        && !name.starts_with('/')
        && name.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'))
}

/// The TZif data of zone [name], if this computer has it.
fn zone_data(name: &str) -> Option<Vec<u8>> {
    if !valid_name(name) {
        return None;
    }
    for dir in zone_dirs() {
        if let Ok(bytes) = std::fs::read(dir.join(name))
            && bytes.starts_with(b"TZif")
        {
            return Some(bytes);
        }
    }
    ANDROID_TZDATA.iter().find_map(|p| std::fs::read(p).ok().and_then(|b| android_zone(&b, name)))
}

fn be32(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be64(b: &[u8], at: usize) -> Option<i64> {
    Some(i64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// The zone [name] out of Android's `tzdata`: a 12-byte version, then the offsets of the index and of
/// the data; each index entry is a 40-byte name, the start (from the data) and the length.
fn android_zone(file: &[u8], name: &str) -> Option<Vec<u8>> {
    if !file.starts_with(b"tzdata") {
        return None;
    }
    let index = usize::try_from(be32(file, 12)?).ok()?;
    let data = usize::try_from(be32(file, 16)?).ok()?;
    let mut at = index;
    while at + 52 <= data {
        let raw = &file[at..at + 40];
        let end = raw.iter().position(|b| *b == 0).unwrap_or(40);
        if &raw[..end] == name.as_bytes() {
            let start = data + usize::try_from(be32(file, at + 40)?).ok()?;
            let len = usize::try_from(be32(file, at + 44)?).ok()?;
            return file.get(start..start + len).map(<[u8]>::to_vec);
        }
        at += 52;
    }
    None
}

/// One local time type of a zone.
#[derive(Clone, Copy, Debug)]
struct Kind {
    offset: i32,
    dst: bool,
}

struct Zone {
    transitions: Vec<i64>,
    kinds_at: Vec<u8>,
    kinds: Vec<Kind>,
    footer: Option<String>,
}

/// Reads a TZif file (version 1, or the 64-bit part of version 2 and later).
fn parse_tzif(b: &[u8]) -> Option<Zone> {
    fn counts(b: &[u8], at: usize) -> Option<[usize; 6]> {
        let mut c = [0usize; 6];
        for (i, slot) in c.iter_mut().enumerate() {
            *slot = usize::try_from(be32(b, at + 20 + 4 * i)?).ok()?;
        }
        Some(c)
    }
    if !b.starts_with(b"TZif") {
        return None;
    }
    let version = *b.get(4)?;
    let [isutc, isstd, leap, time, kinds, chars] = counts(b, 0)?;
    let v1_len = time * 4 + time + kinds * 6 + chars + leap * 8 + isstd + isutc;
    let (base, wide) = if version >= b'2' {
        let at = 44 + v1_len;
        if b.get(at..at + 4)? != b"TZif" {
            return None;
        }
        (at, true)
    } else {
        (0, false)
    };
    let [isutc, isstd, leap, time, kinds, chars] = counts(b, base)?;
    let size = if wide { 8 } else { 4 };
    let mut at = base + 44;
    let mut transitions = Vec::with_capacity(time);
    for i in 0..time {
        transitions.push(if wide { be64(b, at + i * 8)? } else { i64::from(be32(b, at + i * 4)?) });
    }
    at += time * size;
    let kinds_at = b.get(at..at + time)?.to_vec();
    at += time;
    let mut list = Vec::with_capacity(kinds);
    for i in 0..kinds {
        let p = at + i * 6;
        list.push(Kind { offset: be32(b, p)?, dst: *b.get(p + 4)? != 0 });
    }
    at += kinds * 6 + chars + leap * (size + 4) + isstd + isutc;
    let footer = if wide {
        let rest = b.get(at..)?;
        let text = String::from_utf8_lossy(rest);
        text.strip_prefix('\n').and_then(|t| t.split('\n').next()).filter(|t| !t.is_empty()).map(str::to_string)
    } else {
        None
    };
    if list.is_empty() || kinds_at.iter().any(|k| usize::from(*k) >= list.len()) {
        return None;
    }
    Some(Zone { transitions, kinds_at, kinds: list, footer })
}

impl Zone {
    fn offset_at(&self, t: i64) -> Option<i32> {
        let last = self.transitions.last().copied();
        if let (Some(footer), true) = (&self.footer, last.is_none_or(|l| t >= l))
            && let Some(rule) = Rule::parse(footer)
        {
            return Some(rule.offset_at(t));
        }
        match self.transitions.iter().rposition(|x| *x <= t) {
            Some(i) => Some(self.kinds[usize::from(self.kinds_at[i])].offset),
            // before the first transition: the first standard time
            None => Some(self.kinds.iter().find(|k| !k.dst).unwrap_or(&self.kinds[0]).offset),
        }
    }
}

/// A POSIX TZ rule: the standard offset, and when there is summer time, its offset and when it starts
/// and ends (only the `Mm.w.d/time` form, which every zone of the database uses today).
#[derive(Debug, PartialEq)]
struct Rule {
    std: i32,
    dst: Option<(i32, Change, Change)>,
}

#[derive(Debug, PartialEq)]
struct Change {
    month: u32,
    week: u32,
    weekday: u32,
    /// seconds after local midnight
    time: i32,
}

impl Rule {
    fn parse(text: &str) -> Option<Rule> {
        let mut s = text;
        let skip_name = |s: &mut &str| -> Option<()> {
            if let Some(rest) = s.strip_prefix('<') {
                let end = rest.find('>')?;
                *s = &rest[end + 1..];
            } else {
                let end = s.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(s.len());
                if end < 3 {
                    return None;
                }
                *s = &s[end..];
            }
            Some(())
        };
        skip_name(&mut s)?;
        // POSIX offsets are west of UTC: "EST5" is UTC-5
        let std = -hms(&mut s)?;
        if s.is_empty() {
            return Some(Rule { std, dst: None });
        }
        skip_name(&mut s)?;
        let dst_offset = if s.starts_with(',') { std + 3600 } else { -hms(&mut s)? };
        let mut parts = s.strip_prefix(',')?.split(',');
        let start = Change::parse(parts.next()?)?;
        let end = Change::parse(parts.next()?)?;
        Some(Rule { std, dst: Some((dst_offset, start, end)) })
    }

    fn offset_at(&self, t: i64) -> i32 {
        let Some((dst, start, end)) = &self.dst else { return self.std };
        let Some(year) = Utc.timestamp_opt(t + i64::from(self.std), 0).single().map(|d| d.year()) else { return self.std };
        // the moments of the change in UTC: the start is written in standard time, the end in summer time
        let (Some(on), Some(off)) = (start.at(year, self.std), end.at(year, *dst)) else { return self.std };
        let summer = if on < off { t >= on && t < off } else { t >= on || t < off };
        if summer { *dst } else { self.std }
    }
}

impl Change {
    fn parse(text: &str) -> Option<Change> {
        let (date, time) = match text.split_once('/') {
            Some((d, t)) => (d, {
                let mut t = t;
                hms(&mut t)?
            }),
            None => (text, 7200),
        };
        let mut nums = date.strip_prefix('M')?.split('.').map(|n| n.parse::<u32>().ok());
        let (month, week, weekday) = (nums.next()??, nums.next()??, nums.next()??);
        ((1..=12).contains(&month) && (1..=5).contains(&week) && weekday <= 6).then_some(Change { month, week, weekday, time })
    }

    /// This change in [year], as a UTC timestamp, for a clock [offset] seconds east of UTC.
    fn at(&self, year: i32, offset: i32) -> Option<i64> {
        let first = NaiveDate::from_ymd_opt(year, self.month, 1)?;
        let shift = (7 + self.weekday as i64 - i64::from(first.weekday().num_days_from_sunday())) % 7;
        let mut day = 1 + shift + 7 * (i64::from(self.week) - 1);
        let next =
            if self.month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1)? } else { NaiveDate::from_ymd_opt(year, self.month + 1, 1)? };
        let days_in_month = (next - first).num_days();
        while day > days_in_month {
            day -= 7;
        }
        let midnight = first.and_hms_opt(0, 0, 0)?.and_utc().timestamp() + (day - 1) * 86_400;
        Some(midnight + i64::from(self.time) - i64::from(offset))
    }
}

/// `[+-]hh[:mm[:ss]]` at the start of [s], as seconds; [s] moves past it.
fn hms(s: &mut &str) -> Option<i32> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, *s),
    };
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != ':').unwrap_or(rest.len());
    let mut total = 0i32;
    for (i, part) in rest[..end].split(':').enumerate().take(3) {
        let n: i32 = part.parse().ok()?;
        total += n * [3600, 60, 1][i];
    }
    *s = &rest[end..];
    Some(sign * total)
}

/// The UTC offset of zone [name] at the UNIX time [t]; None when this computer does not know the zone.
pub fn offset_at(name: &str, t: i64) -> Option<FixedOffset> {
    if name == "UTC" || name == "Etc/UTC" || name == "GMT" {
        return FixedOffset::east_opt(0);
    }
    let zone = parse_tzif(&zone_data(name)?)?;
    FixedOffset::east_opt(zone.offset_at(t)?)
}

/// The IANA name of this computer's own time zone, when it can be told (`TZ`, or where `/etc/localtime`
/// points to).
pub fn local_name() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if valid_name(tz) && tz.contains('/') {
            return Some(tz.to_string());
        }
    }
    let target = std::fs::read_link("/etc/localtime").ok()?;
    let text = target.to_string_lossy();
    let at = text.find("zoneinfo/")?;
    let name = &text[at + "zoneinfo/".len()..];
    valid_name(name).then(|| name.to_string())
}

/// `UTC+09:00`.
pub fn offset_name(o: FixedOffset) -> String {
    let secs = o.local_minus_utc();
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.abs();
    format!("UTC{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posix_rules_are_read() {
        assert_eq!(Rule::parse("JST-9"), Some(Rule { std: 9 * 3600, dst: None }));
        assert_eq!(Rule::parse("<+0530>-5:30"), Some(Rule { std: 5 * 3600 + 1800, dst: None }));
        let ny = Rule::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2026: summer time from 8 March 07:00 UTC to 1 November 06:00 UTC
        let t = |y, m, d, h| Utc.with_ymd_and_hms(y, m, d, h, 0, 0).unwrap().timestamp();
        assert_eq!(ny.offset_at(t(2026, 3, 8, 6)), -5 * 3600);
        assert_eq!(ny.offset_at(t(2026, 3, 8, 7)), -4 * 3600);
        assert_eq!(ny.offset_at(t(2026, 11, 1, 5)), -4 * 3600);
        assert_eq!(ny.offset_at(t(2026, 11, 1, 6)), -5 * 3600);
        // the southern half: summer time spans the new year
        let syd = Rule::parse("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        assert_eq!(syd.offset_at(t(2026, 1, 10, 0)), 11 * 3600);
        assert_eq!(syd.offset_at(t(2026, 6, 10, 0)), 10 * 3600);
        // "the last Sunday" (week 5) in a month with four
        let eu = Rule::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(eu.offset_at(t(2026, 3, 29, 0)), 3600);
        assert_eq!(eu.offset_at(t(2026, 3, 29, 1)), 7200);
    }

    #[test]
    fn a_tzif_file_is_read() {
        // version 2: no 32-bit data, one transition in the 64-bit part (to +09:00 at 0), and a footer
        let mut f = b"TZif2".to_vec();
        f.extend([0u8; 15]);
        f.extend([0u8; 24]); // all counts zero in the first header
        f.extend(b"TZif2");
        f.extend([0u8; 15]);
        for n in [0u32, 0, 0, 1, 2, 8] {
            f.extend(n.to_be_bytes());
        }
        f.extend(0i64.to_be_bytes());
        f.push(1);
        f.extend(0i32.to_be_bytes());
        f.extend([0, 0]);
        f.extend((9 * 3600i32).to_be_bytes());
        f.extend([0, 4]);
        f.extend(b"LMT\0JST\0");
        f.extend(b"\nJST-9\n");
        let zone = parse_tzif(&f).unwrap();
        assert_eq!(zone.offset_at(-10), Some(0));
        assert_eq!(zone.offset_at(1_000_000), Some(9 * 3600));
        // the same file inside an Android database
        let mut android = b"tzdata2026a\0".to_vec();
        android.extend(24i32.to_be_bytes());
        android.extend((24 + 52i32).to_be_bytes());
        android.extend(0i32.to_be_bytes());
        let mut name = b"Asia/Tokyo".to_vec();
        name.resize(40, 0);
        android.extend(name);
        android.extend(0i32.to_be_bytes());
        android.extend((f.len() as i32).to_be_bytes());
        android.extend(0i32.to_be_bytes());
        android.extend(&f);
        assert_eq!(android_zone(&android, "Asia/Tokyo"), Some(f.clone()));
        assert_eq!(android_zone(&android, "Asia/Seoul"), None);
    }

    #[test]
    fn names_cannot_leave_the_folder() {
        assert!(valid_name("America/Argentina/Buenos_Aires"));
        assert!(valid_name("Etc/GMT+9"));
        assert!(!valid_name("../etc/passwd"));
        assert!(!valid_name("/etc/passwd"));
        assert!(!valid_name("Asia//Tokyo"));
        assert_eq!(offset_name(FixedOffset::east_opt(-(3 * 3600 + 1800)).unwrap()), "UTC-03:30");
    }
}

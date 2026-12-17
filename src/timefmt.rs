//! Fechas en hora local y en español, y lectura de "desde cuándo".

use anyhow::{Result, bail};
use jiff::{Timestamp, ZonedDateTime as Zoned, tz::TimeZone};

const DIAS: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];
const MESES: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic",
];

pub fn now() -> i64 {
    Timestamp::now().as_second()
}

pub fn local(ts: i64) -> Zoned {
    Timestamp::from_second(ts)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned_datetime(TimeZone::system())
}

/// "mar 15 dic 2026"
pub fn day(ts: i64) -> String {
    let z = local(ts);
    format!(
        "{} {} {} {}",
        DIAS[z.weekday().to_monday_zero_offset() as usize],
        z.day(),
        MESES[(z.month() - 1) as usize],
        z.year()
    )
}

/// "21:04"
pub fn hm(ts: i64) -> String {
    let z = local(ts);
    format!("{:02}:{:02}", z.hour(), z.minute())
}

/// "15 dic 2026 21:04"
pub fn day_hm(ts: i64) -> String {
    let z = local(ts);
    format!(
        "{} {} {} {:02}:{:02}",
        z.day(),
        MESES[(z.month() - 1) as usize],
        z.year(),
        z.hour(),
        z.minute()
    )
}

/// Hora local (año, mes, día, hora, minuto, segundo) a segundos Unix.
pub fn from_local(y: i16, mo: i8, d: i8, h: i8, mi: i8, s: i8) -> Result<i64> {
    let dt = jiff::civil::DateTime::new(y, mo, d, h, mi, s, 0)?;
    Ok(dt.to_zoned_datetime(TimeZone::system())?.timestamp().as_second())
}

/// Acepta "24h", "7d", "30m", "hoy", "ayer", "2026-12-15", "2026-12-15 21:00"
/// o segundos Unix.
pub fn parse_when(input: &str) -> Result<i64> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        bail!("fecha vacía");
    }
    let today = || -> Result<i64> {
        let z = Zoned::now();
        from_local(z.year(), z.month(), z.day(), 0, 0, 0)
    };
    match s.as_str() {
        "hoy" | "today" => return today(),
        "ayer" | "yesterday" => return Ok(today()? - 86_400),
        "ahora" | "now" => return Ok(now()),
        _ => {}
    }
    if let Some(unit) = s.chars().last().filter(|c| "mhdsw".contains(*c)) {
        if let Ok(n) = s[..s.len() - 1].trim().parse::<i64>() {
            let secs = match unit {
                's' => 1,
                'm' => 60,
                'h' => 3_600,
                'd' => 86_400,
                _ => 604_800,
            };
            return Ok(now() - n * secs);
        }
    }
    if s.len() >= 9 && s.chars().all(|c| c.is_ascii_digit()) {
        return Ok(s.parse()?);
    }
    let nums: Vec<i64> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    if nums.len() >= 3 && nums[0] > 1900 {
        let g = |i: usize| nums.get(i).copied().unwrap_or(0);
        return from_local(g(0) as i16, g(1) as i8, g(2) as i8, g(3) as i8, g(4) as i8, g(5) as i8);
    }
    bail!("no entiendo la fecha «{input}». Usa 24h, 7d, hoy, ayer o 2026-12-15 21:00")
}

/// "0:48"
pub fn duration(secs: i64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

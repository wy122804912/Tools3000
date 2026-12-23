//! Offline Cron expression parser supporting Linux 5-field, Spring/Quartz 6-field,
//! and Quartz 7-field (with year) expressions.
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike, Weekday};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CronAnalysis {
    pub flavor: String,
    pub chinese_summary: String,
    pub next_runs: Vec<String>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CronFlavor {
    #[default]
    Linux5,
    SpringQuartz6,
    Quartz7,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CronScheduleKind {
    EveryNSeconds,
    #[default]
    EveryNMinutes,
    HourlyAtMinute,
    DailyAt,
    WeeklyAt,
    MonthlyAtDay,
    MonthlyLastDay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CronWeekdayChoice {
    #[default]
    Workdays,
    Weekend,
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl CronWeekdayChoice {
    pub const ALL: [CronWeekdayChoice; 9] = [
        Self::Workdays,
        Self::Weekend,
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];

    pub fn token(self, quartz: bool) -> &'static str {
        match (self, quartz) {
            (Self::Workdays, true) => "MON-FRI",
            (Self::Workdays, false) => "1-5",
            (Self::Weekend, true) => "SAT,SUN",
            (Self::Weekend, false) => "0,6",
            (Self::Mon, true) => "MON",
            (Self::Mon, false) => "1",
            (Self::Tue, true) => "TUE",
            (Self::Tue, false) => "2",
            (Self::Wed, true) => "WED",
            (Self::Wed, false) => "3",
            (Self::Thu, true) => "THU",
            (Self::Thu, false) => "4",
            (Self::Fri, true) => "FRI",
            (Self::Fri, false) => "5",
            (Self::Sat, true) => "SAT",
            (Self::Sat, false) => "6",
            (Self::Sun, true) => "SUN",
            (Self::Sun, false) => "0",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronBuilderSpec {
    pub flavor: CronFlavor,
    pub kind: CronScheduleKind,
    pub interval: u32,
    pub second: u32,
    pub minute: u32,
    pub hour: u32,
    pub day: u32,
    pub weekday: CronWeekdayChoice,
    pub year: String,
}

impl Default for CronBuilderSpec {
    fn default() -> Self {
        Self {
            flavor: CronFlavor::Linux5,
            kind: CronScheduleKind::EveryNMinutes,
            interval: 5,
            second: 0,
            minute: 0,
            hour: 9,
            day: 1,
            weekday: CronWeekdayChoice::Workdays,
            year: "*".to_string(),
        }
    }
}

pub fn build_cron(spec: &CronBuilderSpec) -> String {
    let effective_flavor = match spec.kind {
        CronScheduleKind::EveryNSeconds | CronScheduleKind::MonthlyLastDay => {
            if spec.flavor == CronFlavor::Linux5 {
                CronFlavor::SpringQuartz6
            } else {
                spec.flavor
            }
        }
        _ => spec.flavor,
    };
    let quartz = effective_flavor != CronFlavor::Linux5;
    let iv = spec.interval.clamp(1, 59);
    let sec = spec.second.min(59);
    let min = spec.minute.min(59);
    let hr = spec.hour.min(23);
    let day = spec.day.clamp(1, 31);

    let core = match (spec.kind, quartz) {
        (CronScheduleKind::EveryNSeconds, _) => format!("0/{iv} * * * * ?"),
        (CronScheduleKind::EveryNMinutes, false) => format!("*/{iv} * * * *"),
        (CronScheduleKind::EveryNMinutes, true) => format!("{sec} 0/{iv} * * * ?"),
        (CronScheduleKind::HourlyAtMinute, false) => format!("{min} * * * *"),
        (CronScheduleKind::HourlyAtMinute, true) => format!("{sec} {min} * * * ?"),
        (CronScheduleKind::DailyAt, false) => format!("{min} {hr} * * *"),
        (CronScheduleKind::DailyAt, true) => format!("{sec} {min} {hr} * * ?"),
        (CronScheduleKind::WeeklyAt, false) => {
            format!("{min} {hr} * * {}", spec.weekday.token(false))
        }
        (CronScheduleKind::WeeklyAt, true) => {
            format!("{sec} {min} {hr} ? * {}", spec.weekday.token(true))
        }
        (CronScheduleKind::MonthlyAtDay, false) => format!("{min} {hr} {day} * *"),
        (CronScheduleKind::MonthlyAtDay, true) => format!("{sec} {min} {hr} {day} * ?"),
        (CronScheduleKind::MonthlyLastDay, _) => format!("{sec} {min} {hr} L * ?"),
    };

    if effective_flavor == CronFlavor::Quartz7 {
        let y = if spec.year.trim().is_empty() {
            "*"
        } else {
            spec.year.trim()
        };
        format!("{core} {y}")
    } else {
        core
    }
}

pub const CRON_PRESETS: &[(&str, &str)] = &[
    ("*/5 * * * *", "5m"),
    ("0 * * * *", "1h"),
    ("0 0 * * *", "00:00"),
    ("0 9 * * 1-5", "09:00 Mon-Fri"),
    ("0/30 * * * * ?", "30s"),
    ("0 0/15 * * * ?", "15m"),
    ("0 0 2 * * ?", "02:00"),
    ("0 0 12 ? * MON-FRI", "12:00 Mon-Fri"),
    ("0 0 0 L * ?", "Month End"),
];

#[derive(Clone, Debug)]
enum FieldSpec {
    Any,
    LastDay,
    LastWeekday(u32),
    Set(Vec<u32>),
}

impl FieldSpec {
    fn matches(&self, value: u32, date: Option<NaiveDate>) -> bool {
        match self {
            FieldSpec::Any => true,
            FieldSpec::LastDay => {
                if let Some(d) = date {
                    d.day() == last_day_of_month(d.year(), d.month())
                } else {
                    false
                }
            }
            FieldSpec::LastWeekday(target_dow) => {
                if let Some(d) = date {
                    d.weekday().num_days_from_sunday() == *target_dow
                        && d.day() + 7 > last_day_of_month(d.year(), d.month())
                } else {
                    false
                }
            }
            FieldSpec::Set(vals) => vals.binary_search(&value).is_ok(),
        }
    }
}

fn last_day_of_month(year: i32, month: u32) -> u32 {
    let (ny, nm) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .and_then(|d| d.pred_opt())
        .map_or(28, |d| d.day())
}

fn map_month(tok: &str) -> Option<u32> {
    match tok.to_ascii_uppercase().as_str() {
        "JAN" => Some(1),
        "FEB" => Some(2),
        "MAR" => Some(3),
        "APR" => Some(4),
        "MAY" => Some(5),
        "JUN" => Some(6),
        "JUL" => Some(7),
        "AUG" => Some(8),
        "SEP" => Some(9),
        "OCT" => Some(10),
        "NOV" => Some(11),
        "DEC" => Some(12),
        _ => tok.parse::<u32>().ok(),
    }
}

fn map_dow(tok: &str, quartz: bool) -> Option<u32> {
    let u = tok.to_ascii_uppercase();
    if quartz {
        // Quartz: 1=SUN..7=SAT (normalized to 0=SUN..6=SAT)
        match u.as_str() {
            "SUN" => Some(0),
            "MON" => Some(1),
            "TUE" => Some(2),
            "WED" => Some(3),
            "THU" => Some(4),
            "FRI" => Some(5),
            "SAT" => Some(6),
            _ => {
                let n = u.parse::<u32>().ok()?;
                if (1..=7).contains(&n) {
                    Some(n - 1)
                } else {
                    None
                }
            }
        }
    } else {
        // Linux: 0 or 7 = SUN, 1=MON..6=SAT
        match u.as_str() {
            "SUN" => Some(0),
            "MON" => Some(1),
            "TUE" => Some(2),
            "WED" => Some(3),
            "THU" => Some(4),
            "FRI" => Some(5),
            "SAT" => Some(6),
            _ => {
                let n = u.parse::<u32>().ok()?;
                if n == 7 {
                    Some(0)
                } else if n <= 6 {
                    Some(n)
                } else {
                    None
                }
            }
        }
    }
}

fn parse_field(raw: &str, min: u32, max: u32, kind: &str, quartz: bool) -> Result<FieldSpec, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(format!("{kind}: empty field"));
    }
    if s == "*" || s == "?" {
        return Ok(FieldSpec::Any);
    }
    let upper = s.to_ascii_uppercase();
    if kind == "dom" && upper == "L" {
        return Ok(FieldSpec::LastDay);
    }
    if kind == "dow" && upper.ends_with('L') && upper.len() >= 2 {
        let prefix = &upper[..upper.len() - 1];
        if let Some(dow) = map_dow(prefix, quartz) {
            return Ok(FieldSpec::LastWeekday(dow));
        }
    }
    let parse_num = |t: &str| -> Result<u32, String> {
        let val = match kind {
            "mon" => map_month(t),
            "dow" => map_dow(t, quartz),
            _ => t.parse::<u32>().ok(),
        }
        .ok_or_else(|| format!("{kind}: invalid value {t}"))?;
        if val < min || val > max {
            return Err(format!("{kind}: out of range ({min}..={max}): {val}"));
        }
        Ok(val)
    };

    let mut values: Vec<u32> = Vec::new();
    for part in s.split(',') {
        let part = part.trim();
        let (range_part, step) = if let Some((l, r)) = part.split_once('/') {
            let st = r
                .parse::<u32>()
                .ok()
                .filter(|&n| n >= 1)
                .ok_or_else(|| format!("{kind}: invalid step {r}"))?;
            (l.trim(), st)
        } else {
            (part, 1u32)
        };
        let (start, end) = if range_part == "*" || range_part == "?" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_num(a.trim())?;
            let eb = parse_num(b.trim())?;
            if sa > eb {
                return Err(format!("{kind}: range start > end: {range_part}"));
            }
            (sa, eb)
        } else {
            let v = parse_num(range_part)?;
            if step > 1 {
                (v, max)
            } else {
                (v, v)
            }
        };
        let mut cur = start;
        while cur <= end {
            values.push(cur);
            match cur.checked_add(step) {
                Some(n) => cur = n,
                None => break,
            }
        }
    }
    values.sort_unstable();
    values.dedup();
    if values.is_empty() {
        return Err(format!("{kind}: no valid value in {raw}"));
    }
    Ok(FieldSpec::Set(values))
}

fn describe_field(raw: &str, unit: &str, kind: &str) -> String {
    let s = raw.trim();
    if s == "*" || s == "?" {
        return String::new();
    }
    if kind == "dom" && s.eq_ignore_ascii_case("L") {
        return "last day of month".to_string();
    }
    if let Some((base, step)) = s.split_once('/') {
        if base == "*" || base == "0" {
            return format!("every {step} {unit}");
        }
        return format!("every {step} {unit} from {base}");
    }
    if s.contains('-') {
        return format!("{unit} {s}");
    }
    if kind == "dow" {
        return format!("weekday {s}");
    }
    format!("{unit} {s}")
}

fn weekday_short(w: Weekday) -> &'static str {
    match w {
        Weekday::Mon => "Mon",
        Weekday::Tue => "Tue",
        Weekday::Wed => "Wed",
        Weekday::Thu => "Thu",
        Weekday::Fri => "Fri",
        Weekday::Sat => "Sat",
        Weekday::Sun => "Sun",
    }
}

pub fn analyze_cron(expr: &str) -> CronAnalysis {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return CronAnalysis {
            error: Some("Enter a 5-field Linux or 6/7-field Spring/Quartz cron expression".to_string()),
            ..Default::default()
        };
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if !matches!(parts.len(), 5 | 6 | 7) {
        return CronAnalysis {
            error: Some(format!(
                "Expected 5, 6, or 7 fields, got {}",
                parts.len()
            )),
            ..Default::default()
        };
    }

    let (flavor, quartz, sec_raw, min_raw, hour_raw, dom_raw, mon_raw, dow_raw, year_raw) =
        match parts.len() {
            5 => (
                "Linux 5-field (min hour dom mon dow)",
                false,
                "0",
                parts[0],
                parts[1],
                parts[2],
                parts[3],
                parts[4],
                None,
            ),
            6 => (
                "Spring / Quartz 6-field (sec min hour dom mon dow)",
                true,
                parts[0],
                parts[1],
                parts[2],
                parts[3],
                parts[4],
                parts[5],
                None,
            ),
            _ => (
                "Quartz 7-field (sec min hour dom mon dow year)",
                true,
                parts[0],
                parts[1],
                parts[2],
                parts[3],
                parts[4],
                parts[5],
                Some(parts[6]),
            ),
        };

    let parsed = (|| -> Result<(FieldSpec, FieldSpec, FieldSpec, FieldSpec, FieldSpec, FieldSpec, Option<FieldSpec>), String> {
        let sec = parse_field(sec_raw, 0, 59, "sec", quartz)?;
        let min = parse_field(min_raw, 0, 59, "min", quartz)?;
        let hour = parse_field(hour_raw, 0, 23, "hour", quartz)?;
        let dom = parse_field(dom_raw, 1, 31, "dom", quartz)?;
        let mon = parse_field(mon_raw, 1, 12, "mon", quartz)?;
        let dow = parse_field(dow_raw, 0, 6, "dow", quartz)?;
        let year = match year_raw {
            Some(y) => Some(parse_field(y, 1970, 2099, "year", quartz)?),
            None => None,
        };
        Ok((sec, min, hour, dom, mon, dow, year))
    })();

    let (sec, min, hour, dom, mon, dow, year) = match parsed {
        Ok(v) => v,
        Err(e) => {
            return CronAnalysis {
                flavor: flavor.to_string(),
                error: Some(e),
                ..Default::default()
            };
        }
    };

    let now_naive = Local::now().naive_local();
    let start = (now_naive + Duration::seconds(1))
        .with_nanosecond(0)
        .unwrap_or(now_naive);
    let next_runs = compute_next_runs(start, &sec, &min, &hour, &dom, &mon, &dow, year.as_ref(), 10);

    let mut summary_parts = Vec::new();
    if let Some(y) = year_raw {
        let d = describe_field(y, "year", "year");
        if !d.is_empty() {
            summary_parts.push(d);
        }
    }
    for (raw, unit, kind) in [
        (mon_raw, "month", "mon"),
        (dom_raw, "day", "dom"),
        (dow_raw, "dow", "dow"),
        (hour_raw, "hour", "hour"),
        (min_raw, "min", "min"),
        (sec_raw, "sec", "sec"),
    ] {
        let desc = describe_field(raw, unit, kind);
        if !desc.is_empty() {
            summary_parts.push(desc);
        }
    }
    let chinese_summary = if summary_parts.is_empty() {
        if quartz {
            "Every second".to_string()
        } else {
            "Every minute".to_string()
        }
    } else {
        summary_parts.join(" · ")
    };

    CronAnalysis {
        flavor: flavor.to_string(),
        chinese_summary,
        next_runs,
        error: None,
    }
}

pub fn looks_like_cron(expr: &str) -> bool {
    let trimmed = expr.trim();
    if trimmed.contains('\n') || trimmed.len() > 80 {
        return false;
    }
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if !matches!(parts.len(), 5 | 6 | 7) {
        return false;
    }
    let has_cron_symbol = trimmed.contains('*') || trimmed.contains('?') || trimmed.contains('/');
    has_cron_symbol && analyze_cron(trimmed).error.is_none()
}

#[allow(clippy::too_many_arguments)]
fn compute_next_runs(
    start: NaiveDateTime,
    sec: &FieldSpec,
    min: &FieldSpec,
    hour: &FieldSpec,
    dom: &FieldSpec,
    mon: &FieldSpec,
    dow: &FieldSpec,
    year: Option<&FieldSpec>,
    limit: usize,
) -> Vec<String> {
    let mut results = Vec::with_capacity(limit);
    let mut cur = start;
    let max_year = start.year() + 5;
    let mut steps = 0usize;

    while results.len() < limit && cur.year() <= max_year && steps < 500_000 {
        steps += 1;
        if let Some(y_spec) = year {
            if !y_spec.matches(cur.year() as u32, None) {
                if let Some(next) = NaiveDate::from_ymd_opt(cur.year() + 1, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0)) {
                    cur = next;
                    continue;
                }
                break;
            }
        }
        if !mon.matches(cur.month(), None) {
            let (ny, nm) = if cur.month() == 12 {
                (cur.year() + 1, 1)
            } else {
                (cur.year(), cur.month() + 1)
            };
            if let Some(next) = NaiveDate::from_ymd_opt(ny, nm, 1).and_then(|d| d.and_hms_opt(0, 0, 0)) {
                cur = next;
                continue;
            }
            break;
        }
        let d = cur.date();
        let dom_ok = dom.matches(d.day(), Some(d));
        let dow_ok = dow.matches(d.weekday().num_days_from_sunday(), Some(d));
        if !(dom_ok && dow_ok) {
            if let Some(next) = d.succ_opt().and_then(|nd| nd.and_hms_opt(0, 0, 0)) {
                cur = next;
                continue;
            }
            break;
        }
        if !hour.matches(cur.hour(), None) {
            cur = (cur + Duration::hours(1))
                .date()
                .and_hms_opt((cur + Duration::hours(1)).hour(), 0, 0)
                .unwrap_or(cur + Duration::hours(1));
            continue;
        }
        if !min.matches(cur.minute(), None) {
            let next = cur + Duration::minutes(1);
            cur = next
                .date()
                .and_hms_opt(next.hour(), next.minute(), 0)
                .unwrap_or(next);
            continue;
        }
        if !sec.matches(cur.second(), None) {
            cur += Duration::seconds(1);
            continue;
        }

        let display = Local
            .from_local_datetime(&cur)
            .single()
            .map(|dt| {
                format!(
                    "{} ({})",
                    dt.format("%Y-%m-%d %H:%M:%S"),
                    weekday_short(dt.weekday())
                )
            })
            .unwrap_or_else(|| {
                format!(
                    "{} ({})",
                    cur.format("%Y-%m-%d %H:%M:%S"),
                    weekday_short(cur.weekday())
                )
            });
        results.push(display);
        cur += Duration::seconds(1);
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_linux_5_and_spring_6_and_quartz_7() {
        let linux = analyze_cron("*/5 * * * *");
        assert!(linux.error.is_none(), "{:?}", linux.error);
        assert_eq!(linux.next_runs.len(), 10);
        assert!(linux.flavor.contains("5-field"));

        let spring = analyze_cron("0 0/15 * * * ?");
        assert!(spring.error.is_none(), "{:?}", spring.error);
        assert_eq!(spring.next_runs.len(), 10);
        assert!(spring.flavor.contains("6-field"));

        let quartz = analyze_cron("0 30 9 ? * MON-FRI 2026-2030");
        assert!(quartz.error.is_none(), "{:?}", quartz.error);
        assert_eq!(quartz.next_runs.len(), 10);
        assert!(quartz.flavor.contains("7-field"));
    }

    #[test]
    fn supports_last_day_and_rejects_invalid_expr() {
        let last = analyze_cron("0 0 0 L * ?");
        assert!(last.error.is_none());
        assert_eq!(last.next_runs.len(), 10);
        assert!(last.chinese_summary.contains("last day"));

        assert!(analyze_cron("bad cron").error.is_some());
        assert!(analyze_cron("99 * * * *").error.is_some());
        assert!(looks_like_cron("*/10 * * * *"));
        assert!(!looks_like_cron("hello world"));
    }

    #[test]
    fn builds_valid_cron_for_all_kinds_and_flavors() {
        let kinds = [
            CronScheduleKind::EveryNSeconds,
            CronScheduleKind::EveryNMinutes,
            CronScheduleKind::HourlyAtMinute,
            CronScheduleKind::DailyAt,
            CronScheduleKind::WeeklyAt,
            CronScheduleKind::MonthlyAtDay,
            CronScheduleKind::MonthlyLastDay,
        ];
        for flavor in [CronFlavor::Linux5, CronFlavor::SpringQuartz6, CronFlavor::Quartz7] {
            for kind in kinds {
                let spec = CronBuilderSpec {
                    flavor,
                    kind,
                    interval: 10,
                    second: 5,
                    minute: 30,
                    hour: 9,
                    day: 15,
                    weekday: CronWeekdayChoice::Workdays,
                    year: "2026-2030".to_string(),
                };
                let expr = build_cron(&spec);
                let res = analyze_cron(&expr);
                assert!(res.error.is_none(), "failed for {:?}/{:?}: {} => {:?}", flavor, kind, expr, res.error);
                assert_eq!(res.next_runs.len(), 10, "expected 10 runs for {expr}");
            }
        }
    }
}

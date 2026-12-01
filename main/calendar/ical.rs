use super::recurrence::Rule;
use alloc::{
    collections::BTreeSet,
    string::{String, ToString},
    vec::Vec,
};
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Weekday};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub uid: Option<String>,
    pub title: String,
    pub all_day: bool,
    pub start: NaiveDateTime, // UTC, including the local midnight of a date-only event
    pub end: NaiveDateTime,
}

#[derive(Default)]
pub(super) struct Agenda {
    pub events: Vec<Event>,
    pub after_midnight: Vec<Event>,
    pub incomplete: bool,
    pub calendar_name: Option<String>,
}

fn last_sunday(year: i32, month: u32) -> NaiveDateTime {
    let end = NaiveDate::from_ymd_opt(year, month, 31).unwrap();
    let days = end.weekday().days_since(Weekday::Sun);
    (end - Duration::days(days.into()))
        .and_hms_opt(1, 0, 0)
        .unwrap()
}

// Matches the clock's EET/EEST rule in weather.rs. Transitions occur at 01:00 UTC.
pub(super) fn vilnius(utc: NaiveDateTime) -> NaiveDateTime {
    let summer = utc >= last_sunday(utc.year(), 3) && utc < last_sunday(utc.year(), 10);
    utc + Duration::hours(if summer { 3 } else { 2 })
}
fn local_utc(wall: NaiveDateTime) -> NaiveDateTime {
    let summer = wall - Duration::hours(3);
    if vilnius(summer) == wall {
        summer
    } else {
        wall - Duration::hours(2)
    }
}
fn datetime(text: &str) -> Option<NaiveDateTime> {
    let v = text.strip_suffix('Z').unwrap_or(text);
    let n = |a, b| v.get(a..b)?.parse::<u32>().ok();
    let date = NaiveDate::from_ymd_opt(n(0, 4)? as i32, n(4, 6)?, n(6, 8)?)?;
    match v.len() {
        8 => Some(date.and_time(NaiveTime::MIN)),
        15 if v.as_bytes()[8] == b'T' => date.and_hms_opt(n(9, 11)?, n(11, 13)?, n(13, 15)?),
        _ => None,
    }
}

// Unfold before decoding, since a fold can split a UTF-8 sequence.
fn unfold(data: &mut [u8]) -> Option<&str> {
    let (mut read, mut written) = (0, 0);
    while read < data.len() {
        if data.get(read..read + 2) == Some(b"\r\n") {
            read += 1;
        }
        if data[read] == b'\n' && matches!(data.get(read + 1), Some(b' ' | b'\t')) {
            read += 2;
            continue;
        }
        data[written] = data[read];
        read += 1;
        written += 1;
    }
    // Normalize only protocol tokens. Titles, IDs and TZID values keep their case.
    for line in data[..written].split_mut(|&b| b == b'\n') {
        if let Some(pos) = line.iter().position(|&b| matches!(b, b':' | b';')) {
            let (key, rest) = line.split_at_mut(pos);
            key.make_ascii_uppercase();
            if rest[0] == b':' && matches!(&*key, b"BEGIN" | b"END" | b"RRULE" | b"STATUS") {
                rest[1..].make_ascii_uppercase();
            }
        }
    }
    core::str::from_utf8(&data[..written]).ok()
}

fn blocks<'a>(
    text: &'a str,
    begin: &'static str,
    end: &'static str,
) -> impl Iterator<Item = &'a str> {
    text.split(begin)
        .skip(1)
        .filter_map(move |part| part.split_once(end).map(|(s, _)| s))
}

fn property<'a>(line: &'a str, key: &str) -> Option<(&'a str, &'a str)> {
    let (params, value) = line.split_once(':')?;
    (params.split(';').next()? == key).then_some((params, value))
}
fn value<'a>(block: &'a str, key: &str) -> Option<&'a str> {
    block
        .lines()
        .find_map(|line| property(line, key).map(|(_, v)| v))
}
fn parameter<'a>(params: &'a str, key: &str) -> Option<&'a str> {
    params
        .split(';')
        .skip(1)
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v.trim_matches('"'))
}
fn offset(value: &str) -> Option<Duration> {
    let hour: i64 = value.get(1..3)?.parse().ok()?;
    let min: i64 = value.get(3..5)?.parse().ok()?;
    if value.len() != 5 || hour > 23 || min > 59 {
        return None;
    }
    let sign = match value.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    Some(Duration::minutes(sign * (hour * 60 + min)))
}

struct Transition<'a> {
    start: NaiveDateTime,
    from: Duration,
    to: Duration,
    rule: Option<Rule<'a>>,
    until: Option<NaiveDateTime>,
    extra: Vec<NaiveDateTime>,
}
impl<'a> Transition<'a> {
    fn parse(block: &'a str) -> Option<Self> {
        let rule = match value(block, "RRULE") {
            Some(r) => Some(Rule::parse(r)?),
            None => None,
        };
        let until = rule.as_ref().and_then(|r| r.until).and_then(datetime);
        Some(Self {
            start: datetime(value(block, "DTSTART")?)?,
            from: offset(value(block, "TZOFFSETFROM")?)?,
            to: offset(value(block, "TZOFFSETTO")?)?,
            rule,
            until,
            extra: block
                .lines()
                .filter_map(|l| property(l, "RDATE"))
                .flat_map(|(_, v)| v.split(','))
                .filter_map(datetime)
                .collect(),
        })
    }
    fn latest(&self, wall: NaiveDateTime) -> Option<NaiveDateTime> {
        let mut latest = self
            .extra
            .iter()
            .copied()
            .chain([self.start])
            .filter(|&d| d <= wall)
            .max();
        if let Some(rule) = &self.rule {
            let limit = wall.min(self.until.map(|u| u + self.from).unwrap_or(wall));
            for year in [limit.year() - 1, limit.year()] {
                // A Google VTIMEZONE uses a single month per annual transition.
                let months = rule.transition_months(self.start.month());
                for &month in &months {
                    for day in 1..=31 {
                        let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
                            break;
                        };
                        let time = date.and_time(self.start.time());
                        if time <= limit && rule.matches(self.start.date(), date) {
                            latest = latest.max(Some(time));
                        }
                    }
                }
            }
        }
        latest
    }
}

struct Zones<'a>(Vec<(&'a str, Vec<Transition<'a>>)>);
impl<'a> Zones<'a> {
    fn new(text: &'a str) -> Self {
        let zones = blocks(text, "\nBEGIN:VTIMEZONE\n", "\nEND:VTIMEZONE")
            .filter_map(|block| {
                let id = value(block, "TZID")?;
                let rules = blocks(block, "\nBEGIN:STANDARD\n", "\nEND:STANDARD")
                    .chain(blocks(block, "\nBEGIN:DAYLIGHT\n", "\nEND:DAYLIGHT"))
                    .map(Transition::parse)
                    .collect::<Option<Vec<_>>>()?;
                Some((id, rules))
            })
            .collect();
        Self(zones)
    }
    fn utc(&self, zone: &str, wall: NaiveDateTime) -> Option<NaiveDateTime> {
        match zone {
            "UTC" | "Etc/UTC" | "GMT" | "Etc/GMT" => return Some(wall),
            "" | "Europe/Vilnius" => return Some(local_utc(wall)),
            _ => {}
        }
        let (_, rules) = self.0.iter().find(|(name, _)| *name == zone)?;
        let offset = rules
            .iter()
            .filter_map(|r| Some((r.latest(wall)?, r.to)))
            .max_by_key(|(d, _)| *d)
            .map(|(_, offset)| offset)
            .or_else(|| rules.iter().min_by_key(|r| r.start).map(|r| r.from))?;
        Some(wall - offset)
    }
}

#[derive(Clone, Copy)]
struct Stamp<'a> {
    wall: NaiveDateTime,
    zone: &'a str,
    all_day: bool,
}
impl<'a> Stamp<'a> {
    fn new(params: &'a str, val: &str) -> Option<Self> {
        let zone = if val.ends_with('Z') {
            "UTC"
        } else {
            parameter(params, "TZID").unwrap_or("")
        };
        Some(Self {
            wall: datetime(val)?,
            zone,
            all_day: val.len() == 8,
        })
    }
    fn utc(&self, zones: &Zones) -> Option<NaiveDateTime> {
        zones.utc(self.zone, self.wall)
    }
}
fn stamp<'a>(block: &'a str, key: &str) -> Option<Stamp<'a>> {
    let (p, v) = block.lines().find_map(|line| property(line, key))?;
    Stamp::new(p, v)
}
fn dates<'a>(block: &'a str, key: &str) -> Vec<Stamp<'a>> {
    block
        .lines()
        .filter_map(|l| property(l, key))
        .flat_map(|(p, v)| v.split(',').filter_map(move |v| Stamp::new(p, v)))
        .collect()
}

enum Span {
    Exact(Duration),
    Nominal { days: i64, seconds: i64 },
}
impl Span {
    fn duration(raw: &str) -> Option<Self> {
        let value = raw.trim_start_matches('+').strip_prefix('P')?;
        let number = |s: &str| s.parse::<u32>().ok().map(i64::from);
        if let Some(weeks) = value.strip_suffix('W') {
            return Some(Self::Nominal {
                days: number(weeks)? * 7,
                seconds: 0,
            });
        }
        let (date, time) = value.split_once('T').unwrap_or((value, ""));
        let days = if date.is_empty() {
            0
        } else {
            number(date.strip_suffix('D')?)?
        };
        let mut rest = time;
        let mut seconds = 0;
        for (unit, scale) in [('H', 3600), ('M', 60), ('S', 1)] {
            if let Some((n, remaining)) = rest.split_once(unit) {
                seconds += number(n)? * scale;
                rest = remaining;
            }
        }
        if !rest.is_empty() || (date.is_empty() && time.is_empty()) {
            return None;
        }
        Some(Self::Nominal { days, seconds })
    }

    fn end(&self, start: Stamp, utc: NaiveDateTime, zones: &Zones) -> Option<NaiveDateTime> {
        match *self {
            Self::Exact(d) => utc.checked_add_signed(d),
            Self::Nominal { days, seconds } => {
                let wall = start.wall.checked_add_signed(Duration::try_days(days)?)?;
                zones
                    .utc(start.zone, wall)?
                    .checked_add_signed(Duration::try_seconds(seconds)?)
            }
        }
    }
}

fn title(raw: &str) -> String {
    let mut chars = raw.chars();
    let mut out = String::new();
    while let Some(c) = chars.next() {
        let c = if c == '\\' {
            match chars.next() {
                Some('n' | 'N') => ' ',
                Some(c) => c,
                None => break,
            }
        } else {
            c
        };
        if !c.is_control() {
            out.push(c);
        }
        if out.len() >= 180 {
            break;
        }
    }
    if out.trim().is_empty() {
        "Untitled event".to_string()
    } else {
        out
    }
}

fn busy_period(period: &str) -> Option<(NaiveDateTime, NaiveDateTime)> {
    let (begin, end) = period.split_once('/')?;
    let begin = datetime(begin.strip_suffix('Z')?)?;
    let end = if let Some(utc) = end.strip_suffix('Z') {
        datetime(utc)?
    } else {
        let Span::Nominal { days, seconds } = Span::duration(end)? else {
            return None;
        };
        begin
            .checked_add_signed(Duration::try_days(days)?)?
            .checked_add_signed(Duration::try_seconds(seconds)?)?
    };
    (end > begin).then_some((begin, end))
}

fn add_busy_periods(text: &str, from: NaiveDateTime, to: NaiveDateTime, agenda: &mut Agenda) {
    let mut windows = blocks(text, "\nBEGIN:VFREEBUSY\n", "\nEND:VFREEBUSY").peekable();
    if windows.peek().is_none() {
        return;
    }
    let mut seen: BTreeSet<_> = agenda
        .events
        .iter()
        .map(|event| (event.start, event.end))
        .collect();
    for block in windows {
        for (params, periods) in block.lines().filter_map(|line| property(line, "FREEBUSY")) {
            if parameter(params, "FBTYPE").is_some_and(|kind| kind.eq_ignore_ascii_case("FREE")) {
                continue;
            }
            for period in periods.split(',') {
                let Some((start, end)) = busy_period(period) else {
                    agenda.incomplete = true;
                    continue;
                };
                if start < to && end > from && seen.insert((start, end)) {
                    agenda.events.push(Event {
                        uid: None,
                        title: "Busy".into(),
                        all_day: false,
                        start,
                        end,
                    });
                }
            }
        }
    }
}

pub(super) fn parse(data: &mut [u8], day: NaiveDate) -> Option<Agenda> {
    let text = unfold(data)?.trim_end();
    if !text.starts_with("BEGIN:VCALENDAR\n") || !text.ends_with("\nEND:VCALENDAR") {
        return None;
    }
    let zones = Zones::new(text);
    // Ignore nested reminders (their SUMMARY is not the event title).
    let events = || {
        blocks(text, "\nBEGIN:VEVENT\n", "\nEND:VEVENT")
            .map(|b| b.split("\nBEGIN:VALARM").next().unwrap())
    };
    let mut overrides = BTreeSet::new();
    for block in events() {
        if let Some(id) = stamp(block, "RECURRENCE-ID").and_then(|s| s.utc(&zones))
            && let Some(uid) = value(block, "UID")
        {
            overrides.insert((uid, id));
        }
    }
    let header = text
        .split_once("\nBEGIN:")
        .map_or(text, |(header, _)| header);
    let mut agenda = Agenda {
        calendar_name: value(header, "X-WR-CALNAME")
            .filter(|s| !s.trim().is_empty())
            .map(title),
        ..Agenda::default()
    };
    let midnight = day.and_time(NaiveTime::MIN);
    let from = local_utc(midnight);
    let next_midnight = local_utc(midnight + Duration::days(1));
    let to = next_midnight + super::REMINDER_LEAD + Duration::seconds(1);
    for block in events().filter(|b| value(b, "STATUS") != Some("CANCELLED")) {
        let Some(start) = stamp(block, "DTSTART") else {
            agenda.incomplete = true;
            continue;
        };
        let Some(first) = start.utc(&zones) else {
            agenda.incomplete = true;
            continue;
        };
        let all_day = start.all_day;
        let end = stamp(block, "DTEND");
        let span = if let Some(end) = end {
            end.utc(&zones).map(|until| {
                if all_day {
                    Span::Nominal {
                        days: (end.wall.date() - start.wall.date()).num_days(),
                        seconds: 0,
                    }
                } else {
                    Span::Exact(until - first)
                }
            })
        } else if let Some(raw) = value(block, "DURATION") {
            Span::duration(raw)
        } else {
            Some(Span::Nominal {
                days: i64::from(all_day),
                seconds: 0,
            })
        };
        let Some((span, duration)) = span.and_then(|s| {
            let d = s.end(start, first, &zones)? - first;
            (d >= Duration::zero()).then_some((s, d))
        }) else {
            agenda.incomplete = true;
            continue;
        };
        let uid = value(block, "UID").unwrap_or("");
        let master = stamp(block, "RECURRENCE-ID").is_none();
        let exceptions: BTreeSet<_> = dates(block, "EXDATE")
            .iter()
            .filter_map(|s| s.utc(&zones))
            .collect();
        let mut seen = BTreeSet::new();
        let mut add = |s: Stamp| {
            let Some(at) = s.utc(&zones) else { return };
            let Some(finish) = span.end(s, at, &zones) else {
                return;
            };
            if at >= to
                || (finish <= from && at < from)
                || exceptions.contains(&at)
                || (master && overrides.contains(&(uid, at)))
                || !seen.insert(at)
            {
                return;
            }
            agenda.events.push(Event {
                uid: (!uid.is_empty()).then(|| uid.to_string()),
                title: title(value(block, "SUMMARY").unwrap_or("")),
                all_day,
                start: at,
                end: finish,
            });
        };
        add(start);
        for extra in dates(block, "RDATE") {
            add(extra);
        }
        if let Some(raw) = value(block, "RRULE") {
            if let Some(rule) = Rule::parse(raw) {
                let until = rule.until.and_then(|v| {
                    Stamp::new("", v).and_then(|mut s| {
                        if !v.ends_with('Z') {
                            s.zone = start.zone;
                        }
                        s.utc(&zones)
                    })
                });
                // A local start in another time zone can be on the adjacent date.
                let first_day = day
                    .checked_sub_signed(Duration::days(duration.num_days() + 2))
                    .unwrap_or(start.wall.date());
                let last_day = day + Duration::days(2);
                if until
                    .is_none_or(|u| u.checked_add_signed(duration).is_none_or(|end| end >= from))
                {
                    rule.visit(start.wall.date(), first_day, last_day, |date| {
                        let candidate = Stamp {
                            wall: date.and_time(start.wall.time()),
                            ..start
                        };
                        if until.is_none_or(|u| candidate.utc(&zones).is_some_and(|at| at <= u)) {
                            add(candidate);
                        }
                    });
                }
            } else {
                agenda.incomplete = true;
            }
        }
    }
    add_busy_periods(text, from, to, &mut agenda);
    agenda.after_midnight = agenda
        .events
        .extract_if(.., |e| e.start >= next_midnight)
        .filter(|e| !e.all_day)
        .collect();
    agenda.events.sort_by_key(|e| (!e.all_day, e.start));
    Some(agenda)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn agenda(day: &str, body: &str) -> Agenda {
        let mut feed =
            format!("BEGIN:VCALENDAR\nVERSION:2.0\n{body}\nEND:VCALENDAR\n").into_bytes();
        parse(&mut feed, datetime(day).unwrap().date()).unwrap()
    }
    fn event(fields: &str) -> String {
        format!("BEGIN:VEVENT\n{fields}\nEND:VEVENT")
    }

    #[test]
    fn reads_mixed_case_events_with_google_dates_and_folded_lines() {
        let mut feed = b"BEGIN:VCALENDAR\r\nX-WR-CALNAME:Studio\r\nBegin:VEvent\r\nDtStart;TzId=Europe/Vilnius:20261130T093000\r\nDtEnd;TzId=Europe/Vilnius:20261130T100000\r\nSummary:Plan\r\n ning\r\nEnd:VEvent\r\nEND:VCALENDAR\r\n".to_vec();
        let a = parse(&mut feed, datetime("20261130").unwrap().date()).unwrap();
        assert_eq!(a.events.len(), 1);
        assert_eq!(a.events[0].title, "Planning");
        assert_eq!(a.events[0].start, datetime("20261130T073000Z").unwrap());
    }

    #[test]
    fn shows_busy_periods_for_today_without_inventing_meeting_details() {
        let body = "BEGIN:VFREEBUSY\nDTSTART:20261101T000000Z\nDTEND:20261201T000000Z\nFREEBUSY:20261129T214500Z/20261129T221500Z,20261130T110000Z/PT30M\nFREEBUSY;FBTYPE=FREE:20261130T130000Z/20261130T140000Z\nFREEBUSY:20261130T220000Z/20261130T230000Z\nEND:VFREEBUSY";
        let a = agenda("20261130", body);
        assert!(!a.incomplete);
        assert_eq!(a.events.len(), 2);
        assert_eq!(a.events[0].title, "Busy");
        assert_eq!(a.events[1].end, datetime("20261130T113000Z").unwrap());
    }

    #[test]
    fn day_boundaries_and_multiday_dates_in_vilnius() {
        let mut feed = String::new();
        for (name, start, end) in [
            ("Ends at midnight", "20261128T210000Z", "20261128T220000Z"),
            ("Overnight", "20261128T213000Z", "20261128T223000Z"),
            ("Late", "20261129T215900Z", "20261129T230000Z"),
            ("Tomorrow", "20261129T220000Z", "20261130T000000Z"),
            ("Weekend", "20261128", "20261130"),
        ] {
            feed.push_str(&event(&format!(
                "DTSTART:{start}\nDTEND:{end}\nSUMMARY:{name}"
            )));
            feed.push('\n');
        }
        let a = agenda("20261129", &feed);
        assert_eq!(
            a.events
                .iter()
                .map(|e| e.title.as_str())
                .collect::<Vec<_>>(),
            ["Weekend", "Overnight", "Late"]
        );
        assert!(!a.incomplete);
        assert_eq!(a.after_midnight.len(), 1);
        assert_eq!(a.after_midnight[0].title, "Tomorrow");
    }

    #[test]
    fn weekly_series_with_cancel_move_exclude_and_extra_date() {
        let master = event(
            "UID:team\nDTSTART;TZID=Europe/Vilnius:20261102T090000\nDTEND;TZID=Europe/Vilnius:20261102T093000\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=10\nEXDATE;TZID=Europe/Vilnius:20261118T090000\nRDATE;TZID=Europe/Vilnius:20261129T090000\nSUMMARY:Stand-up",
        );
        let moved = event(
            "UID:team\nRECURRENCE-ID:20261123T070000Z\nDTSTART:20261124T080000Z\nSUMMARY:Moved",
        );
        let cancelled = event("UID:team\nRECURRENCE-ID:20261125T070000Z\nSTATUS:CANCELLED");
        let body = format!("{moved}\n{master}\n{cancelled}");
        for day in ["20261118", "20261123", "20261125", "20261207"] {
            assert!(agenda(day, &body).events.is_empty(), "{day}");
        }
        for (day, title) in [
            ("20261116", "Stand-up"),
            ("20261124", "Moved"),
            ("20261129", "Stand-up"),
        ] {
            let a = agenda(day, &body);
            assert_eq!(a.events.len(), 1);
            assert_eq!(a.events[0].title, title);
            assert!(!a.incomplete);
        }
    }

    #[test]
    fn feed_timezone_and_recurrence_across_different_dst_dates() {
        let zones = "BEGIN:VTIMEZONE\nTZID:America/New_York\nBEGIN:STANDARD\nDTSTART:19701101T020000\nTZOFFSETFROM:-0400\nTZOFFSETTO:-0500\nRRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\nEND:STANDARD\nBEGIN:DAYLIGHT\nDTSTART:19700308T020000\nTZOFFSETFROM:-0500\nTZOFFSETTO:-0400\nRRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\nEND:DAYLIGHT\nEND:VTIMEZONE";
        let meeting = event(
            "DTSTART;TZID=America/New_York:20260223T090000\nDURATION:PT45M\nRRULE:FREQ=WEEKLY;UNTIL=20260330T130000Z",
        );
        let feed = format!("{meeting}\n{zones}");
        for (date, hour) in [("20260302", 16), ("20260309", 15), ("20260330", 16)] {
            let a = agenda(date, &feed);
            assert!(!a.incomplete);
            assert_eq!(a.events.len(), 1);
            let start = a.events[0].start;
            assert_eq!(
                vilnius(start),
                datetime(date).unwrap() + Duration::hours(hour)
            );
            assert_eq!(a.events[0].end - start, Duration::minutes(45));
        }
        assert!(agenda("20260406", &feed).events.is_empty());
    }

    #[test]
    fn monthly_last_workday_and_folded_utf8_titles() {
        let e = event(
            "DTSTART:20261030T080000Z\nRRULE:FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1\nSUMMARY:Planavimas\\, Ačiū",
        );
        assert!(agenda("20261127", &e).events.is_empty());
        let mut b = format!("BEGIN:VCALENDAR\r\n{e}\r\nEND:VCALENDAR").into_bytes();
        let inside = b.iter().position(|&c| c == 0xc4).unwrap() + 1;
        b.splice(inside..inside, b"\r\n ".iter().copied());
        assert_eq!(
            parse(&mut b, datetime("20261130").unwrap().date())
                .unwrap()
                .events[0]
                .title,
            "Planavimas, Ačiū"
        );
    }

    #[test]
    fn distinguishes_bad_or_partial_feeds_from_an_empty_day() {
        let day = datetime("20261129").unwrap().date();
        assert!(parse(&mut b"BEGIN:VCALENDAR\nVERSION:2.0\n".to_vec(), day).is_none());
        assert!(agenda("20261129", "").events.is_empty());
        let unknown = event("DTSTART;TZID=Unknown:20261129T090000");
        assert!(agenda("20261129", &unknown).incomplete);
        let unsupported = event("DTSTART:20261101T090000Z\nRRULE:FREQ=HOURLY");
        let a = agenda("20261129", &unsupported);
        assert!(a.incomplete && a.events.is_empty());
    }
}

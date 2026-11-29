// The date-based recurrence patterns produced by Google Calendar's repeat editor.
use alloc::vec::Vec;
use chrono::{Datelike, Days, NaiveDate, Weekday};

fn weekday(value: &str) -> Option<Weekday> {
    Some(match value {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

fn month_length(date: NaiveDate) -> i32 {
    (28..=31)
        .rev()
        .find(|&day| date.with_day(day).is_some())
        .unwrap() as i32
}

#[derive(Default)]
pub(super) struct Rule<'a> {
    freq: &'a str,
    interval: i32,
    count: Option<u32>,
    positions: Vec<i32>,
    pub until: Option<&'a str>,
    days: Vec<(i32, Weekday)>,
    month_days: Vec<i32>,
    months: Vec<u32>,
    week_start: Option<Weekday>,
}

impl<'a> Rule<'a> {
    pub fn parse(value: &'a str) -> Option<Self> {
        let mut rule = Self {
            interval: 1,
            ..Default::default()
        };
        for item in value.split(';') {
            let (key, v) = item.split_once('=')?;
            match key {
                "FREQ" if matches!(v, "DAILY" | "WEEKLY" | "MONTHLY" | "YEARLY") => rule.freq = v,
                "INTERVAL" => rule.interval = v.parse().ok().filter(|n| *n > 0)?,
                "COUNT" => rule.count = Some(v.parse().ok().filter(|n| *n > 0)?),
                "UNTIL" => rule.until = Some(v),
                "WKST" => rule.week_start = Some(weekday(v)?),
                "BYDAY" => {
                    for d in v.split(',') {
                        let (num, day) = d.split_at_checked(d.len().checked_sub(2)?)?;
                        let ordinal = if num.is_empty() {
                            0
                        } else {
                            num.parse::<i32>()
                                .ok()
                                .filter(|n| (-5..=5).contains(n) && *n != 0)?
                        };
                        rule.days.push((ordinal, weekday(day)?));
                    }
                }
                "BYSETPOS" => {
                    for p in v.split(',') {
                        rule.positions.push(
                            p.parse()
                                .ok()
                                .filter(|p| (-31..=31).contains(p) && *p != 0)?,
                        );
                    }
                }
                "BYMONTH" => {
                    for m in v.split(',') {
                        rule.months
                            .push(m.parse().ok().filter(|m| (1..=12).contains(m))?);
                    }
                }
                "BYMONTHDAY" => {
                    for d in v.split(',') {
                        rule.month_days.push(
                            d.parse()
                                .ok()
                                .filter(|d| (-31..=31).contains(d) && *d != 0)?,
                        );
                    }
                }
                _ => return None,
            }
        }
        let monthly_set =
            rule.freq == "MONTHLY" || (rule.freq == "YEARLY" && rule.months.len() == 1);
        if !monthly_set && !rule.positions.is_empty() {
            return None;
        }
        if rule.freq.is_empty()
            || (rule.days.iter().any(|(n, _)| *n != 0)
                && !(rule.freq == "MONTHLY" || (rule.freq == "YEARLY" && !rule.months.is_empty())))
        {
            return None;
        }
        Some(rule)
    }

    pub fn matches(&self, start: NaiveDate, date: NaiveDate) -> bool {
        if date < start || !self.matches_filters(date) {
            return false;
        }
        if !self.positions.is_empty() {
            let mut rank = 0;
            let mut count = 0;
            for day in 1..=31 {
                let Some(candidate) = date.with_day(day) else {
                    break;
                };
                if self.matches_filters(candidate) {
                    count += 1;
                    if candidate == date {
                        rank = count;
                    }
                }
            }
            if !self
                .positions
                .iter()
                .any(|&p| p == rank || p == rank - count - 1)
            {
                return false;
            }
        }
        let day = date.day() as i32;
        let years = date.year() - start.year();
        let days = (date - start).num_days() as i32;
        let default_day = self.month_days.is_empty() && self.days.is_empty();
        let period = match self.freq {
            "DAILY" => days,
            "WEEKLY" => {
                if self.days.is_empty() && date.weekday() != start.weekday() {
                    return false;
                }
                let from = start
                    .weekday()
                    .days_since(self.week_start.unwrap_or(Weekday::Mon));
                (days + from as i32) / 7
            }
            "MONTHLY" => {
                if default_day && day != start.day() as i32 {
                    return false;
                }
                years * 12 + date.month() as i32 - start.month() as i32
            }
            "YEARLY" => {
                if default_day && day != start.day() as i32 {
                    return false;
                }
                if default_day && self.months.is_empty() && date.month() != start.month() {
                    return false;
                }
                years
            }
            _ => return false,
        };
        period % self.interval == 0
    }

    fn matches_filters(&self, date: NaiveDate) -> bool {
        if !self.months.is_empty() && !self.months.contains(&date.month()) {
            return false;
        }
        let day = date.day() as i32;
        if !self.month_days.is_empty()
            && !self
                .month_days
                .iter()
                .any(|&n| n == day || (n < 0 && month_length(date) + 1 + n == day))
        {
            return false;
        }
        if !self.days.is_empty()
            && !self.days.iter().any(|&(n, wd)| {
                date.weekday() == wd
                    && (n == 0
                        || n == (day - 1) / 7 + 1
                        || n == -((month_length(date) - day) / 7 + 1))
            })
        {
            return false;
        }
        true
    }

    pub fn transition_months(&self, default: u32) -> Vec<u32> {
        if self.months.is_empty() {
            alloc::vec![default]
        } else {
            self.months.clone()
        }
    }

    pub fn visit(
        &self,
        start: NaiveDate,
        first: NaiveDate,
        last: NaiveDate,
        mut emit: impl FnMut(NaiveDate),
    ) {
        // COUNT counts occurrences before the requested window as well.
        let mut date = if self.count.is_some() {
            start
        } else {
            first.max(start)
        };
        let mut seen = 0;
        while date <= last {
            if date == start || self.matches(start, date) {
                seen += 1;
                if date >= first {
                    emit(date);
                }
                if self.count == Some(seen) {
                    break;
                }
            }
            let Some(next) = date.checked_add_days(Days::new(1)) else {
                break;
            };
            date = next;
        }
    }
}

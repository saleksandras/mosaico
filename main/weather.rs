use core::ffi::CStr;
use serde::Deserialize;

pub const CITY: &str = "Vilnius";
pub const LOCAL_TZ: &CStr = c"EET-2EEST,M3.5.0/3,M10.5.0/4";
pub const URL: &CStr = c"https://api.open-meteo.com/v1/forecast?latitude=54.6872&longitude=25.2797&current=temperature_2m,weather_code,is_day&daily=temperature_2m_max,temperature_2m_min&timezone=Europe%2FVilnius&forecast_days=1";

#[derive(Deserialize)]
struct Response<'a> {
    current: Current,
    #[serde(borrow)]
    daily: Daily<'a>,
}

#[derive(Deserialize)]
struct Current {
    temperature_2m: f32,
    weather_code: u8,
    is_day: u8,
}

#[derive(Deserialize)]
struct Daily<'a> {
    #[serde(borrow)]
    time: [&'a str; 1],
    temperature_2m_max: [f32; 1],
    temperature_2m_min: [f32; 1],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Symbol {
    Sun,
    Moon,
    PartlyCloudy,
    PartlyCloudyNight,
    Cloud,
    Fog,
    Rain,
    Snow,
    Storm,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Forecast {
    pub date: i32,
    pub degrees: i32,
    pub high: i32,
    pub low: i32,
    pub condition: &'static CStr,
    pub symbol: Symbol,
}

fn conditions(code: u8, day: bool) -> Option<(&'static CStr, Symbol)> {
    use Symbol::*;
    Some(match code {
        0 => {
            if day {
                (c"Clear", Sun)
            } else {
                (c"Clear", Moon)
            }
        }
        1 | 2 => (
            if code == 1 {
                c"Mainly clear"
            } else {
                c"Partly cloudy"
            },
            if day { PartlyCloudy } else { PartlyCloudyNight },
        ),
        3 => (c"Cloudy", Cloud),
        45 | 48 => (c"Fog", Fog),
        51 | 53 | 55 => (c"Drizzle", Rain),
        56 | 57 => (c"Freezing drizzle", Rain),
        61 | 63 | 65 => (c"Rain", Rain),
        66 | 67 => (c"Freezing rain", Rain),
        71 | 73 | 75 | 77 => (c"Snow", Snow),
        80..=82 => (c"Rain showers", Rain),
        85 | 86 => (c"Snow showers", Snow),
        95 | 96 | 99 => (c"Thunderstorm", Storm),
        _ => return None,
    })
}

fn degrees(value: f32) -> Option<i32> {
    if !(-110.0..=80.0).contains(&value) {
        return None;
    }
    Some(if value < 0.0 {
        value - 0.5
    } else {
        value + 0.5
    } as i32)
}

pub fn parse(body: &[u8]) -> Option<Forecast> {
    let response: Response<'_> = serde_json::from_slice(body).ok()?;
    let Current {
        temperature_2m,
        weather_code,
        is_day,
    } = response.current;
    if is_day > 1 {
        return None;
    }
    let (condition, symbol) = conditions(weather_code, is_day == 1)?;
    let date = response.daily.time[0].as_bytes();
    if date.len() != 10 || date[4] != b'-' || date[7] != b'-' {
        return None;
    }
    let mut ymd = 0;
    for (i, &b) in date.iter().enumerate() {
        if i == 4 || i == 7 {
            continue;
        }
        if !b.is_ascii_digit() {
            return None;
        }
        ymd = ymd * 10 + i32::from(b - b'0');
    }
    let high = degrees(response.daily.temperature_2m_max[0])?;
    let low = degrees(response.daily.temperature_2m_min[0])?;
    if low > high {
        return None;
    }
    Some(Forecast {
        date: ymd,
        degrees: degrees(temperature_2m)?,
        high,
        low,
        condition,
        symbol,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = r#"{"current_units":{"temperature_2m":"°C"},"daily":{"temperature_2m_max":[1.5],"time":["2026-11-28"],"temperature_2m_min":[-9.5]},"current":{"is_day":0,"weather_code":0,"temperature_2m":-2.5}}"#;

    #[test]
    fn reads_night_and_negative_temperatures() {
        let f = parse(SAMPLE.as_bytes()).unwrap();
        assert_eq!(
            (f.date, f.degrees, f.high, f.low, f.symbol),
            (20261128, -3, 2, -10, Symbol::Moon)
        );
    }

    #[test]
    fn rejects_incomplete_or_unusable_readings() {
        for (from, to) in [
            ("[-9.5]", "[null]"),
            ("[1.5]", "[]"),
            ("-2.5", "9000"),
            ("2026-11-28", "unknown"),
        ] {
            assert!(parse(SAMPLE.replace(from, to).as_bytes()).is_none());
        }
        assert!(parse(&SAMPLE.as_bytes()[..40]).is_none());
    }
}

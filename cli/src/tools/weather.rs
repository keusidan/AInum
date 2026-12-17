//! `get_weather` (Open-Meteo: the place is looked up, then its current weather; no key) and `get_time`,
//! with the answers the app gives the model.

use std::time::Duration;

use chrono::{DateTime, Datelike, FixedOffset, Utc};
use serde_json::Value;

use super::Output;
use super::tz;

pub const GEOCODING_URL: &str = "https://geocoding-api.open-meteo.com/v1/search";
pub const FORECAST_URL: &str = "https://api.open-meteo.com/v1/forecast";

/// Where the weather is read from (a test points both at a server of its own).
#[derive(Clone, Debug)]
pub struct WeatherConfig {
    pub geocoding_url: String,
    pub forecast_url: String,
    pub timeout: Duration,
}

impl Default for WeatherConfig {
    fn default() -> Self {
        WeatherConfig { geocoding_url: GEOCODING_URL.into(), forecast_url: FORECAST_URL.into(), timeout: Duration::from_secs(20) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub place: String,
    pub temperature_c: f64,
    pub description: String,
    pub wind_kmh: Option<f64>,
    pub today_max_c: Option<f64>,
    pub today_min_c: Option<f64>,
}

/// WMO weather interpretation codes, as Open-Meteo gives them.
pub fn describe(code: Option<i64>) -> &'static str {
    match code {
        Some(0) => "快晴",
        Some(1 | 2) => "晴れ",
        Some(3) => "曇り",
        Some(45 | 48) => "霧",
        Some(51 | 53 | 55 | 56 | 57) => "霧雨",
        Some(61 | 63 | 65 | 66 | 67) => "雨",
        Some(71 | 73 | 75 | 77) => "雪",
        Some(80..=82) => "にわか雨",
        Some(85 | 86) => "にわか雪",
        Some(95 | 96 | 99) => "雷雨",
        _ => "不明",
    }
}

/// A number as the app writes it: a whole number keeps its `.0` (`12.0`), any other is written short.
fn num(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 { format!("{v:.1}") } else { v.to_string() }
}

async fn get_json(client: &reqwest::Client, url: &str, timeout: Duration) -> Result<Value, String> {
    let r = client
        .get(url)
        .header("User-Agent", "AInum")
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| if e.is_timeout() { "timed out".to_string() } else { format!("cannot reach Open-Meteo: {e}") })?;
    let status = r.status().as_u16();
    if !(200..=299).contains(&status) {
        return Err(format!("HTTP {status} for {}", url.split('?').next().unwrap_or(url)));
    }
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| format!("not JSON: {e}"))
}

fn f(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// The place's name and coordinates from the geocoding answer.
pub fn parse_place(geo: &Value, location: &str) -> Result<(String, f64, f64), String> {
    let place = geo.get("results").and_then(Value::as_array).and_then(|r| r.first()).filter(|p| p.is_object());
    let Some(place) = place else { return Err(format!("場所が見つかりません: {location}")) };
    let (Some(lat), Some(lon)) = (f(place.get("latitude")), f(place.get("longitude"))) else {
        return Err(format!("場所が見つかりません: {location}"));
    };
    let mut names: Vec<String> = vec![];
    for key in ["name", "admin1", "country"] {
        if let Some(n) = place.get(key).and_then(Value::as_str)
            && !names.iter().any(|x| x == n)
        {
            names.push(n.to_string());
        }
    }
    Ok((names.join(", "), lat, lon))
}

/// The report from the forecast answer.
pub fn parse_forecast(place: String, forecast: &Value) -> Result<Report, String> {
    let current = forecast.get("current").filter(|c| c.is_object()).ok_or("天気を取得できませんでした")?;
    let first = |key: &str| f(forecast.get("daily").and_then(|d| d.get(key)).and_then(Value::as_array).and_then(|l| l.first()));
    Ok(Report {
        place,
        temperature_c: f(current.get("temperature_2m")).ok_or("天気を取得できませんでした")?,
        description: describe(current.get("weather_code").and_then(Value::as_f64).map(|c| c as i64)).into(),
        wind_kmh: f(current.get("wind_speed_10m")),
        today_max_c: first("temperature_2m_max"),
        today_min_c: first("temperature_2m_min"),
    })
}

pub async fn report(location: &str, c: &WeatherConfig, client: &reqwest::Client) -> Result<Report, String> {
    let q: String = url::form_urlencoded::byte_serialize(location.as_bytes()).collect();
    let geo = get_json(client, &format!("{}?name={q}&count=1&language=ja&format=json", c.geocoding_url), c.timeout).await?;
    let (place, lat, lon) = parse_place(&geo, location)?;
    let url = format!(
        "{}?latitude={}&longitude={}&current=temperature_2m,weather_code,wind_speed_10m&daily=temperature_2m_max,temperature_2m_min&forecast_days=1&timezone=auto",
        c.forecast_url, lat, lon
    );
    parse_forecast(place, &get_json(client, &url, c.timeout).await?)
}

/// The tool `get_weather`.
pub async fn run_weather(location: &str, c: &WeatherConfig, client: &reqwest::Client) -> Output {
    match report(location, c, client).await {
        Ok(r) => {
            let mut parts = vec![format!("{}: {} {}°C", r.place, r.description, num(r.temperature_c))];
            if let Some(v) = r.today_max_c {
                parts.push(format!("max {}°C", num(v)));
            }
            if let Some(v) = r.today_min_c {
                parts.push(format!("min {}°C", num(v)));
            }
            if let Some(v) = r.wind_kmh {
                parts.push(format!("wind {} km/h", num(v)));
            }
            let text = parts.join(", ");
            Output::ok(format!("Current weather: {text} (Open-Meteo)"), text)
        }
        Err(e) => {
            Output { content: format!("Weather lookup failed: {e}"), ok: false, summary: format!("weather failed: {e}"), external: false }
        }
    }
}

const WEEKDAYS: [&str; 7] = ["月", "火", "水", "木", "金", "土", "日"];

/// `2026-12-17 (木) 21:04:05 Asia/Tokyo`, the app's form.
pub fn format_time(t: DateTime<FixedOffset>, zone: &str) -> String {
    format!("{} ({}) {} {zone}", t.format("%Y-%m-%d"), WEEKDAYS[t.weekday().num_days_from_monday() as usize], t.format("%H:%M:%S"))
}

/// The tool `get_time` at [now]: in [timezone] (an IANA name) when this computer knows that zone, else in
/// the computer's own time zone (as the app does with a name it does not know).
pub fn run_time(timezone: Option<&str>, now: DateTime<Utc>) -> Output {
    let zone = timezone.map(str::trim).filter(|z| !z.is_empty());
    let (t, name) = match zone.and_then(|z| tz::offset_at(z, now.timestamp()).map(|o| (z, o))) {
        Some((z, offset)) => (now.with_timezone(&offset), z.to_string()),
        None => {
            let local = now.with_timezone(&chrono::Local);
            let offset = *local.offset();
            (now.with_timezone(&offset), tz::local_name().unwrap_or_else(|| tz::offset_name(offset)))
        }
    };
    let text = format_time(t, &name);
    Output::ok(format!("Current time: {text}"), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testserver::{Reply, serve};
    use chrono::TimeZone;

    #[tokio::test]
    async fn weather_is_looked_up_and_written_like_the_app_writes_it() {
        let server = serve(|req| {
            if req.path.starts_with("/geo") {
                Reply::json(
                    r#"{"results":[{"name":"東京都","latitude":35.6895,"longitude":139.69171,"admin1":"東京都","country":"日本"}]}"#,
                )
            } else {
                Reply::json(
                    r#"{"current":{"temperature_2m":8.0,"weather_code":2,"wind_speed_10m":12.6},"daily":{"temperature_2m_max":[11.3],"temperature_2m_min":[3.1]}}"#,
                )
            }
        })
        .await;
        let c = WeatherConfig {
            geocoding_url: format!("{}/geo", server.base),
            forecast_url: format!("{}/forecast", server.base),
            timeout: Duration::from_secs(5),
        };
        let out = run_weather("東京", &c, &reqwest::Client::new()).await;
        assert!(out.ok);
        assert_eq!(out.content, "Current weather: 東京都, 日本: 晴れ 8.0°C, max 11.3°C, min 3.1°C, wind 12.6 km/h (Open-Meteo)");
        let seen = server.requests();
        assert!(seen[0].path.contains("name=%E6%9D%B1%E4%BA%AC&count=1&language=ja&format=json"), "{}", seen[0].path);
        assert!(seen[1].path.contains("latitude=35.6895&longitude=139.69171&current=temperature_2m,weather_code,wind_speed_10m"));
    }

    #[tokio::test]
    async fn a_place_that_is_not_found_is_said() {
        let server = serve(|_| Reply::json(r#"{"generationtime_ms":0.1}"#)).await;
        let c =
            WeatherConfig { geocoding_url: format!("{}/geo", server.base), forecast_url: String::new(), timeout: Duration::from_secs(5) };
        let out = run_weather("Nowhere", &c, &reqwest::Client::new()).await;
        assert!(!out.ok);
        assert_eq!(out.content, "Weather lookup failed: 場所が見つかりません: Nowhere");
    }

    #[test]
    fn codes_and_numbers() {
        assert_eq!(describe(Some(0)), "快晴");
        assert_eq!(describe(Some(81)), "にわか雨");
        assert_eq!(describe(None), "不明");
        assert_eq!(num(12.0), "12.0");
        assert_eq!(num(-3.25), "-3.25");
    }

    #[test]
    fn time_is_written_in_the_apps_form() {
        let t = FixedOffset::east_opt(9 * 3600).unwrap().with_ymd_and_hms(2026, 12, 17, 21, 4, 5).unwrap();
        assert_eq!(format_time(t, "Asia/Tokyo"), "2026-12-17 (木) 21:04:05 Asia/Tokyo");
        // a zone that does not exist falls back to the computer's own
        let out = run_time(Some("Not/AZone"), Utc::now());
        assert!(out.content.starts_with("Current time: "));
    }

    #[test]
    fn a_known_zone_is_used_when_this_computer_has_the_zone_files() {
        let now = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
        if tz::offset_at("Asia/Tokyo", now.timestamp()).is_none() {
            return; // no time zone database on this computer
        }
        assert_eq!(run_time(Some("Asia/Tokyo"), now).content, "Current time: 2026-07-01 (水) 21:00:00 Asia/Tokyo");
        assert_eq!(run_time(Some("America/New_York"), now).content, "Current time: 2026-07-01 (水) 08:00:00 America/New_York");
        let winter = Utc.with_ymd_and_hms(2026, 1, 15, 12, 0, 0).unwrap();
        assert_eq!(run_time(Some("America/New_York"), winter).content, "Current time: 2026-01-15 (木) 07:00:00 America/New_York");
    }
}

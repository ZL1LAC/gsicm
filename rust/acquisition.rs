use std::fs;
use std::io::Write;

use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, SecondsFormat, Timelike, Utc};
use regex::Regex;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::models::{AcquiredImage, Source, TimestampFormat};
use crate::store::{Store, StoreError};

#[derive(Debug, Error)]
pub enum AcquisitionError {
    #[error("{0}")]
    Message(String),
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn template(input: &str, time: DateTime<Utc>) -> String {
    input
        .replace("{YYYY}", &format!("{:04}", time.year()))
        .replace("{MM}", &format!("{:02}", time.month()))
        .replace("{DD}", &format!("{:02}", time.day()))
        .replace("{DDD}", &format!("{:03}", time.ordinal()))
        .replace("{HH}", &format!("{:02}", time.hour()))
        .replace("{mm}", &format!("{:02}", time.minute()))
        .replace("{ss}", &format!("{:02}", time.second()))
}

pub fn target_time(now: DateTime<Utc>, minutes: u32) -> DateTime<Utc> {
    let step = i64::from(minutes) * 60;
    let timestamp = now.timestamp();
    DateTime::from_timestamp(timestamp - timestamp.rem_euclid(step) - step, 0)
        .expect("target timestamp is out of range")
}

fn observation_time(source: &Source, key: &str) -> Result<DateTime<Utc>, AcquisitionError> {
    let regex = Regex::new(&source.timestamp_regex)
        .map_err(|error| AcquisitionError::Message(error.to_string()))?;
    let captures = regex
        .captures(key)
        .ok_or_else(|| AcquisitionError::Message("Observation timestamp was not found.".into()))?;
    let value = captures
        .get(1)
        .or_else(|| captures.get(0))
        .ok_or_else(|| AcquisitionError::Message("Timestamp capture group was not found.".into()))?
        .as_str();

    match source.timestamp_format {
        TimestampFormat::Compact => NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ")
            .map(|value| value.and_utc())
            .map_err(|_| AcquisitionError::Message("Invalid compact UTC timestamp.".into())),
        TimestampFormat::Iso => DateTime::parse_from_rfc3339(value)
            .map(|value| value.with_timezone(&Utc))
            .map_err(|_| AcquisitionError::Message("Invalid ISO UTC timestamp.".into())),
        TimestampFormat::Julian => {
            let digits = value
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>();
            if digits.len() != 13 {
                return Err(AcquisitionError::Message(
                    "Invalid Julian observation timestamp.".into(),
                ));
            }
            let year = digits[..4].parse::<i32>().unwrap_or(0);
            let day = digits[4..7].parse::<u32>().unwrap_or(0);
            let hour = digits[7..9].parse::<u32>().unwrap_or(99);
            let minute = digits[9..11].parse::<u32>().unwrap_or(99);
            let second = digits[11..13].parse::<u32>().unwrap_or(99);
            let date = NaiveDate::from_yo_opt(year, day)
                .ok_or_else(|| AcquisitionError::Message("Invalid Julian date.".into()))?;
            let datetime = date
                .and_hms_opt(hour, minute, second)
                .ok_or_else(|| AcquisitionError::Message("Invalid Julian time.".into()))?;
            Ok(datetime.and_utc())
        }
        TimestampFormat::Minute => {
            let digits = value
                .chars()
                .filter(char::is_ascii_digit)
                .collect::<String>();
            let datetime = NaiveDateTime::parse_from_str(
                &digits,
                if digits.len() == 12 {
                    "%Y%m%d%H%M"
                } else {
                    "%Y%m%d_%H%M"
                },
            )
            .map_err(|_| AcquisitionError::Message("Invalid minute timestamp.".into()))?;
            Ok(datetime.and_utc())
        }
        TimestampFormat::Elektro => {
            let datetime = NaiveDateTime::parse_from_str(value, "%y%m%d_%H%M")
                .map_err(|_| AcquisitionError::Message("Invalid Electro-L timestamp.".into()))?;
            Ok(datetime.and_utc())
        }
    }
}

pub async fn acquire_http(
    store: &Store,
    source: &Source,
    target: DateTime<Utc>,
    tolerance_minutes: u32,
) -> Result<AcquiredImage, AcquisitionError> {
    if source.transport != crate::models::Transport::Http {
        return Err(AcquisitionError::Message(
            "Rust acquisition currently supports HTTP sources only.".into(),
        ));
    }
    let url = template(&source.location, target);
    let settings = store.settings()?;
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(
            settings.download_timeout_seconds as u64,
        ))
        .build()?;
    let response = client.get(&url).send().await?.error_for_status()?;
    let bytes = response.bytes().await?;
    if bytes.len() as u64 > u64::from(settings.max_download_mb) * 1024 * 1024 {
        return Err(AcquisitionError::Message(
            "Downloaded image exceeds the configured size limit.".into(),
        ));
    }
    let image = image::load_from_memory(&bytes)?;
    let width = image.width();
    let height = image.height();
    if width != source.expected_width || height != source.expected_height {
        return Err(AcquisitionError::Message(format!(
            "Decoded dimensions {width}x{height} do not match {}/{}.",
            source.expected_width, source.expected_height
        )));
    }
    let key = url.split('/').next_back().unwrap_or(&url);
    let observation = observation_time(source, key)?;
    let difference = (observation - target).num_minutes().abs();
    if difference > i64::from(tolerance_minutes) {
        return Err(AcquisitionError::Message(format!(
            "Observation is outside the ±{tolerance_minutes} minute tolerance."
        )));
    }

    let cache = store.root().join("cache");
    fs::create_dir_all(&cache)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let extension = if source.location.rsplit('.').next() == Some("png") {
        "png"
    } else {
        "jpg"
    };
    let path = cache.join(format!("{id}.{extension}"));
    let mut file = fs::File::create(&path)?;
    file.write_all(&bytes)?;
    file.sync_all()?;

    let acquired = AcquiredImage {
        id: id.clone(),
        source_id: source.id.clone(),
        observation_time: observation.to_rfc3339_opts(SecondsFormat::Millis, true),
        acquired_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        path: path.to_string_lossy().into_owned(),
        width,
        height,
        hash: format!("{:x}", Sha256::digest(&bytes)),
        remote_key: url,
        nominal_time: None,
        geometry: None,
    };
    store.put("images", &id, &acquired)?;
    Ok(acquired)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn source(format: &str, timestamp_regex: &str) -> Source {
        serde_json::from_value(json!({
            "id": "test-source",
            "name": "Test source",
            "satellite": "Test satellite",
            "region": "Test",
            "enabled": true,
            "transport": "http",
            "location": "https://example.test/IR_{YYYY}{MM}{DD}T{HH}{mm}00Z.png",
            "longitude": 0.0,
            "attribution": "Test",
            "timestampFormat": format,
            "timestampRegex": timestamp_regex,
            "expectedWidth": 64,
            "expectedHeight": 64
        }))
        .unwrap()
    }

    #[test]
    fn target_time_and_templates_match_utc_feed_conventions() {
        let now = DateTime::parse_from_rfc3339("2026-09-28T12:10:01Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            target_time(now, 10).to_rfc3339_opts(SecondsFormat::Millis, true),
            "2026-09-28T12:00:00.000Z"
        );
        assert_eq!(template("{YYYY}/{DDD}/{HH}{mm}", now), "2026/271/1210");
    }

    #[test]
    fn parses_compact_julian_minute_and_electro_timestamps() {
        let compact = source("compact", r"(\d{8}T\d{6}Z)");
        assert_eq!(
            observation_time(&compact, "IR_20260928T120000Z.png")
                .unwrap()
                .to_rfc3339(),
            "2026-09-28T12:00:00+00:00"
        );
        let julian = source("julian", r"s(\d{13})");
        assert_eq!(
            observation_time(&julian, "s2026271120000")
                .unwrap()
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string(),
            "2026-09-28T12:00:00"
        );
        let minute = source("minute", r"(\d{8}_\d{4})");
        assert_eq!(
            observation_time(&minute, "20260928_1200")
                .unwrap()
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string(),
            "2026-09-28T12:00:00"
        );
        let electro = source("elektro", r"(\d{6}_\d{4})");
        assert_eq!(
            observation_time(&electro, "260928_1500")
                .unwrap()
                .format("%Y-%m-%dT%H:%M:%S")
                .to_string(),
            "2026-09-28T15:00:00"
        );
    }

    #[test]
    fn rejects_missing_or_invalid_observation_times() {
        let source = source("compact", r"(\d{8}T\d{6}Z)");
        assert!(observation_time(&source, "latest.png").is_err());
        assert!(observation_time(&source, "IR_20260230T120000Z.png").is_err());
    }
}

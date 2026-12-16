//! Worklog girdileri için ortak tarih, saat ve süre doğrulamaları.
//!
//! Harici bir tarih kütüphanesine bağımlı olmamak için yalnızca radar'ın
//! kabul ettiği dar biçimler elle doğrulanır.

use anyhow::{bail, Result};

/// Tek bir worklog için izin verilen en uzun süre (24 saat).
const MAX_WORKLOG_SECONDS: u64 = 24 * 3600;

/// `90m`, `1h30m`, `2h`, `45` (dakika) gibi süreleri saniyeye çevirir.
pub fn parse_duration_seconds(input: &str) -> Result<u64> {
    let text = input.trim().to_ascii_lowercase().replace(' ', "");
    if text.is_empty() {
        bail!("Süre boş olamaz (örn. 90m, 1h30m)");
    }
    let total = if text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse::<u64>()
            .map_err(|_| anyhow::anyhow!("Geçersiz süre: {input}"))?
            * 60
    } else {
        let mut total = 0u64;
        let mut number = String::new();
        let mut seen_hours = false;
        let mut seen_minutes = false;
        for ch in text.chars() {
            if ch.is_ascii_digit() {
                number.push(ch);
                continue;
            }
            if number.is_empty() {
                bail!("Geçersiz süre: {input} (örn. 90m, 1h30m)");
            }
            let value: u64 = number
                .parse()
                .map_err(|_| anyhow::anyhow!("Geçersiz süre: {input}"))?;
            number.clear();
            match ch {
                'h' if !seen_hours && !seen_minutes => {
                    seen_hours = true;
                    total += value * 3600;
                }
                'm' if !seen_minutes => {
                    seen_minutes = true;
                    total += value * 60;
                }
                _ => bail!("Geçersiz süre: {input} (örn. 90m, 1h30m)"),
            }
        }
        if !number.is_empty() {
            bail!("Geçersiz süre: {input}; birim eksik (h veya m)");
        }
        total
    };
    if total == 0 || total > MAX_WORKLOG_SECONDS {
        bail!("Süre 1 dakika ile 24 saat arasında olmalı: {input}");
    }
    Ok(total)
}

/// `YYYY-MM-DD` biçimini ve takvim geçerliliğini doğrular.
pub fn validate_date(input: &str) -> Result<&str> {
    let date = input.trim();
    let bytes = date.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !shape_ok {
        bail!("Tarih YYYY-MM-DD biçiminde olmalı: {input}");
    }
    let year: u32 = date[0..4].parse()?;
    let month: u32 = date[5..7].parse()?;
    let day: u32 = date[8..10].parse()?;
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => bail!("Geçersiz ay: {input}"),
    };
    if day == 0 || day > days_in_month {
        bail!("Geçersiz gün: {input}");
    }
    Ok(date)
}

/// `HH:MM` biçimini doğrular.
pub fn validate_clock(input: &str) -> Result<&str> {
    let clock = input.trim();
    let bytes = clock.as_bytes();
    let ok = bytes.len() == 5
        && bytes[2] == b':'
        && bytes[..2].iter().chain(&bytes[3..]).all(u8::is_ascii_digit)
        && clock[0..2].parse::<u32>().is_ok_and(|h| h < 24)
        && clock[3..5].parse::<u32>().is_ok_and(|m| m < 60);
    if !ok {
        bail!("Saat HH:MM biçiminde olmalı: {input}");
    }
    Ok(clock)
}

/// UTC farkını Jira'nın beklediği `+HHMM` biçimine çevirir (`+03:00`, `+0300`, `Z`).
pub fn normalize_utc_offset(input: &str) -> Result<String> {
    let offset = input.trim();
    if offset.eq_ignore_ascii_case("z") {
        return Ok("+0000".to_string());
    }
    let compact = offset.replace(':', "");
    let bytes = compact.as_bytes();
    let ok = bytes.len() == 5
        && matches!(bytes[0], b'+' | b'-')
        && bytes[1..].iter().all(u8::is_ascii_digit)
        && compact[1..3].parse::<u32>().is_ok_and(|h| h <= 14)
        && compact[3..5].parse::<u32>().is_ok_and(|m| m < 60);
    if !ok {
        bail!("UTC farkı +HH:MM biçiminde olmalı (örn. +03:00): {input}");
    }
    Ok(compact)
}

/// Jira worklog `started` alanı: `YYYY-MM-DDTHH:MM:00.000+HHMM`.
pub fn jira_started(date: &str, clock: &str, utc_offset: &str) -> Result<String> {
    Ok(format!(
        "{}T{}:00.000{}",
        validate_date(date)?,
        validate_clock(clock)?,
        normalize_utc_offset(utc_offset)?
    ))
}

/// Tempo worklog `started` alanı (sunucu saat dilimiyle yerel): `YYYY-MM-DDTHH:MM:00.000`.
pub fn tempo_started(date: &str, clock: &str) -> Result<String> {
    Ok(format!(
        "{}T{}:00.000",
        validate_date(date)?,
        validate_clock(clock)?
    ))
}

/// Saniyeyi `1h 30m` biçiminde gösterir.
pub fn format_seconds(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    match (hours, minutes) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_accept_hours_minutes_and_plain_minutes() {
        assert_eq!(parse_duration_seconds("90m").unwrap(), 5400);
        assert_eq!(parse_duration_seconds("1h30m").unwrap(), 5400);
        assert_eq!(parse_duration_seconds("1h 30m").unwrap(), 5400);
        assert_eq!(parse_duration_seconds("2H").unwrap(), 7200);
        assert_eq!(parse_duration_seconds("45").unwrap(), 2700);
        for bad in ["", "0", "0m", "25h", "1x", "m", "30m1h", "1h1h", "1h30"] {
            assert!(parse_duration_seconds(bad).is_err(), "{bad} reddedilmeli");
        }
    }

    #[test]
    fn dates_and_clocks_are_validated() {
        assert!(validate_date("2024-02-29").is_ok());
        assert!(validate_date("2023-02-29").is_err());
        assert!(validate_date("2026-13-01").is_err());
        assert!(validate_date("2026-1-01").is_err());
        assert!(validate_clock("09:00").is_ok());
        assert!(validate_clock("24:00").is_err());
        assert!(validate_clock("9:00").is_err());
    }

    #[test]
    fn started_values_match_jira_and_tempo_formats() {
        assert_eq!(
            jira_started("2026-12-15", "09:30", "+03:00").unwrap(),
            "2026-12-15T09:30:00.000+0300"
        );
        assert_eq!(
            jira_started("2026-12-15", "09:30", "Z").unwrap(),
            "2026-12-15T09:30:00.000+0000"
        );
        assert!(jira_started("2026-12-15", "09:30", "3").is_err());
        assert_eq!(
            tempo_started("2026-12-15", "09:00").unwrap(),
            "2026-12-15T09:00:00.000"
        );
        assert_eq!(format_seconds(5400), "1h 30m");
        assert_eq!(format_seconds(3600), "1h");
        assert_eq!(format_seconds(900), "15m");
    }
}

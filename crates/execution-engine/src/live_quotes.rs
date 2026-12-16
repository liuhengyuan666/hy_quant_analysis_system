//! Read-only intraday quotes for the 14:30 discipline check.
//!
//! Deliberately separate from [`crate::fetcher`]: that module answers "should we
//! enter this candidate now" and is allowed to degrade to an empty map. This one
//! is the opposite. Its caller is a check whose entire output is either
//! "nothing to do" or a list of hard triggers, so a missing quote must surface
//! as an error instead of being rounded down to 0% — otherwise a broken feed
//! would read as "no trigger today", which is the single worst failure mode a
//! discipline tool can have.

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;
use thiserror::Error;

/// One live quote, normalised across the CN / HK shapes the feed returns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveQuote {
    /// Symbol as requested (e.g. `000300`, `HSTECH`).
    pub symbol: String,
    pub price: f64,
    pub prev_close: f64,
    /// Day change in **percent** (not a fraction).
    pub change_pct: f64,
    /// Venue timestamp, normalised to `YYYY-MM-DD HH:MM:SS`.
    pub as_of: String,
    /// Trading date carried by that timestamp.
    pub session_date: Option<NaiveDate>,
}

/// A batch response. `missing` is not a warning: callers must treat it as a
/// hard failure for the symbols they need.
#[derive(Debug, Clone)]
pub struct QuoteBatch {
    pub quotes: HashMap<String, LiveQuote>,
    pub missing: Vec<String>,
    pub fetched_at: DateTime<Utc>,
}

#[derive(Debug, Error)]
pub enum QuoteError {
    #[error("行情接口请求失败：{0}")]
    Http(#[from] attohttpc::Error),
    #[error("行情接口返回 HTTP {0}")]
    HttpStatus(u16),
    #[error("行情接口返回空响应")]
    Empty,
}

/// Map a universe symbol to its Tencent quote code.
///
/// Rules are derived from the tracked universe, not from the full exchange
/// code space: `0xxxxx` indices live on the Shanghai exchange (000300 / 000510
/// / 000698) while `3xxxxx` live on Shenzhen (399006 / 399997); `15xxxx` and
/// `16xxxx` are Shenzhen funds, `5xxxxx` is Shanghai. Alphabetic codes are HK
/// indices (`HSTECH`, `HSI`).
pub fn tencent_code(symbol: &str) -> Option<String> {
    let raw = symbol.trim();
    if raw.is_empty() {
        return None;
    }
    if raw.chars().all(|c| c.is_ascii_digit()) {
        return match raw.len() {
            6 => {
                if raw.starts_with("15") || raw.starts_with("16") || raw.starts_with("18") {
                    Some(format!("sz{raw}"))
                } else if raw.starts_with("39") {
                    Some(format!("sz{raw}"))
                } else {
                    match raw.as_bytes()[0] {
                        b'0' | b'5' | b'6' | b'9' => Some(format!("sh{raw}")),
                        _ => None,
                    }
                }
            }
            // Five-digit numeric codes are HK equities (00700).
            5 => Some(format!("hk{raw}")),
            _ => None,
        };
    }
    let upper = raw.to_ascii_uppercase();
    if upper.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Some(format!("hk{upper}"));
    }
    None
}

/// `20261211161409` and `2026/12/11 16:08:58` both appear in the feed.
fn normalise_timestamp(raw: &str) -> (String, Option<NaiveDate>) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (String::new(), None);
    }
    if trimmed.len() == 14 && trimmed.chars().all(|c| c.is_ascii_digit()) {
        let date = NaiveDate::parse_from_str(&trimmed[0..8], "%Y%m%d").ok();
        let formatted = format!(
            "{}-{}-{} {}:{}:{}",
            &trimmed[0..4],
            &trimmed[4..6],
            &trimmed[6..8],
            &trimmed[8..10],
            &trimmed[10..12],
            &trimmed[12..14]
        );
        return (formatted, date);
    }
    match chrono::NaiveDateTime::parse_from_str(trimmed, "%Y/%m/%d %H:%M:%S") {
        Ok(ts) => (ts.format("%Y-%m-%d %H:%M:%S").to_string(), Some(ts.date())),
        // Unknown shape: keep the raw text so the caller can still show it,
        // but leave the session date unset so freshness cannot be assumed.
        Err(_) => (trimmed.to_string(), None),
    }
}

/// Parse one `v_sh000300="1~..."` line.
///
/// Field layout (stable across CN stocks, CN indices and HK indices):
/// `0` market flag, `1` name, `2` code, `3` price, `4` prev close,
/// `5` open, `30` venue timestamp, `31` change, `32` change percent.
fn parse_quote_line(line: &str) -> Option<LiveQuote> {
    let content = line.trim().strip_prefix("v_")?;
    let (_key, data) = content.split_once("=\"")?;
    let data = data.trim_end_matches(';').trim_end_matches('"');
    let parts: Vec<&str> = data.split('~').collect();
    if parts.len() < 33 {
        return None;
    }
    let symbol = parts[2].trim().to_string();
    if symbol.is_empty() {
        return None;
    }
    let price: f64 = parts[3].trim().parse().ok()?;
    let prev_close: f64 = parts[4].trim().parse().ok()?;
    if price <= 0.0 {
        // Suspended or not yet opened: there is no usable intraday change.
        return None;
    }
    let change_pct = if prev_close > 0.0 {
        (price / prev_close - 1.0) * 100.0
    } else {
        parts[32].trim().parse().unwrap_or(0.0)
    };
    let (as_of, session_date) = normalise_timestamp(parts[30]);
    Some(LiveQuote {
        symbol,
        price,
        prev_close,
        change_pct,
        as_of,
        session_date,
    })
}

/// Fetch live quotes for every symbol in one request.
///
/// Returns `missing` for symbols that have no quotable code or whose line the
/// feed did not include. Callers must not treat those as 0%.
pub fn fetch_live_quotes(symbols: &[String], timeout: Duration) -> Result<QuoteBatch, QuoteError> {
    let mut requested: Vec<(String, String)> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    for symbol in symbols {
        match tencent_code(symbol) {
            Some(code) => requested.push((symbol.clone(), code)),
            None => missing.push(symbol.clone()),
        }
    }
    let fetched_at = Utc::now();
    if requested.is_empty() {
        return Ok(QuoteBatch {
            quotes: HashMap::new(),
            missing,
            fetched_at,
        });
    }
    let codes: Vec<&str> = requested.iter().map(|(_, code)| code.as_str()).collect();
    let url = format!("https://qt.gtimg.cn/q={}", codes.join(","));
    let response = attohttpc::get(&url).timeout(timeout).send()?;
    if !response.is_success() {
        return Err(QuoteError::HttpStatus(response.status().as_u16()));
    }
    let bytes = response.bytes()?;
    if bytes.is_empty() {
        return Err(QuoteError::Empty);
    }
    // The feed is GB18030, not UTF-8; names would be mojibake otherwise.
    let (decoded, _, had_errors) = encoding_rs::GB18030.decode(&bytes);
    let body = if had_errors {
        String::from_utf8_lossy(&bytes).to_string()
    } else {
        decoded.into_owned()
    };

    let by_code: HashMap<&str, &str> = requested
        .iter()
        .map(|(symbol, code)| (code.as_str(), symbol.as_str()))
        .collect();
    let mut quotes = HashMap::new();
    for line in body.lines() {
        let Some(quote) = parse_quote_line(line) else {
            continue;
        };
        // The feed echoes the bare code (000300 / HSTECH); map it back to the
        // symbol the caller asked for. Prefixed lookups stay correct because
        // the code is unique per exchange.
        let key = by_code
            .get(quote.symbol.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| quote.symbol.clone());
        quotes.insert(key, quote);
    }
    for (symbol, _) in &requested {
        if !quotes.contains_key(symbol) {
            missing.push(symbol.clone());
        }
    }
    missing.sort();
    missing.dedup();
    Ok(QuoteBatch {
        quotes,
        missing,
        fetched_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Captured 2026-12-11 16:14 from qt.gtimg.cn (one CN index, one HK index).
    const CN_INDEX: &str = r#"v_sh000300="1~沪深300~000300~3989.75~4016.95~3976.23~227797541~0~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~~20261211161409~-27.20~-0.68~3995.91~3952.37~3989.75/227797541/469911555008~227797541~46991156~0.68~13.39~~3995.91~3952.37~1.08~480585.36~506251.28~0.00~-1~-1~1.27~0~3974.21~~~~~~46991155.5008~0.0000~0~ ~ZS~-13.83~-0.40";"#;
    const HK_INDEX: &str = r#"v_hkHSTECH="100~恒生科技指数~HSTECH~3560.250~3549.100~3466.140~7395346.5179~0~0~3560.250~0~0~0~0~0~0~0~0~0~3560.250~0~0~0~0~0~0~0~0~0~0.0~2026/12/11 16:08:58~11.150~0.31~3567.650~3449.770~3560.250~7395346.5179~7395346.518~0~0~~0~0~3.32~0~0~Hang Seng TECH Index~0~6001.020~3367.150~1.11~-23.80~0~0~0~0~0~0.00~0.00~0.00~0~-35.46~2.63~ZS~~~-2.13~-6.63~-17.69~0.00~0.00~0.00~0.000~~-24.45~HKD~1~";"#;

    #[test]
    fn parses_cn_index_line() {
        let quote = parse_quote_line(CN_INDEX).expect("cn index must parse");
        assert_eq!(quote.symbol, "000300");
        assert!((quote.change_pct - (-0.68)).abs() < 0.01);
        assert_eq!(quote.session_date, NaiveDate::from_ymd_opt(2026, 12, 11));
        assert_eq!(quote.as_of, "2026-12-11 16:14:09");
    }

    #[test]
    fn parses_hk_index_line() {
        let quote = parse_quote_line(HK_INDEX).expect("hk index must parse");
        assert_eq!(quote.symbol, "HSTECH");
        assert!((quote.change_pct - 0.31).abs() < 0.01);
        assert_eq!(quote.session_date, NaiveDate::from_ymd_opt(2026, 12, 11));
        assert_eq!(quote.as_of, "2026-12-11 16:08:58");
    }

    #[test]
    fn suspended_symbol_is_not_a_zero_quote() {
        // price 0 means "no trade today"; returning 0% would read as a
        // no-trigger day.
        let line = r#"v_sz399999="51~x~399999~0.000~100.000~0.000~0~0~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~0.00~0~~20261211150000~0~0";"#;
        assert!(parse_quote_line(line).is_none());
    }

    #[test]
    fn maps_universe_symbols_to_feed_codes() {
        assert_eq!(tencent_code("000300").as_deref(), Some("sh000300"));
        assert_eq!(tencent_code("000510").as_deref(), Some("sh000510"));
        assert_eq!(tencent_code("000698").as_deref(), Some("sh000698"));
        assert_eq!(tencent_code("399006").as_deref(), Some("sz399006"));
        assert_eq!(tencent_code("399997").as_deref(), Some("sz399997"));
        assert_eq!(tencent_code("513050").as_deref(), Some("sh513050"));
        assert_eq!(tencent_code("159915").as_deref(), Some("sz159915"));
        assert_eq!(tencent_code("588000").as_deref(), Some("sh588000"));
        assert_eq!(tencent_code("HSTECH").as_deref(), Some("hkHSTECH"));
        assert_eq!(tencent_code("00700").as_deref(), Some("hk00700"));
        assert_eq!(tencent_code(""), None);
        assert_eq!(tencent_code("BRK.B"), None);
    }
}

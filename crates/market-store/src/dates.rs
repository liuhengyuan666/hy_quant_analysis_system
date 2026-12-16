use anyhow::{Context, Result};
use chrono::NaiveDate;
use std::collections::{HashMap, HashSet};

use crate::core::*;

fn encode_date_list(dates: &[NaiveDate]) -> String {
    dates
        .iter()
        .map(|d| format!("'{}'", d.format("%Y-%m-%d")))
        .collect::<Vec<_>>()
        .join(",")
}

/// Batched replacement for per-date `count(DISTINCT symbol)` loops.
/// One HTTP query returns the distinct-symbol set per date; callers
/// intersect locally with their per-date trading set (exact same result
/// as the per-date query, but N dates cost 1 connection instead of N —
/// avoids ephemeral-port exhaustion / TIME_WAIT storms on Windows).
pub fn fetch_date_symbol_sets(
    config: &StorageConfig,
    table_name: &str,
    scope_filter: Option<(&str, &str)>,
    dates: &[NaiveDate],
) -> Result<HashMap<NaiveDate, HashSet<String>>> {
    if dates.is_empty() {
        return Ok(HashMap::new());
    }
    let filter_sql = scope_filter
        .map(|(col, val)| format!("AND {col} = '{}'", escape_sql_string(val)))
        .unwrap_or_default();
    let query = format!(
        "SELECT date, groupUniqArray(symbol) AS syms FROM quant.{table_name} WHERE date IN ({}) {filter_sql} GROUP BY date FORMAT JSONEachRow",
        encode_date_list(dates)
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let mut out: HashMap<NaiveDate, HashSet<String>> = HashMap::new();
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let row: serde_json::Value = serde_json::from_str(line)
            .context("failed to parse date symbol set row")?;
        let Some(text) = row.get("date").and_then(|v| v.as_str()) else {
            continue;
        };
        let date = NaiveDate::parse_from_str(text, "%Y-%m-%d")?;
        let syms: HashSet<String> = row
            .get("syms")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|s| s.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        out.insert(date, syms);
    }
    Ok(out)
}

/// Batched replacement for per-date `has-row` existence checks
/// (regime / environment / strategy_state). One HTTP query for all dates.
pub fn fetch_existing_dates_with_filter(
    config: &StorageConfig,
    table_name: &str,
    filter_column: &str,
    filter_value: &str,
    dates: &[NaiveDate],
) -> Result<HashSet<NaiveDate>> {
    if dates.is_empty() {
        return Ok(HashSet::new());
    }
    let query = format!(
        "SELECT DISTINCT date FROM quant.{table_name} WHERE {filter_column} = '{}' AND date IN ({}) FORMAT JSONEachRow",
        escape_sql_string(filter_value),
        encode_date_list(dates)
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let mut out = HashSet::new();
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let row: serde_json::Value = serde_json::from_str(line)
            .context("failed to parse existing date row")?;
        if let Some(text) = row.get("date").and_then(|v| v.as_str()) {
            out.insert(NaiveDate::parse_from_str(text, "%Y-%m-%d")?);
        }
    }
    Ok(out)
}

pub fn fetch_latest_table_date(
    config: &StorageConfig,
    table_name: &str,
) -> Result<Option<NaiveDate>> {
    fetch_max_date_for_table(config, table_name)
}

pub fn fetch_latest_table_date_on_or_before(
    config: &StorageConfig,
    table_name: &str,
    cutoff: NaiveDate,
) -> Result<Option<NaiveDate>> {
    fetch_max_date_for_table_on_or_before(config, table_name, cutoff)
}

pub fn fetch_distinct_entity_count_for_date(
    config: &StorageConfig,
    table_name: &str,
    entity_column: &str,
    date: NaiveDate,
) -> Result<usize> {
    let query = format!(
        "SELECT count(DISTINCT {entity_column}) AS entities FROM quant.{table_name} WHERE date = '{date}' FORMAT JSONEachRow"
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let Some(line) = body.lines().find(|line| !line.trim().is_empty()) else {
        return Ok(0);
    };
    let row: serde_json::Value =
        serde_json::from_str(line).context("failed to parse distinct entity count row")?;
    Ok(json_u64(row.get("entities")).unwrap_or(0) as usize)
}

pub fn fetch_distinct_entity_count_for_date_in_symbols(
    config: &StorageConfig,
    table_name: &str,
    entity_column: &str,
    symbols: &[String],
    date: NaiveDate,
) -> Result<usize> {
    if symbols.is_empty() {
        return Ok(0);
    }
    let query = format!(
        "SELECT count(DISTINCT {entity_column}) AS entities FROM quant.{table_name} WHERE date = '{date}' AND symbol IN ({}) FORMAT JSONEachRow",
        encode_symbol_list(symbols)
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let Some(line) = body.lines().find(|line| !line.trim().is_empty()) else {
        return Ok(0);
    };
    let row: serde_json::Value =
        serde_json::from_str(line).context("failed to parse scoped distinct entity count row")?;
    Ok(json_u64(row.get("entities")).unwrap_or(0) as usize)
}

/// Distinct-symbol count per date, restricted to `symbols`, in one query.
///
/// The macro write gate needs per-market panel sizes: on a day when only Hong
/// Kong trades (A-share holiday) a whole-universe count collapses to 1, which is
/// indistinguishable from a mid-session capture. Counting per market removes
/// that false positive. There is deliberately no whole-universe variant.
pub fn fetch_distinct_symbol_counts_for_symbols_in_range(
    config: &StorageConfig,
    table_name: &str,
    entity_column: &str,
    symbols: &[String],
    from: NaiveDate,
    to: NaiveDate,
) -> Result<HashMap<NaiveDate, usize>> {
    if symbols.is_empty() {
        return Ok(HashMap::new());
    }
    let query = format!(
        "SELECT date, count(DISTINCT {entity_column}) AS entities FROM quant.{table_name} \
         WHERE date BETWEEN '{}' AND '{}' AND symbol IN ({}) \
         GROUP BY date ORDER BY date FORMAT JSONEachRow",
        from.format("%Y-%m-%d"),
        to.format("%Y-%m-%d"),
        encode_symbol_list(symbols)
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let mut counts = HashMap::new();
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let row: serde_json::Value =
            serde_json::from_str(line).context("failed to parse scoped symbol count row")?;
        let Some(date_text) = row.get("date").and_then(|value| value.as_str()) else {
            continue;
        };
        let Ok(date) = NaiveDate::parse_from_str(date_text, "%Y-%m-%d") else {
            continue;
        };
        counts.insert(date, json_u64(row.get("entities")).unwrap_or(0) as usize);
    }
    Ok(counts)
}

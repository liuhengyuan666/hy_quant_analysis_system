use anyhow::{Context, Result};
use chrono::NaiveDate;
use core_domain::{AnalysisScope, StrategyPreferenceSnapshot, StrategyStateSnapshot};

use crate::core::*;

pub fn insert_strategy_states(
    config: &StorageConfig,
    rows: &[StrategyStateSnapshot],
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    ensure_strategy_state_table(config)?;

    // L0.1: append-only. Recomputation no longer deletes the previous history;
    // readers select the latest `computed_at` per (scope, date). This is what
    // makes "what did the system say on date X" answerable after a rebuild.
    let computed_at = chrono::Utc::now();
    let computed_at_text = computed_at.format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    let run_id = format!("ss-{}", computed_at.format("%Y%m%d%H%M%S%.3f"));

    let payload = rows
        .iter()
        .map(|row| {
            serde_json::json!({
                "date": row.date.to_string(),
                "scope": row.scope,
                "state": row.state.as_str(),
                "state_score": row.state_score,
                "transition_reason": row.transition_reason,
                "recommended_position_pct": row.recommended_position_pct,
                "computed_at": computed_at_text,
                "run_id": run_id,
            })
        })
        .map(|row| serde_json::to_string(&row))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .join("\n");

    let query = "INSERT INTO quant.strategy_state SETTINGS max_partitions_per_insert_block=10000 FORMAT JSONEachRow";
    let url = format!(
        "{}?database={}&query={}",
        config.clickhouse_url,
        config.clickhouse_database,
        urlencoding::encode(query)
    );
    let auth = clickhouse_auth_header(&config.clickhouse_user, &config.clickhouse_password);
    let response = clickhouse_client()
        .post(&url)
        .set("Authorization", &auth)
        .send_string(&payload)
        .context("failed to insert strategy states")?;
    let status = response.status();
    if status >= 400 {
        let body = read_body(response).unwrap_or_else(|_| format!("HTTP {}", status));
        anyhow::bail!(
            "strategy state insert failed with status {}: {}",
            status, body
        );
    }
    Ok(())
}

/// Re-derive the executable exposure from the state via `StatePolicy`.
///
/// The persisted `recommended_position_pct` column is kept only as an audit
/// trail of what was written at the time: rows produced before G3 carry the
/// legacy 0/20/60/100/30 ladder. Reporting or acting on that column directly
/// made the daily report say 30% while the L4 pack said 55% for the same day.
/// Exposure therefore always comes from the policy, never from the column.
fn with_policy_position(mut snapshot: StrategyStateSnapshot) -> StrategyStateSnapshot {
    snapshot.recommended_position_pct = snapshot.state.recommended_position_pct();
    snapshot
}

pub fn fetch_latest_strategy_state_on_or_before(
    config: &StorageConfig,
    report_date: NaiveDate,
    scope: AnalysisScope,
) -> Result<Option<StrategyStateSnapshot>> {
    ensure_strategy_state_table(config)?;
    let query = format!(
        "SELECT date,scope,state,state_score,transition_reason,recommended_position_pct FROM quant.strategy_state WHERE scope = '{}' AND date <= '{}' ORDER BY date DESC, computed_at DESC LIMIT 1 FORMAT JSONEachRow",
        scope.as_str(), report_date
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let Some(line) = body.lines().find(|line| !line.trim().is_empty()) else {
        return Ok(None);
    };
    Ok(Some(with_policy_position(
        serde_json::from_str::<StrategyStateSnapshot>(line)
            .context("failed to parse strategy state row")?,
    )))
}

pub fn fetch_strategy_states_for_scope(
    config: &StorageConfig,
    scope: AnalysisScope,
) -> Result<Vec<StrategyStateSnapshot>> {
    ensure_strategy_state_table(config)?;
    let query = format!(
        "SELECT date,scope,state,state_score,transition_reason,recommended_position_pct FROM quant.strategy_state WHERE scope = '{}' ORDER BY date, computed_at DESC LIMIT 1 BY date FORMAT JSONEachRow",
        escape_sql_string(scope.as_str())
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let rows = parse_json_each_row::<StrategyStateSnapshot>(
        &body,
        "failed to parse strategy state row",
    )?;
    Ok(rows.into_iter().map(with_policy_position).collect())
}

pub fn fetch_latest_strategy_state_date_for_scope(
    config: &StorageConfig,
    scope: AnalysisScope,
) -> Result<Option<NaiveDate>> {
    fetch_max_date_for_table_with_filter(config, "strategy_state", "scope", scope.as_str())
}

pub fn fetch_latest_strategy_state_date_for_scope_on_or_before(
    config: &StorageConfig,
    scope: AnalysisScope,
    cutoff: NaiveDate,
) -> Result<Option<NaiveDate>> {
    ensure_strategy_state_table(config)?;
    fetch_max_date_for_table_with_filter_on_or_before(
        config,
        "strategy_state",
        "scope",
        scope.as_str(),
        cutoff,
    )
}

/// Latest persisted verdict per `(scope, date)` within a window.
///
/// The caller uses this only to *report* revisions: an explicit
/// `--recompute-history` is allowed to change a published verdict, but it must
/// say so out loud instead of letting `LIMIT 1 BY` quietly serve a new answer
/// for yesterday.
pub fn fetch_latest_strategy_state_map(
    config: &StorageConfig,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<std::collections::BTreeMap<(String, NaiveDate), StrategyStateSnapshot>> {
    ensure_strategy_state_table(config)?;
    let query = format!(
        "SELECT date,scope,state,state_score,transition_reason,recommended_position_pct FROM quant.strategy_state WHERE date BETWEEN '{}' AND '{}' ORDER BY scope, date, computed_at DESC LIMIT 1 BY scope, date FORMAT JSONEachRow",
        from, to
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let rows = parse_json_each_row::<StrategyStateSnapshot>(
        &body,
        "failed to parse strategy state row",
    )?;
    Ok(rows
        .into_iter()
        .map(|row| ((row.scope.clone(), row.date), with_policy_position(row)))
        .collect())
}

pub fn insert_strategy_preferences(
    config: &StorageConfig,
    rows: &[StrategyPreferenceSnapshot],
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    ensure_strategy_preference_scope_columns(config)?;
    let min_date = rows
        .iter()
        .map(|row| row.date)
        .min()
        .context("missing min strategy date")?;
    let max_date = rows
        .iter()
        .map(|row| row.date)
        .max()
        .context("missing max strategy date")?;
    let scopes = rows
        .iter()
        .map(|row| row.analysis_scope.clone())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|scope| format!("'{}'", escape_sql_string(&scope)))
        .collect::<Vec<_>>()
        .join(",");
    execute_clickhouse_query(
        config,
        &format!(
            "ALTER TABLE quant.strategy_preference DELETE WHERE analysis_scope IN ({}) AND date BETWEEN '{}' AND '{}'",
            scopes, min_date, max_date
        ),
    )?;

    let payload = rows
        .iter()
        .map(|row| {
            serde_json::json!({
                "date": row.date.to_string(),
                "symbol": row.symbol,
                "analysis_scope": row.analysis_scope,
                "regime_basis_scope": row.regime_basis_scope,
                "value_left_score": row.value_left_score,
                "trend_pullback_score": row.trend_pullback_score,
                "trend_breakout_score": row.trend_breakout_score,
                "momentum_right_score": row.momentum_right_score,
                "best_strategy": match row.best_strategy {
                    core_domain::StrategyKind::ValueLeft => "VALUE_LEFT",
                    core_domain::StrategyKind::TrendPullback => "TREND_PULLBACK",
                    core_domain::StrategyKind::TrendBreakout => "TREND_BREAKOUT",
                    core_domain::StrategyKind::MomentumRight => "MOMENTUM_RIGHT",
                },
                "confidence": row.confidence,
                "alignment": row.alignment,
            })
        })
        .map(|row| serde_json::to_string(&row))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .join("\n");

    let query = "INSERT INTO quant.strategy_preference SETTINGS max_partitions_per_insert_block=10000 FORMAT JSONEachRow";
    let url = format!(
        "{}?database={}&query={}",
        config.clickhouse_url,
        config.clickhouse_database,
        urlencoding::encode(query)
    );
    let auth = clickhouse_auth_header(&config.clickhouse_user, &config.clickhouse_password);
    let response = clickhouse_client()
        .post(&url)
        .set("Authorization", &auth)
        .send_string(&payload)
        .context("failed to insert strategy preferences")?;
    let status = response.status();
    if status >= 400 {
        let body = read_body(response).unwrap_or_else(|_| format!("HTTP {}", status));
        anyhow::bail!(
            "strategy preference insert failed with status {}: {}",
            status, body
        );
    }
    Ok(())
}

pub fn fetch_strategy_preferences(
    config: &StorageConfig,
) -> Result<Vec<StrategyPreferenceSnapshot>> {
    ensure_strategy_preference_scope_columns(config)?;
    let query = "SELECT date,symbol,analysis_scope,regime_basis_scope,value_left_score,trend_pullback_score,trend_breakout_score,momentum_right_score,best_strategy,confidence,alignment FROM quant.strategy_preference ORDER BY analysis_scope,date,symbol FORMAT JSONEachRow";
    let url = format!(
        "{}?database={}&query={}",
        config.clickhouse_url,
        config.clickhouse_database,
        urlencoding::encode(query)
    );
    let auth = clickhouse_auth_header(&config.clickhouse_user, &config.clickhouse_password);
    let response = clickhouse_client()
        .post(&url)
        .set("Authorization", &auth)
        .send_string("")
        .context("failed to fetch strategy preferences")?;
    let status = response.status();
    if status >= 400 {
        let body = read_body(response).unwrap_or_else(|_| format!("HTTP {}", status));
        anyhow::bail!(
            "strategy preference fetch failed with status {}: {}",
            status, body
        );
    }
    let body = read_body(response)
        .context("failed to read strategy preference response")?;
    let mut rows = Vec::new();
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let mut row: serde_json::Value =
            serde_json::from_str(line).context("failed to parse strategy preference row")?;
        if let Some(best_strategy) = row.get("best_strategy").and_then(|value| value.as_str()) {
            row["best_strategy"] = match best_strategy {
                "VALUE_LEFT" => serde_json::json!("ValueLeft"),
                "TREND_PULLBACK" => serde_json::json!("TrendPullback"),
                "TREND_BREAKOUT" => serde_json::json!("TrendBreakout"),
                "MOMENTUM_RIGHT" => serde_json::json!("MomentumRight"),
                _ => serde_json::json!("ValueLeft"),
            };
        }
        if row.get("analysis_scope").is_none() {
            row["analysis_scope"] = serde_json::json!("GLOBAL");
        }
        if row.get("regime_basis_scope").is_none() {
            row["regime_basis_scope"] = serde_json::json!("GLOBAL");
        }
        rows.push(
            serde_json::from_value::<StrategyPreferenceSnapshot>(row)
                .context("failed to decode strategy preference snapshot")?,
        );
    }
    Ok(rows)
}

pub fn fetch_strategy_preference_for_symbol(
    config: &StorageConfig,
    date: NaiveDate,
    symbol: &str,
    scope: AnalysisScope,
) -> Result<Option<StrategyPreferenceSnapshot>> {
    ensure_strategy_preference_scope_columns(config)?;
    let query = format!(
        "SELECT date,symbol,analysis_scope,regime_basis_scope,value_left_score,trend_pullback_score,trend_breakout_score,momentum_right_score,best_strategy,confidence,alignment FROM quant.strategy_preference WHERE date = '{}' AND symbol = '{}' AND analysis_scope = '{}' LIMIT 1 FORMAT JSONEachRow",
        date,
        escape_sql_string(symbol),
        scope.as_str()
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let Some(line) = body.lines().find(|line| !line.trim().is_empty()) else {
        return Ok(None);
    };
    let mut row: serde_json::Value =
        serde_json::from_str(line).context("failed to parse strategy preference row")?;
    if let Some(best_strategy) = row.get("best_strategy").and_then(|value| value.as_str()) {
        row["best_strategy"] = match best_strategy {
            "VALUE_LEFT" => serde_json::json!("ValueLeft"),
            "TREND_PULLBACK" => serde_json::json!("TrendPullback"),
            "TREND_BREAKOUT" => serde_json::json!("TrendBreakout"),
            "MOMENTUM_RIGHT" => serde_json::json!("MomentumRight"),
            _ => serde_json::json!("ValueLeft"),
        };
    }
    if row.get("analysis_scope").is_none() {
        row["analysis_scope"] = serde_json::json!("GLOBAL");
    }
    if row.get("regime_basis_scope").is_none() {
        row["regime_basis_scope"] = serde_json::json!("GLOBAL");
    }
    Ok(Some(
        serde_json::from_value::<StrategyPreferenceSnapshot>(row)
            .context("failed to decode strategy preference snapshot")?,
    ))
}

pub fn fetch_latest_strategy_preference_date_for_scope(
    config: &StorageConfig,
    scope: AnalysisScope,
) -> Result<Option<NaiveDate>> {
    ensure_strategy_preference_scope_columns(config)?;
    fetch_max_date_for_table_with_filter(
        config,
        "strategy_preference",
        "analysis_scope",
        scope.as_str(),
    )
}

pub fn fetch_latest_strategy_preference_date_for_scope_on_or_before(
    config: &StorageConfig,
    scope: AnalysisScope,
    cutoff: NaiveDate,
) -> Result<Option<NaiveDate>> {
    ensure_strategy_preference_scope_columns(config)?;
    fetch_max_date_for_table_with_filter_on_or_before(
        config,
        "strategy_preference",
        "analysis_scope",
        scope.as_str(),
        cutoff,
    )
}

#[cfg(test)]
mod tests {
    use super::with_policy_position;
    use chrono::NaiveDate;
    use core_domain::{StrategyState, StrategyStateSnapshot};

    fn row(state: StrategyState, stored_pct: f64) -> StrategyStateSnapshot {
        StrategyStateSnapshot {
            date: NaiveDate::from_ymd_opt(2026, 12, 8).unwrap(),
            scope: "GLOBAL".to_string(),
            state,
            state_score: 50.37,
            transition_reason: "趋势减弱或风险/压力上升，降低仓位".to_string(),
            recommended_position_pct: stored_pct,
        }
    }

    #[test]
    fn legacy_stored_exposure_is_overridden_by_policy() {
        // 2026-12-08 was written by the pre-fix code with the legacy 30% ladder.
        let legacy = row(StrategyState::DeRisk, 30.0);
        let resolved = with_policy_position(legacy).recommended_position_pct;
        assert!((resolved - 55.0).abs() < 1e-9, "got {resolved}");
    }

    #[test]
    fn every_state_resolves_through_the_policy() {
        let cases = [
            (StrategyState::NoTrade, 25.0),
            (StrategyState::LeftProbe, 50.0),
            (StrategyState::ConfirmAdd, 85.0),
            (StrategyState::FullTrend, 100.0),
            (StrategyState::DeRisk, 55.0),
        ];
        for (state, expected) in cases {
            let resolved = with_policy_position(row(state, 0.0)).recommended_position_pct;
            assert!((resolved - expected).abs() < 1e-9, "{expected} != {resolved}");
        }
    }
}

/// Dates whose published verdict no longer matches the one first published.
///
/// `strategy_state` is append-only and readers take the newest version, so a
/// revised day otherwise looks like it always said the latest thing. The
/// comparison is **first published vs newest**, not newest vs previous: a day
/// that was recomputed twice could otherwise show "no change" even though the
/// verdict the user actually read on the night was different.
///
/// Exposure is taken from the current `StatePolicy`, never from the stored
/// column: legacy rows carry pre-G3 numbers (NO_TRADE was written as 0%), and
/// echoing those back would resurrect the exact口径 inconsistency G3 removed.
pub fn fetch_revised_strategy_days(
    config: &StorageConfig,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<core_domain::StrategyRevision>> {
    ensure_strategy_state_table(config)?;
    let query = format!(
        r#"SELECT date, scope,
                  arrayElement(versions, 1).2 AS first_state,
                  arrayElement(versions, -1).2 AS latest_state
           FROM (
             SELECT date, scope,
                    arraySort(x -> x.1, groupArray((computed_at, state))) AS versions
             FROM quant.strategy_state
             WHERE date BETWEEN '{}' AND '{}'
             GROUP BY date, scope
           )
           WHERE length(versions) >= 2
             AND arrayElement(versions, 1).2 != arrayElement(versions, -1).2
           ORDER BY date, scope FORMAT JSONEachRow"#,
        from, to
    );
    let body = fetch_clickhouse_text(config, &query)?;
    let mut revisions = Vec::new();
    for line in body.lines().filter(|line| !line.trim().is_empty()) {
        let row: serde_json::Value =
            serde_json::from_str(line).context("failed to parse revised strategy day")?;
        let Some(date_text) = row.get("date").and_then(|value| value.as_str()) else {
            continue;
        };
        let Ok(date) = NaiveDate::parse_from_str(date_text, "%Y-%m-%d") else {
            continue;
        };
        let first = row.get("first_state").and_then(|value| value.as_str()).unwrap_or_default();
        let latest = row.get("latest_state").and_then(|value| value.as_str()).unwrap_or_default();
        let (Some(first_state), Some(latest_state)) = (parse_state(first), parse_state(latest)) else {
            continue;
        };
        revisions.push(core_domain::StrategyRevision {
            date,
            scope: row
                .get("scope")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string(),
            from_state: first.to_string(),
            to_state: latest.to_string(),
            from_exposure_pct: first_state.recommended_position_pct(),
            to_exposure_pct: latest_state.recommended_position_pct(),
        });
    }
    Ok(revisions)
}

fn parse_state(raw: &str) -> Option<core_domain::StrategyState> {
    #[derive(serde::Deserialize)]
    struct Wrapper {
        state: core_domain::StrategyState,
    }
    serde_json::from_str::<Wrapper>(&format!("{{\"state\":\"{raw}\"}}"))
        .ok()
        .map(|wrapper| wrapper.state)
}

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::NaiveDate;
use core_domain::{
    AnalysisScope, DailyBar, EnvironmentSnapshot, MacroSnapshot, MarketRegimeSnapshot,
    StrategyState, StrategyStateSnapshot,
};

#[derive(Debug, Clone)]
pub struct MacroFactorSeries {
    pub factor_name: &'static str,
    pub source: &'static str,
    pub invert_score: bool,
    pub observations: Vec<(NaiveDate, f64)>,
}

fn rolling_min_max(values: &[f64], index: usize, lookback: usize) -> (f64, f64) {
    let start = index.saturating_sub(lookback.saturating_sub(1));
    let window = &values[start..=index];
    let min = window
        .iter()
        .fold(f64::INFINITY, |acc, value| acc.min(*value));
    let max = window
        .iter()
        .fold(f64::NEG_INFINITY, |acc, value| acc.max(*value));
    (min, max)
}

fn rolling_mean_std(values: &[f64], index: usize, lookback: usize) -> (f64, f64) {
    let start = index.saturating_sub(lookback.saturating_sub(1));
    let window = &values[start..=index];
    let mean = window.iter().sum::<f64>() / window.len() as f64;
    let variance = window.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / window.len() as f64;
    let std = variance.sqrt();
    (mean, std)
}

fn bounded_score(value: f64) -> f64 {
    value.clamp(0.0, 100.0)
}

pub fn build_macro_snapshots(series: &[MacroFactorSeries], lookback: usize) -> Vec<MacroSnapshot> {
    let mut snapshots = Vec::new();
    for factor in series {
        let values: Vec<f64> = factor
            .observations
            .iter()
            .map(|(_, value)| *value)
            .collect();
        for (index, (date, value)) in factor.observations.iter().enumerate() {
            // TASK-080F: Fed Funds uses Z-score instead of min/max normalization
            // to avoid regime clustering (zero-rate vs hiking period)
            let raw_score = if factor.factor_name == "fed_funds" {
                let (mean, std) = rolling_mean_std(&values, index, lookback);
                if std < f64::EPSILON {
                    50.0
                } else {
                    let z_score = (value - mean) / std;
                    // TASK-080F: Cap Z-score to avoid regime clustering at extremes
                    // Raw Z-scores can reach ±15 during regime transitions (e.g. 2020→2022)
                    // Capping at ±3 maps to score range [5, 95] without 0/100 clustering
                    let capped_z = z_score.clamp(-3.0, 3.0);
                    // Invert: high Fed Funds (positive Z) = tight = bad → low score
                    50.0 - capped_z * 15.0
                }
            } else {
                let (min, max) = rolling_min_max(&values, index, lookback);
                if (max - min).abs() < f64::EPSILON {
                    50.0
                } else if factor.invert_score {
                    ((max - value) / (max - min)) * 100.0
                } else {
                    ((value - min) / (max - min)) * 100.0
                }
            };
            snapshots.push(MacroSnapshot {
                date: *date,
                factor_name: factor.factor_name.to_string(),
                factor_value: *value,
                factor_score: bounded_score(raw_score),
                factor_source: factor.source.to_string(),
            });
        }
    }
    snapshots
}

fn rolling_mean(values: &[f64], index: usize, period: usize) -> Option<f64> {
    if index + 1 < period {
        return None;
    }
    let window = &values[index + 1 - period..=index];
    Some(window.iter().sum::<f64>() / period as f64)
}

fn trend_score_for_anchor(bars: &[DailyBar]) -> BTreeMap<NaiveDate, f64> {
    let closes: Vec<f64> = bars.iter().map(|bar| bar.close).collect();
    let mut result = BTreeMap::new();
    for (index, bar) in bars.iter().enumerate() {
        let ma20 = rolling_mean(&closes, index, 20);
        let ma60 = rolling_mean(&closes, index, 60);
        let score = match (ma20, ma60) {
            (Some(ma20), Some(ma60)) if bar.close > ma20 && ma20 > ma60 => 85.0,
            (Some(ma20), Some(_)) if bar.close > ma20 => 65.0,
            (Some(_), Some(ma60)) if bar.close > ma60 => 50.0,
            (Some(_), Some(_)) => 25.0,
            _ => 50.0,
        };
        result.insert(bar.date, score);
    }
    result
}

pub fn build_market_regimes(
    macro_snapshots: &[MacroSnapshot],
    cn_anchor: &[DailyBar],
    hk_anchor: &[DailyBar],
) -> Vec<MarketRegimeSnapshot> {
    let mut grouped: HashMap<NaiveDate, HashMap<String, f64>> = HashMap::new();
    let mut factor_history: HashMap<String, BTreeMap<NaiveDate, f64>> = HashMap::new();
    for row in macro_snapshots {
        grouped
            .entry(row.date)
            .or_default()
            .insert(row.factor_name.clone(), row.factor_score);
        factor_history
            .entry(row.factor_name.clone())
            .or_default()
            .insert(row.date, row.factor_score);
    }

    let cn_trend = trend_score_for_anchor(cn_anchor);
    let hk_trend = trend_score_for_anchor(hk_anchor);
    let all_dates = cn_trend
        .keys()
        .chain(hk_trend.keys())
        .copied()
        .collect::<BTreeSet<_>>();

    let mut rows = Vec::new();
    for date in all_dates {
        let Some((macro_as_of_date, macro_risk_score, macro_liquidity_score)) = (|| {
            let mut factor_dates = Vec::new();

            // Point-in-time rule: a macro factor dated `d` may only inform a
            // market date `T` when `d < T`, never `d == T`.
            //
            // Every factor here is a US observation (VIXCLS / DGS10 / DTWEXBGS /
            // DFF). A US session dated `d` closes at 05:00 Beijing on `d + 1`,
            // i.e. AFTER the A-share close of day `d` itself. So `d == T` is
            // information that did not exist when T's state was first published.
            //
            // At first-publication time the old `range(..=date)` happened to
            // pick `d = T-1` anyway (T's US close had not happened yet), so this
            // restriction does not change what a same-day run sees. It changes
            // RECOMPUTATION: without it, recomputing T after the US session
            // closed silently injects T's US close into T's own state. Measured
            // 2026-12-11: 12-10 CN risk_score 43.29 (run at 23:56 on 12-10) vs
            // 27.74 (rerun at 15:48 on 12-11), flipping CN from NO_TRADE 25% to
            // CONFIRM_ADD 85% — a one-session look-ahead that rewrote a
            // published conclusion.
            let resolve_group = |names: &[&str], factor_dates: &mut Vec<NaiveDate>| {
                let values = names
                    .iter()
                    .filter_map(|factor_name| {
                        let history = factor_history.get(*factor_name)?;
                        let (as_of_date, score) = history.range(..date).next_back()?;
                        factor_dates.push(*as_of_date);
                        Some(*score)
                    })
                    .collect::<Vec<_>>();
                (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
            };

            let macro_risk_score =
                resolve_group(&["vix", "dollar_index"], &mut factor_dates).unwrap_or(50.0);
            let macro_liquidity_score =
                resolve_group(&["us10y", "fed_funds"], &mut factor_dates).unwrap_or(50.0);

            if factor_dates.is_empty() {
                return None;
            }

            Some((
                factor_dates.into_iter().min()?,
                macro_risk_score,
                macro_liquidity_score,
            ))
        })() else {
            continue;
        };

        for scope in [AnalysisScope::Global, AnalysisScope::Cn, AnalysisScope::Hk] {
            let trend_score = match scope {
                AnalysisScope::Global => {
                    let trend_components =
                        [cn_trend.get(&date).copied(), hk_trend.get(&date).copied()]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>();
                    if trend_components.is_empty() {
                        50.0
                    } else {
                        trend_components.iter().sum::<f64>() / trend_components.len() as f64
                    }
                }
                AnalysisScope::Cn => cn_trend.get(&date).copied().unwrap_or(50.0),
                AnalysisScope::Hk => hk_trend.get(&date).copied().unwrap_or(50.0),
            };
            let regime_label =
                if trend_score >= 60.0 && macro_liquidity_score >= 50.0 && macro_risk_score >= 55.0
                {
                    "risk_on"
                } else if trend_score < 40.0 || macro_risk_score < 40.0 {
                    "risk_off"
                } else {
                    "neutral"
                };
            rows.push(MarketRegimeSnapshot {
                date,
                macro_as_of_date,
                market: scope.as_str().to_string(),
                trend_score,
                liquidity_score: macro_liquidity_score,
                risk_score: macro_risk_score,
                regime_label: regime_label.to_string(),
            });
        }
    }
    rows
}

/// Build a strategy state snapshot from regime + environment.
///
/// State transitions are based on trend strength, risk level, market breadth,
/// liquidity and stress proxies.  The rules are intentionally conservative:
/// - liquidity crisis => NO_TRADE regardless of other signals
/// - high risk or weakening trend => DE_RISK
/// - strong trend + healthy breadth + low risk => FULL_TREND
/// - improving but not yet confirmed => CONFIRM_ADD
/// - deeply depressed but not crashing => LEFT_PROBE
pub fn build_strategy_state(
    regime: &MarketRegimeSnapshot,
    environment: &EnvironmentSnapshot,
) -> StrategyStateSnapshot {
    let trend = regime.trend_score;
    let risk = regime.risk_score;
    let liquidity = regime.liquidity_score;
    let breadth = environment.breadth_pct;
    let env_score = environment.environment_score;
    let stress = environment.stress_proxy_score;

    let (state, reason) = if liquidity < 20.0 || (trend < 25.0 && risk > 75.0) {
        (
            StrategyState::NoTrade,
            "流动性极度紧张或市场极度低迷，全面观望",
        )
    } else if trend < 45.0 && breadth < 35.0 && env_score < 45.0 && risk < 65.0 {
        (
            StrategyState::LeftProbe,
            "市场低迷但未到崩溃边缘，可能触底，小仓位试探",
        )
    } else if trend > 70.0 && risk < 40.0 && breadth > 50.0 && env_score > 60.0 && stress < 60.0 {
        (
            StrategyState::FullTrend,
            "趋势明确，风险可控，广度健康，满仓操作",
        )
    } else if trend > 55.0 && env_score > 50.0 && breadth > 35.0 && risk < 55.0 {
        (StrategyState::ConfirmAdd, "趋势初步确认，逐步加仓")
    } else if trend < 55.0 || risk > 60.0 || stress > 70.0 {
        (StrategyState::DeRisk, "趋势减弱或风险/压力上升，降低仓位")
    } else {
        (StrategyState::NoTrade, "市场状态不明确，保持观望")
    };

    let state_score = (trend * 0.35 + (100.0 - risk) * 0.25 + breadth * 0.20 + env_score * 0.20)
        .clamp(0.0, 100.0);

    // G3 single source of truth: never persist a literal here. Until 2026-12-08
    // this function hardcoded 0/20/60/100/30, so `strategy_state.recommended_position_pct`
    // kept legacy numbers while the live preclose layer and the L4 pack already
    // computed 25/50/85/100/55 from `StatePolicy`. Same day, two answers.
    let recommended_position_pct = state.recommended_position_pct();
    StrategyStateSnapshot {
        date: regime.date,
        scope: regime.market.clone(),
        state,
        state_score,
        transition_reason: reason.to_string(),
        recommended_position_pct,
    }
}

/// Detailed attribution record for the state machine decision.
#[derive(Debug, Clone)]
pub struct StrategyStateDetailed {
    pub date: NaiveDate,
    pub scope: String,
    pub state: StrategyState,
    pub state_score: f64,
    pub position_pct: f64,
    pub transition_reason: String,
    pub trend: f64,
    pub risk: f64,
    pub liquidity: f64,
    pub breadth: f64,
    pub env_score: f64,
    pub stress: f64,
    pub branch_taken: String,
    pub conditions: Vec<ConditionEval>,
    pub trigger_conditions: Vec<String>,
}

/// Per-branch condition evaluation result.
#[derive(Debug, Clone)]
pub struct ConditionEval {
    pub branch: String,
    pub liquidity_crisis: bool,
    pub trend_extremely_low: bool,
    pub risk_extremely_high: bool,
    pub trend_low: bool,
    pub breadth_low: bool,
    pub env_score_low: bool,
    pub risk_moderate_high: bool,
    pub trend_high: bool,
    pub risk_low: bool,
    pub breadth_high: bool,
    pub env_score_high: bool,
    pub stress_low: bool,
    pub trend_moderate: bool,
    pub risk_moderate: bool,
    pub stress_high: bool,
    pub all_true: bool,
}

/// Build a detailed strategy state snapshot from regime + environment.
///
/// Same logic as `build_strategy_state`, but returns a detailed attribution
/// record including all intermediate condition evaluations.
pub fn build_strategy_state_detailed(
    regime: &MarketRegimeSnapshot,
    environment: &EnvironmentSnapshot,
) -> StrategyStateDetailed {
    let trend = regime.trend_score;
    let risk = regime.risk_score;
    let liquidity = regime.liquidity_score;
    let breadth = environment.breadth_pct;
    let env_score = environment.environment_score;
    let stress = environment.stress_proxy_score;

    let c1_liquidity_crisis = liquidity < 20.0;
    let c1_trend_extremely_low = trend < 25.0;
    let c1_risk_extremely_high = risk > 75.0;
    let c1_all_true = c1_liquidity_crisis || (c1_trend_extremely_low && c1_risk_extremely_high);

    let c2_trend_low = trend < 45.0;
    let c2_breadth_low = breadth < 35.0;
    let c2_env_score_low = env_score < 45.0;
    let c2_risk_moderate_high = risk < 65.0;
    let c2_all_true = c2_trend_low && c2_breadth_low && c2_env_score_low && c2_risk_moderate_high;

    let c3_trend_high = trend > 70.0;
    let c3_risk_low = risk < 40.0;
    let c3_breadth_high = breadth > 50.0;
    let c3_env_score_high = env_score > 60.0;
    let c3_stress_low = stress < 60.0;
    let c3_all_true =
        c3_trend_high && c3_risk_low && c3_breadth_high && c3_env_score_high && c3_stress_low;

    let c4_trend_moderate = trend > 55.0;
    let c4_env_score_high = env_score > 50.0;
    let c4_breadth_moderate = breadth > 35.0;
    let c4_risk_low = risk < 55.0;
    let c4_all_true =
        c4_trend_moderate && c4_env_score_high && c4_breadth_moderate && c4_risk_low;

    let c5_trend_moderate = trend < 55.0;
    let c5_risk_moderate = risk > 60.0;
    let c5_stress_high = stress > 70.0;
    let c5_all_true = c5_trend_moderate || c5_risk_moderate || c5_stress_high;

    let (state, reason, position_pct, branch_taken, trigger_conditions) =
        if c1_all_true {
            let mut triggers = Vec::new();
            if c1_liquidity_crisis {
                triggers.push("liquidity < 20.0".to_string());
            }
            if c1_trend_extremely_low && c1_risk_extremely_high {
                triggers.push("trend < 25.0 && risk > 75.0".to_string());
            }
            (
                StrategyState::NoTrade,
                "流动性极度紧张或市场极度低迷，全面观望",
                0.0,
                "no_trade_liquidity".to_string(),
                triggers,
            )
        } else if c2_all_true {
            let mut triggers = Vec::new();
            if c2_trend_low {
                triggers.push("trend < 45.0".to_string());
            }
            if c2_breadth_low {
                triggers.push("breadth < 35.0".to_string());
            }
            if c2_env_score_low {
                triggers.push("env_score < 45.0".to_string());
            }
            if c2_risk_moderate_high {
                triggers.push("risk < 65.0".to_string());
            }
            (
                StrategyState::LeftProbe,
                "市场低迷但未到崩溃边缘，可能触底，小仓位试探",
                20.0,
                "left_probe".to_string(),
                triggers,
            )
        } else if c3_all_true {
            let mut triggers = Vec::new();
            if c3_trend_high {
                triggers.push("trend > 70.0".to_string());
            }
            if c3_risk_low {
                triggers.push("risk < 40.0".to_string());
            }
            if c3_breadth_high {
                triggers.push("breadth > 50.0".to_string());
            }
            if c3_env_score_high {
                triggers.push("env_score > 60.0".to_string());
            }
            if c3_stress_low {
                triggers.push("stress < 60.0".to_string());
            }
            (
                StrategyState::FullTrend,
                "趋势明确，风险可控，广度健康，满仓操作",
                100.0,
                "full_trend".to_string(),
                triggers,
            )
        } else if c4_all_true {
            let mut triggers = Vec::new();
            if c4_trend_moderate {
                triggers.push("trend > 55.0".to_string());
            }
            if c4_env_score_high {
                triggers.push("env_score > 50.0".to_string());
            }
            if c4_breadth_moderate {
                triggers.push("breadth > 35.0".to_string());
            }
            if c4_risk_low {
                triggers.push("risk < 55.0".to_string());
            }
            (
                StrategyState::ConfirmAdd,
                "趋势初步确认，逐步加仓",
                60.0,
                "confirm_add".to_string(),
                triggers,
            )
        } else if c5_all_true {
            let mut triggers = Vec::new();
            if c5_trend_moderate {
                triggers.push("trend < 55.0".to_string());
            }
            if c5_risk_moderate {
                triggers.push("risk > 60.0".to_string());
            }
            if c5_stress_high {
                triggers.push("stress > 70.0".to_string());
            }
            (
                StrategyState::DeRisk,
                "趋势减弱或风险/压力上升，降低仓位",
                30.0,
                "derisk".to_string(),
                triggers,
            )
        } else {
            (
                StrategyState::NoTrade,
                "市场状态不明确，保持观望",
                0.0,
                "no_trade_fallback".to_string(),
                vec!["fallback".to_string()],
            )
        };

    let state_score = (trend * 0.35 + (100.0 - risk) * 0.25 + breadth * 0.20 + env_score * 0.20)
        .clamp(0.0, 100.0);

    let conditions = vec![
        ConditionEval {
            branch: "no_trade_liquidity".to_string(),
            liquidity_crisis: c1_liquidity_crisis,
            trend_extremely_low: c1_trend_extremely_low,
            risk_extremely_high: c1_risk_extremely_high,
            trend_low: false,
            breadth_low: false,
            env_score_low: false,
            risk_moderate_high: false,
            trend_high: false,
            risk_low: false,
            breadth_high: false,
            env_score_high: false,
            stress_low: false,
            trend_moderate: false,
            risk_moderate: false,
            stress_high: false,
            all_true: c1_all_true,
        },
        ConditionEval {
            branch: "left_probe".to_string(),
            liquidity_crisis: false,
            trend_extremely_low: false,
            risk_extremely_high: false,
            trend_low: c2_trend_low,
            breadth_low: c2_breadth_low,
            env_score_low: c2_env_score_low,
            risk_moderate_high: c2_risk_moderate_high,
            trend_high: false,
            risk_low: false,
            breadth_high: false,
            env_score_high: false,
            stress_low: false,
            trend_moderate: false,
            risk_moderate: false,
            stress_high: false,
            all_true: c2_all_true,
        },
        ConditionEval {
            branch: "full_trend".to_string(),
            liquidity_crisis: false,
            trend_extremely_low: false,
            risk_extremely_high: false,
            trend_low: false,
            breadth_low: false,
            env_score_low: false,
            risk_moderate_high: false,
            trend_high: c3_trend_high,
            risk_low: c3_risk_low,
            breadth_high: c3_breadth_high,
            env_score_high: c3_env_score_high,
            stress_low: c3_stress_low,
            trend_moderate: false,
            risk_moderate: false,
            stress_high: false,
            all_true: c3_all_true,
        },
        ConditionEval {
            branch: "confirm_add".to_string(),
            liquidity_crisis: false,
            trend_extremely_low: false,
            risk_extremely_high: false,
            trend_low: false,
            breadth_low: false,
            env_score_low: false,
            risk_moderate_high: false,
            trend_high: false,
            risk_low: false,
            breadth_high: false,
            env_score_high: c4_env_score_high,
            stress_low: false,
            trend_moderate: c4_trend_moderate,
            risk_moderate: false,
            stress_high: false,
            all_true: c4_all_true,
        },
        ConditionEval {
            branch: "derisk".to_string(),
            liquidity_crisis: false,
            trend_extremely_low: false,
            risk_extremely_high: false,
            trend_low: false,
            breadth_low: false,
            env_score_low: false,
            risk_moderate_high: false,
            trend_high: false,
            risk_low: false,
            breadth_high: false,
            env_score_high: false,
            stress_low: false,
            trend_moderate: c5_trend_moderate,
            risk_moderate: c5_risk_moderate,
            stress_high: c5_stress_high,
            all_true: c5_all_true,
        },
        ConditionEval {
            branch: "no_trade_fallback".to_string(),
            liquidity_crisis: false,
            trend_extremely_low: false,
            risk_extremely_high: false,
            trend_low: false,
            breadth_low: false,
            env_score_low: false,
            risk_moderate_high: false,
            trend_high: false,
            risk_low: false,
            breadth_high: false,
            env_score_high: false,
            stress_low: false,
            trend_moderate: false,
            risk_moderate: false,
            stress_high: false,
            all_true: false,
        },
    ];

    StrategyStateDetailed {
        date: regime.date,
        scope: regime.market.clone(),
        state,
        state_score,
        position_pct,
        transition_reason: reason.to_string(),
        trend,
        risk,
        liquidity,
        breadth,
        env_score,
        stress,
        branch_taken,
        conditions,
        trigger_conditions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_anchor(symbol: &str, closes: &[f64]) -> Vec<DailyBar> {
        let start = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        closes
            .iter()
            .enumerate()
            .map(|(index, close)| DailyBar {
                date: start + chrono::Duration::days(index as i64),
                symbol: symbol.to_string(),
                open: *close,
                high: *close,
                low: *close,
                close: *close,
                volume: 1_000.0,
                turnover: Some(10_000.0),
            })
            .collect()
    }

    /// A macro factor dated `T` carries the US session that only closes at
    /// 05:00 Beijing on `T+1`. It therefore must never inform the market state
    /// of `T` itself — otherwise recomputing a published day after the US close
    /// silently rewrites it (the 2026-12-10 CN 25% -> 85% flip).
    #[test]
    fn macro_factor_dated_t_is_never_used_for_market_date_t() {
        let start = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        let dates = (0..65)
            .map(|offset| start + chrono::Duration::days(offset))
            .collect::<Vec<_>>();
        let last = *dates.last().unwrap();
        let macro_snapshots = dates
            .iter()
            .flat_map(|date| {
                // Baseline risk 20 everywhere, then a violent 95 printed on the
                // final US session. If the cutoff leaks, T's own risk jumps.
                let vix = if *date == last { 95.0 } else { 20.0 };
                [
                    ("vix", vix),
                    ("dollar_index", 20.0),
                    ("us10y", 50.0),
                    ("fed_funds", 50.0),
                ]
                .into_iter()
                .map(move |(factor_name, factor_score)| MacroSnapshot {
                    date: *date,
                    factor_name: factor_name.to_string(),
                    factor_value: factor_score,
                    factor_score,
                    factor_source: "test".to_string(),
                })
            })
            .collect::<Vec<_>>();
        let cn_anchor = build_anchor("000300", &vec![10.0; 65]);
        let hk_anchor = build_anchor("HSI", &vec![10.0; 65]);

        let rows = build_market_regimes(&macro_snapshots, &cn_anchor, &hk_anchor);
        let cn_last = rows
            .iter()
            .find(|row| row.date == last && row.market == "CN")
            .expect("CN row for the last date");

        assert!(
            (cn_last.risk_score - 20.0).abs() < 1e-9,
            "T must use T-1 factors, got risk {}",
            cn_last.risk_score
        );
        assert_eq!(
            cn_last.macro_as_of_date,
            last - chrono::Duration::days(1),
            "macro as-of must be strictly before the market date"
        );
    }

    #[test]
    fn build_market_regimes_outputs_global_cn_hk_rows() {
        let start = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        let dates = (0..65)
            .map(|offset| start + chrono::Duration::days(offset))
            .collect::<Vec<_>>();
        let macro_snapshots = dates
            .iter()
            .flat_map(|date| {
                [
                    ("vix", 80.0),
                    ("dollar_index", 80.0),
                    ("us10y", 80.0),
                    ("fed_funds", 80.0),
                ]
                .into_iter()
                .map(move |(factor_name, factor_score)| MacroSnapshot {
                    date: *date,
                    factor_name: factor_name.to_string(),
                    factor_value: factor_score,
                    factor_score,
                    factor_source: "test".to_string(),
                })
            })
            .collect::<Vec<_>>();
        let cn_anchor = build_anchor(
            "000300",
            &(1..=65).map(|value| value as f64).collect::<Vec<_>>(),
        );
        let hk_anchor = build_anchor(
            "HSI",
            &(1..=65).rev().map(|value| value as f64).collect::<Vec<_>>(),
        );

        let rows = build_market_regimes(&macro_snapshots, &cn_anchor, &hk_anchor);
        let latest_date = *dates.last().unwrap();
        let latest_rows = rows
            .iter()
            .filter(|row| row.date == latest_date)
            .collect::<Vec<_>>();

        assert_eq!(latest_rows.len(), 3);
        let by_scope = latest_rows
            .into_iter()
            .map(|row| (row.market.as_str(), row))
            .collect::<std::collections::BTreeMap<_, _>>();

        assert_eq!(by_scope.get("CN").unwrap().regime_label, "risk_on");
        assert_eq!(by_scope.get("HK").unwrap().regime_label, "risk_off");
        assert_eq!(by_scope.get("GLOBAL").unwrap().regime_label, "neutral");
        assert!(
            by_scope.get("CN").unwrap().trend_score > by_scope.get("GLOBAL").unwrap().trend_score
        );
        assert!(
            by_scope.get("HK").unwrap().trend_score < by_scope.get("GLOBAL").unwrap().trend_score
        );
    }

    fn regime_fixture(trend: f64, liquidity: f64, risk: f64) -> MarketRegimeSnapshot {
        let date = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        MarketRegimeSnapshot {
            date,
            macro_as_of_date: date,
            market: "GLOBAL".to_string(),
            trend_score: trend,
            liquidity_score: liquidity,
            risk_score: risk,
            regime_label: "risk_off".to_string(),
        }
    }

    fn environment_fixture(breadth: f64, score: f64, stress: f64) -> EnvironmentSnapshot {
        let date = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        EnvironmentSnapshot {
            date,
            scope: "GLOBAL".to_string(),
            regime_as_of_date: date,
            breadth_as_of_date: date,
            stress_as_of_date: date,
            breadth_eligible_count: 20,
            breadth_above_count: 6,
            breadth_pct: breadth,
            breadth_pct_sma5: Some(breadth),
            breadth_5d_delta: Some(0.0),
            breadth_state: "neutral".to_string(),
            volume_expansion_pct: Some(0.0),
            turnover_coverage_pct: None,
            liquidity_proxy_score: score,
            stress_proxy_score: stress,
            environment_score: score,
            environment_label: "fragile".to_string(),
        }
    }

    #[test]
    fn de_risk_persists_policy_exposure_not_legacy_ladder() {
        let snapshot = build_strategy_state(
            &regime_fixture(45.0, 40.0, 50.0),
            &environment_fixture(30.0, 40.0, 50.0),
        );
        assert_eq!(snapshot.state, StrategyState::DeRisk);
        // T2 (weak) resolves DE_RISK to 55%. Before 2026-12-08 this function
        // hardcoded 30%, which is what the daily report kept showing.
        assert!((snapshot.recommended_position_pct - 55.0).abs() < 1e-9);
        assert!(
            (snapshot.recommended_position_pct
                - core_domain::StatePolicy::default().exposure_pct(&snapshot.state))
            .abs()
                < 1e-9,
            "persisted exposure must equal the policy value"
        );
    }
}

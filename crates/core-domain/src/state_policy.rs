//! Execution policy: how a [`StrategyState`] constrains portfolio exposure.
//!
//! This is the **single source of truth** for the "state → (new entries, target
//! exposure)" mapping, shared by the backtest engine and the live preclose
//! layer (G3). Before this module the same numbers existed in three places
//! (`backtest_engine::state_limits`, `StrategyState::recommended_position_pct`,
//! and an implicit binary gate in `analyze_preclose`), which is how backtests
//! and daily advice drifted apart.
//!
//! This is NOT a market-state abstraction and NOT a scoring indicator: it is an
//! execution parameter set. ADR-105 (domain model freeze) does not apply.
//!
//! ## Semantics that callers must preserve
//!
//! `max_holdings` gates **new entries only**. A downgrade must not liquidate
//! existing positions — exits are driven solely by the symbol's own
//! `Reduce`/`Sell` signal. This is why the baseline strategy holds positions
//! for a median of ~76 days despite 60–76 state switches per year.

use crate::StrategyState;
use serde::{Deserialize, Serialize};

/// Default cap on concurrent positions ("configured max" in [`StatePolicy::limits`]).
///
/// Single source for every caller that used to hardcode 3: the CLI
/// `run-backtest` default, `BacktestConfig::default()`, the dashboard backtest
/// refresh, and the live preclose / focus-scenario paths.
///
/// Calibrated 2026-12-12 from the K grid (CN/HK/GLOBAL × full history + 2020
/// clean window, T2 weak gate). See `docs/bgcm-integration-plan.md` §2.6 and
/// §7. Robust findings, not the point estimate:
///   - drawdown improved in **all four** windows (CN -5.42pp, CN-2020 -2.47pp,
///     CN-2023+ -0.97pp, GLOBAL -2.36pp);
///   - `K <= 2` is clearly harmful (Sharpe 0.302 / 0.455 vs 0.615);
///   - the K=4 *peak* in Sharpe is likely noise (max of 8 trials), so this
///     constant is defended by drawdown, not by the Sharpe peak.
pub const DEFAULT_MAX_HOLDINGS: usize = 4;

/// State → execution limits.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StateLimits {
    /// Maximum number of concurrent positions (new entries only).
    pub max_holdings: usize,
    /// Target exposure as a fraction of initial capital (0.0–1.0).
    pub exposure: f64,
}

impl StateLimits {
    pub fn exposure_pct(self) -> f64 {
        self.exposure * 100.0
    }

    /// A permissive limit used when no state is available (no gate).
    pub fn unconstrained(configured_max: usize) -> Self {
        Self {
            max_holdings: configured_max,
            exposure: 1.0,
        }
    }
}

/// Preset gate strengths. Names are stable because they are persisted in
/// `backtest_run.config_summary`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GateProfile {
    /// No gate: full exposure in every state (T1).
    NoGate,
    /// Mild gate: keep 1–3 best names at reduced exposure (T2, default).
    Weak,
    /// Legacy清仓式 gate; kept only to reproduce historical runs (T3).
    Strong,
}

impl GateProfile {
    pub fn name(self) -> &'static str {
        match self {
            Self::NoGate => "t1-no-gate",
            Self::Weak => "t2-weak",
            Self::Strong => "t3-strong",
        }
    }

    pub fn from_name(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "t1" | "no-gate" | "nogate" | "t1-no-gate" => Some(Self::NoGate),
            "t2" | "weak" | "t2-weak" => Some(Self::Weak),
            "t3" | "strong" | "t3-strong" => Some(Self::Strong),
            _ => None,
        }
    }
}

/// Resolved execution policy.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StatePolicy {
    profile: GateProfile,
}

impl StatePolicy {
    pub fn new(profile: GateProfile) -> Self {
        Self { profile }
    }

    pub fn profile(self) -> GateProfile {
        self.profile
    }

    pub fn name(self) -> &'static str {
        self.profile.name()
    }

    /// Resolve the limits for `state` given the caller's configured max holdings.
    ///
    /// `configured_max` is always an upper bound; presets never exceed it.
    pub fn limits(self, state: &StrategyState, configured_max: usize) -> StateLimits {
        let (holdings, exposure) = match self.profile {
            GateProfile::NoGate => (configured_max, 1.0),
            GateProfile::Weak => match state {
                StrategyState::NoTrade => (1, 0.25),
                StrategyState::LeftProbe => (2, 0.50),
                StrategyState::ConfirmAdd => (3, 0.85),
                StrategyState::FullTrend => (configured_max, 1.0),
                StrategyState::DeRisk => (2, 0.55),
            },
            GateProfile::Strong => match state {
                StrategyState::NoTrade => (0, 0.0),
                StrategyState::LeftProbe => (1, 0.20),
                StrategyState::ConfirmAdd => (2, 0.60),
                StrategyState::FullTrend => (configured_max, 1.0),
                StrategyState::DeRisk => (1, 0.30),
            },
        };
        StateLimits {
            max_holdings: holdings.min(configured_max),
            exposure,
        }
    }

    /// Display helper for reports (`0.0`–`100.0`).
    pub fn exposure_pct(self, state: &StrategyState) -> f64 {
        self.limits(state, usize::MAX).exposure_pct()
    }
}

impl Default for StatePolicy {
    fn default() -> Self {
        // Default T2: the robust choice from the 2026-12-05 cross-scope grid
        // (CN 0.580 / GLOBAL 0.317 / HK -0.101; average Sharpe 0.265, the best
        // of the four candidates). See
        // research/strategic-audit/2026-12-05-baseline-benchmark.md §19.
        Self::new(GateProfile::Weak)
    }
}

/// Environment variable that overrides the policy used by the **live** paths
/// (`analyze_preclose`, `focus_scenarios`, the dashboard backtest refresh).
pub const LIVE_POLICY_ENV: &str = "QUANT_STATE_POLICY";

impl StatePolicy {
    /// Policy for the live operator paths.
    ///
    /// Every live path used to hardcode `StatePolicy::default()`, while the CLI
    /// exposed `run-backtest --state-policy t1|t2|t3`. That is how a backtest
    /// on `t1` and a daily recommendation on `t2` could coexist (G3 residual
    /// drift). All live callers now resolve through this single function, so
    /// overriding `QUANT_STATE_POLICY` moves the backtest replay and the live
    /// advice together — or not at all.
    ///
    /// Unknown values fall back to [`StatePolicy::default`] rather than
    /// erroring: a typo must not take down the preclose path.
    pub fn live() -> Self {
        std::env::var(LIVE_POLICY_ENV)
            .ok()
            .and_then(|raw| GateProfile::from_name(&raw))
            .map(Self::new)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [StrategyState; 5] = [
        StrategyState::NoTrade,
        StrategyState::LeftProbe,
        StrategyState::ConfirmAdd,
        StrategyState::FullTrend,
        StrategyState::DeRisk,
    ];

    #[test]
    fn default_is_weak_profile() {
        assert_eq!(StatePolicy::default().profile(), GateProfile::Weak);
        assert_eq!(StatePolicy::default().name(), "t2-weak");
    }

    #[test]
    fn weak_profile_matches_calibrated_numbers() {
        let policy = StatePolicy::default();
        let expected = [
            (1, 0.25),
            (2, 0.50),
            (3, 0.85),
            (3, 1.00),
            (2, 0.55),
        ];
        for (state, (holdings, exposure)) in STATES.iter().zip(expected) {
            let limits = policy.limits(state, 3);
            assert_eq!(limits.max_holdings, holdings, "holdings for {state:?}");
            assert!((limits.exposure - exposure).abs() < 1e-9, "exposure for {state:?}");
        }
    }

    #[test]
    fn strong_profile_reproduces_legacy_behaviour() {
        let policy = StatePolicy::new(GateProfile::Strong);
        let expected = [
            (0, 0.0),
            (1, 0.20),
            (2, 0.60),
            (3, 1.00),
            (1, 0.30),
        ];
        for (state, (holdings, exposure)) in STATES.iter().zip(expected) {
            let limits = policy.limits(state, 3);
            assert_eq!(limits.max_holdings, holdings, "holdings for {state:?}");
            assert!((limits.exposure - exposure).abs() < 1e-9);
        }
    }

    #[test]
    fn no_gate_profile_is_permissive() {
        let policy = StatePolicy::new(GateProfile::NoGate);
        for state in STATES {
            let limits = policy.limits(&state, 5);
            assert_eq!(limits.max_holdings, 5);
            assert!((limits.exposure - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn configured_max_is_always_an_upper_bound() {
        let policy = StatePolicy::default();
        for state in STATES {
            assert!(policy.limits(&state, 1).max_holdings <= 1);
            assert!(policy.limits(&state, 2).max_holdings <= 2);
        }
    }

    #[test]
    fn profile_names_round_trip() {
        for profile in [GateProfile::NoGate, GateProfile::Weak, GateProfile::Strong] {
            assert_eq!(GateProfile::from_name(profile.name()), Some(profile));
        }
        assert_eq!(GateProfile::from_name("t2"), Some(GateProfile::Weak));
        assert_eq!(GateProfile::from_name("STRONG"), Some(GateProfile::Strong));
        assert_eq!(GateProfile::from_name("unknown"), None);
    }

    #[test]
    fn exposure_pct_is_percent_scale() {
        let policy = StatePolicy::default();
        assert!((policy.exposure_pct(&StrategyState::NoTrade) - 25.0).abs() < 1e-9);
        assert!((policy.exposure_pct(&StrategyState::FullTrend) - 100.0).abs() < 1e-9);
    }

    /// Pins the K=4 calibration point so a future edit has to be deliberate.
    /// Rationale and the four-window evidence live on `DEFAULT_MAX_HOLDINGS`.
    #[test]
    fn default_max_holdings_is_the_calibrated_four() {
        assert_eq!(DEFAULT_MAX_HOLDINGS, 4);
        let limits =
            StatePolicy::default().limits(&StrategyState::FullTrend, DEFAULT_MAX_HOLDINGS);
        assert_eq!(limits.max_holdings, DEFAULT_MAX_HOLDINGS);
    }

    /// The live paths must not diverge from `Default` unless the operator
    /// explicitly overrides the env var. `cargo test` runs without it set.
    #[test]
    fn live_policy_falls_back_to_default() {
        if std::env::var(LIVE_POLICY_ENV).is_ok() {
            return; // operator override present; not this test's case
        }
        assert_eq!(StatePolicy::live(), StatePolicy::default());
    }
}

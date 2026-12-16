//! Portfolio Context — user facts input layer (RV1 post-merge, P0).
//!
//! Pure config model for the user's real-world holdings
//! (`config/portfolio.toml`). NOT consumed by any engine, signal, or
//! decision path. Parse + validate only; no computation, no I/O.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AssetType {
    EtfLink,
    IndexFund,
    Active,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "UPPERCASE")]
pub enum MappingQuality {
    Exact,
    Proxy,
    Unmapped,
}

/// Which rule set governs a holding's add/exit actions.
///
/// The two roles are **not** two scoring systems. `final_score` and the
/// `StrategyState` machine stay single-source (ADR-105/106); the role only
/// selects which *execution* rules apply in the L4 scenario matrix:
///
/// - `CoreValue`: broad/quality holdings bought on the left. Tranche pacing
///   applies. **No price stop-loss** — the user's documented failure mode is
///   "dares not add on the way down", and a hard stop would turn that into
///   "cuts on the way down". The only exit is the staged take-profit ladder
///   or the symbol's own signal.
/// - `SectorTrend`: sector/theme holdings. Left-side averaging-in is
///   forbidden outright; exits are trailing-stop / break-down driven.
///
/// Absent (`None`) means the position is not yet classified. Unclassified
/// positions keep the pre-role behaviour (the single class-only matrix), so
/// adding this field never changes an existing report.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PositionRole {
    CoreValue,
    SectorTrend,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Position {
    pub fund_code: String,
    pub fund_name: String,
    pub asset_type: AssetType,
    #[serde(default)]
    pub underlying_symbol: String, // empty = none
    #[serde(default)]
    pub proxy_symbol: String, // empty = none
    pub mapping_quality: MappingQuality,
    pub cost_basis: f64,
    #[serde(default)]
    pub monitor_only: bool,
    #[serde(default)]
    pub enabled: bool,
    /// Share of the portfolio in percent (0–100). `None` = not synced yet.
    #[serde(default)]
    pub weight: Option<f64>,
    /// Last purchase date, used for the 7-day redemption-fee lock.
    #[serde(default)]
    pub purchase_date: Option<NaiveDate>,
    /// Role selector for the L4 execution rule set. `None` = not classified,
    /// which keeps the pre-role behaviour.
    #[serde(default)]
    pub role: Option<PositionRole>,
    /// Planned tranche count for this holding's build-up (e.g. 4).
    #[serde(default)]
    pub tranches_planned: Option<u32>,
    /// Tranches already deployed.
    #[serde(default)]
    pub tranches_used: Option<u32>,
    /// `true` ONLY when `purchase_date` is a real, user-confirmed date.
    ///
    /// This gates the holding-period drawdown (which genuinely needs a start
    /// date). It does **not** gate the step lock any more — see
    /// `last_add_at_least_days` and `pnl_anchor_pct` below.
    #[serde(default)]
    pub baseline_verified: bool,
    /// Lower bound, in calendar days, on how long ago the last add happened,
    /// as asserted by the user ("the book was built at least 3 months ago"
    /// -> 90).
    ///
    /// A lower bound is logically sufficient for the interval leg: if the true
    /// gap is at least this and this already exceeds `STEP_LOCK_DAYS`, the
    /// interval is satisfied without knowing the exact date. Exact dates were
    /// never needed for this leg; requiring them was a design error.
    #[serde(default)]
    pub last_add_at_least_days: Option<i64>,
    /// P&L anchor for the step lock, captured once on `pnl_anchor_date`.
    ///
    /// The next tranche unlocks only when a later reading of
    /// `holding_pnl_pct` falls to `pnl_anchor_pct - DROP_STEP_PCT`. Anchoring
    /// forward (set it today, compare tomorrow) removes the need to back-fill
    /// a historical purchase price, which would have been a fabrication.
    #[serde(default)]
    pub pnl_anchor_pct: Option<f64>,
    /// Date `pnl_anchor_pct` was captured.
    #[serde(default)]
    pub pnl_anchor_date: Option<NaiveDate>,
    /// Holding return in percent as read from the fund app (negative = loss).
    ///
    /// This is the fund's own number — weighted-average cost, net of fees, and
    /// for QDII net of FX. It is stored as-is rather than back-derived from a
    /// mapped index price, because `mapped_price / (1 + r)` would silently
    /// compound tracking error, cash drag and FX onto every threshold.
    #[serde(default)]
    pub holding_pnl_pct: Option<f64>,
    /// Date `holding_pnl_pct` was read from the app. Any trigger computed from
    /// it is only as fresh as this date, and the report must say so.
    #[serde(default)]
    pub pnl_as_of_date: Option<NaiveDate>,
    /// Explicit theme override; when absent the theme is inferred from mapping.
    #[serde(default)]
    pub theme: Option<String>,
}

impl Position {
    /// Theme used for concentration checks.
    ///
    /// Inferred from the mapping (underlying first, then proxy) so it does not
    /// depend on how the fund happens to be named.
    pub fn resolved_theme(&self) -> &str {
        if let Some(theme) = self.theme.as_deref() {
            return theme;
        }
        match self.underlying_symbol.as_str() {
            "000300" | "000510" => "A_BROAD",
            "399006" | "000698" | "000688" => "A_GROWTH",
            "512000" => "BROKER",
            "HSTECH" => "HK_TECH",
            "513120" => "HK_MED",
            "513050" => "HK_INTERNET",
            "000922" => "DIVIDEND",
            _ => match self.proxy_symbol.as_str() {
                "000300" | "000510" => "A_BROAD",
                "399006" | "000698" | "000688" => "A_GROWTH",
                "512000" => "BROKER",
                "HSTECH" => "HK_TECH",
                "513120" => "HK_MED",
                "513050" => "HK_INTERNET",
                "000922" => "DIVIDEND",
                _ => "OTHER",
            },
        }
    }

    pub fn is_hk(&self) -> bool {
        self.resolved_theme().starts_with("HK_")
    }

    /// Remaining tranche budget. `None` when the plan is not configured.
    pub fn remaining_tranches(&self) -> Option<u32> {
        match (self.tranches_planned, self.tranches_used) {
            (Some(planned), Some(used)) => Some(planned.saturating_sub(used)),
            (Some(planned), None) => Some(planned),
            _ => None,
        }
    }
}

/// Account-level snapshot: total assets and the cash sleeve.
///
/// Without this, the weights in `[[positions]]` are normalised over equity only,
/// which reads as "100% deployed" and hides the cash buffer. The 2026-12-10
/// holdings screenshot showed total ¥117,035.61 with ¥40,172.99 parked in the
/// money-market fund — so the earlier "no bullets left" conclusion was an
/// artifact of a missing cash row, not a fact about the book.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AccountSnapshot {
    /// Total account value in CNY (equity market value + cash).
    pub total_assets: f64,
    /// Cash / money-market sleeve in CNY.
    pub cash: f64,
    /// Date the snapshot was read from the app.
    pub as_of: NaiveDate,
}

impl AccountSnapshot {
    /// Equity market value in CNY.
    pub fn equity(&self) -> f64 {
        (self.total_assets - self.cash).max(0.0)
    }

    /// Cash as a share of total assets, in percent.
    pub fn cash_pct(&self) -> f64 {
        if self.total_assets <= 0.0 {
            0.0
        } else {
            self.cash / self.total_assets * 100.0
        }
    }

    /// Equity as a share of total assets, in percent.
    pub fn equity_pct(&self) -> f64 {
        100.0 - self.cash_pct()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PortfolioConfig {
    /// Account totals. Absent means weights are whatever the file says and no
    /// cash sleeve is known — callers must then avoid claiming "fully deployed".
    #[serde(default)]
    pub account: Option<AccountSnapshot>,
    #[serde(default)]
    pub positions: Vec<Position>,
}

impl PortfolioConfig {
    /// Cost-weighted return of the equity book, in percent.
    ///
    /// Per position only market value and return are known, so cost is implied
    /// as `mv / (1 + r)`; weighting that way reproduces `total_pnl / total_cost`
    /// exactly. Checked against the 2026-12-10 screenshot: -25,461.12 /
    /// 102,323.74 = -24.88%, and this formula returns -24.8829%.
    ///
    /// `weight` is a total-asset share, so it is proportional to market value
    /// and can stand in for `mv` without rescaling.
    pub fn equity_return_pct(&self) -> Option<f64> {
        let rows: Vec<(f64, f64)> = self
            .positions
            .iter()
            .filter(|p| p.enabled)
            .filter_map(|p| Some((p.weight?, p.holding_pnl_pct? / 100.0)))
            .collect();
        let cost: f64 = rows.iter().map(|(w, r)| w / (1.0 + r)).sum();
        if cost <= 0.0 {
            return None;
        }
        let pnl: f64 = rows.iter().map(|(w, r)| w * r / (1.0 + r)).sum();
        Some(pnl / cost * 100.0)
    }

    /// Validate user-fact consistency rules. Returns Err with a
    /// descriptive message on the first violation.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen_enabled: Vec<&str> = Vec::new();
        for pos in &self.positions {
            if let Some(weight) = pos.weight {
                if !(0.0..=100.0).contains(&weight) {
                    return Err(format!(
                        "position {}: weight must be within 0..=100 (got {})",
                        pos.fund_code, weight
                    ));
                }
            }
            if pos.cost_basis <= 0.0 {
                return Err(format!(
                    "position {}: cost_basis must be > 0.0 (got {})",
                    pos.fund_code, pos.cost_basis
                ));
            }
            if let (Some(planned), Some(used)) = (pos.tranches_planned, pos.tranches_used) {
                if planned == 0 {
                    return Err(format!(
                        "position {}: tranches_planned must be > 0 (got {})",
                        pos.fund_code, planned
                    ));
                }
                if used > planned {
                    return Err(format!(
                        "position {}: tranches_used {} exceeds tranches_planned {}",
                        pos.fund_code, used, planned
                    ));
                }
            }
            // A forward anchor is only meaningful with the date it was taken.
            // Without it, a stale anchor silently keeps the lock open forever
            // after a tranche is actually bought: the user must be able to see
            // *when* the anchor was set in order to reset it.
            if pos.pnl_anchor_pct.is_some() && pos.pnl_anchor_date.is_none() {
                return Err(format!(
                    "position {}: pnl_anchor_pct requires pnl_anchor_date \
                     (an undated anchor can never be audited or reset)",
                    pos.fund_code
                ));
            }
            // The current reading must not predate the anchor it is compared
            // against: that would mean judging today's price with a future
            // baseline.
            if let (Some(anchor_date), Some(as_of)) = (pos.pnl_anchor_date, pos.pnl_as_of_date) {
                if anchor_date > as_of {
                    return Err(format!(
                        "position {}: pnl_anchor_date {} is newer than pnl_as_of_date {}",
                        pos.fund_code, anchor_date, as_of
                    ));
                }
            }
            match pos.mapping_quality {
                MappingQuality::Exact => {
                    if pos.underlying_symbol.is_empty() {
                        return Err(format!(
                            "position {}: EXACT mapping requires non-empty underlying_symbol",
                            pos.fund_code
                        ));
                    }
                    if !pos.proxy_symbol.is_empty() {
                        return Err(format!(
                            "position {}: EXACT mapping requires empty proxy_symbol (got '{}')",
                            pos.fund_code, pos.proxy_symbol
                        ));
                    }
                }
                MappingQuality::Proxy => {
                    if pos.proxy_symbol.is_empty() {
                        return Err(format!(
                            "position {}: PROXY mapping requires non-empty proxy_symbol",
                            pos.fund_code
                        ));
                    }
                    if !pos.underlying_symbol.is_empty() {
                        return Err(format!(
                            "position {}: PROXY mapping requires empty underlying_symbol (got '{}')",
                            pos.fund_code, pos.underlying_symbol
                        ));
                    }
                }
                MappingQuality::Unmapped => {
                    if !pos.underlying_symbol.is_empty() {
                        return Err(format!(
                            "position {}: UNMAPPED mapping requires empty underlying_symbol (got '{}')",
                            pos.fund_code, pos.underlying_symbol
                        ));
                    }
                }
            }
            if pos.enabled {
                if seen_enabled.contains(&pos.fund_code.as_str()) {
                    return Err(format!(
                        "duplicate fund_code '{}' across enabled positions",
                        pos.fund_code
                    ));
                }
                seen_enabled.push(pos.fund_code.as_str());
            }
        }

        // Weights must agree with the account totals. This is the check that
        // would have caught the 2026-12-10 error: 19 equity holdings normalised
        // to 100% while 34% of the account sat in cash. A mismatch here means
        // the weight base is wrong, and every downstream exposure figure with
        // it.
        if let Some(account) = &self.account {
            if account.total_assets <= 0.0 {
                return Err(format!(
                    "account.total_assets must be > 0 (got {})",
                    account.total_assets
                ));
            }
            if account.cash < 0.0 || account.cash > account.total_assets {
                return Err(format!(
                    "account.cash must be within 0..=total_assets (got {} of {})",
                    account.cash, account.total_assets
                ));
            }
            let equity_weight: f64 = self
                .positions
                .iter()
                .filter(|p| p.enabled)
                .filter_map(|p| p.weight)
                .sum();
            let expected = account.equity_pct();
            if (equity_weight - expected).abs() > 0.5 {
                return Err(format!(
                    "enabled weights sum to {equity_weight:.2}% but account implies equity {expected:.2}% (total {:.2}, cash {:.2}); weights must be total-asset shares, not equity-normalised",
                    account.total_assets, account.cash
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(
        fund_code: &str,
        mapping_quality: MappingQuality,
        underlying_symbol: &str,
        proxy_symbol: &str,
        cost_basis: f64,
    ) -> Position {
        Position {
            fund_code: fund_code.to_string(),
            fund_name: format!("fund-{fund_code}"),
            asset_type: AssetType::EtfLink,
            underlying_symbol: underlying_symbol.to_string(),
            proxy_symbol: proxy_symbol.to_string(),
            mapping_quality,
            cost_basis,
            monitor_only: false,
            enabled: true,
            weight: None,
            purchase_date: None,
            role: None,
            tranches_planned: None,
            tranches_used: None,
            baseline_verified: false,
            last_add_at_least_days: None,
            pnl_anchor_pct: None,
            pnl_anchor_date: None,
            holding_pnl_pct: None,
            pnl_as_of_date: None,
            theme: None,
        }
    }

    #[test]
    fn real_portfolio_toml_parses_and_validates() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("config")
            .join("portfolio.toml");
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let config: PortfolioConfig =
            toml::from_str(&raw).unwrap_or_else(|e| panic!("failed to parse portfolio.toml: {e}"));
        // 18 configured funds + 招商中证白酒 016175 (added 2026-12-08 from
        // the real holdings screenshot, weight 0.08).
        assert_eq!(config.positions.len(), 19, "expected 19 positions");
        // Weights are TOTAL-ASSET shares, not equity-normalised. The account
        // carries ¥40,172.99 of cash (34.33%), so equity is 65.67%. The earlier
        // file summed to 100% only because the cash row was missing — that
        // artifact is what produced the wrong "fully deployed, no bullets"
        // conclusion on 2026-12-10.
        let total: f64 = config
            .positions
            .iter()
            .filter_map(|p| p.weight)
            .sum();
        assert!(
            (total - 65.67).abs() < 0.05,
            "equity weights should sum to ~65.67% of total assets, got {total}"
        );
        let account = config.account.as_ref().expect("account block required");
        assert!((account.cash_pct() - 34.33).abs() < 0.05, "cash_pct {}", account.cash_pct());
        config
            .validate()
            .unwrap_or_else(|e| panic!("portfolio.toml failed validation: {e}"));
    }

    /// The `2026-11-01` dates in `portfolio.toml` are placeholders, so no
    /// position may claim a verified baseline. This assertion is the tripwire:
    /// when real dates are back-filled, the date and `baseline_verified` must
    /// move together, otherwise the step lock silently computes percentages
    /// from a made-up reference price.
    #[test]
    fn real_portfolio_claims_no_verified_baseline_yet() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("config")
            .join("portfolio.toml");
        let raw = std::fs::read_to_string(&path).unwrap();
        let config: PortfolioConfig = toml::from_str(&raw).unwrap();
        let claimed: Vec<&str> = config
            .positions
            .iter()
            .filter(|p| p.baseline_verified)
            .map(|p| p.fund_code.as_str())
            .collect();
        assert!(
            claimed.is_empty(),
            "purchase_date is still the 2026-11-01 placeholder; these must not claim baseline_verified: {claimed:?}"
        );
    }

    #[test]
    fn exact_with_missing_underlying_symbol_fails() {
        let config = PortfolioConfig {
            account: None,
            positions: vec![position("F1", MappingQuality::Exact, "", "", 1.0)],
        };
        let err = config.validate().unwrap_err();
        assert!(err.contains("EXACT"), "unexpected error: {err}");
    }

    #[test]
    fn proxy_with_non_empty_underlying_symbol_fails() {
        let config = PortfolioConfig {
            account: None,
            positions: vec![position("F1", MappingQuality::Proxy, "000300", "513050", 1.0)],
        };
        let err = config.validate().unwrap_err();
        assert!(err.contains("PROXY"), "unexpected error: {err}");
    }

    #[test]
    fn proxy_with_empty_proxy_symbol_fails() {
        let config = PortfolioConfig {
            account: None,
            positions: vec![position("F1", MappingQuality::Proxy, "", "", 1.0)],
        };
        let err = config.validate().unwrap_err();
        assert!(err.contains("PROXY"), "unexpected error: {err}");
    }

    #[test]
    fn unmapped_with_non_empty_underlying_symbol_fails() {
        let config = PortfolioConfig {
            account: None,
            positions: vec![position("F1", MappingQuality::Unmapped, "000300", "", 1.0)],
        };
        let err = config.validate().unwrap_err();
        assert!(err.contains("UNMAPPED"), "unexpected error: {err}");
    }

    #[test]
    fn duplicate_fund_code_fails() {
        let config = PortfolioConfig {
            account: None,
            positions: vec![
                position("F1", MappingQuality::Exact, "000300", "", 1.0),
                position("F1", MappingQuality::Exact, "000300", "", 2.0),
            ],
        };
        let err = config.validate().unwrap_err();
        assert!(err.contains("duplicate"), "unexpected error: {err}");
    }

    #[test]
    fn duplicate_fund_code_allowed_when_one_disabled() {
        let mut disabled = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        disabled.enabled = false;
        let config = PortfolioConfig {
            account: None,
            positions: vec![
                disabled,
                position("F1", MappingQuality::Exact, "000300", "", 2.0),
            ],
        };
        config.validate().expect("should validate: only enabled positions count for uniqueness");
    }

    #[test]
    fn non_positive_cost_basis_fails() {
        for bad in [0.0_f64, -1.5] {
            let config = PortfolioConfig {
                account: None,
                positions: vec![position("F1", MappingQuality::Exact, "000300", "", bad)],
            };
            let err = config.validate().unwrap_err();
            assert!(err.contains("cost_basis"), "unexpected error: {err}");
        }
    }

    #[test]
    fn tranches_used_may_not_exceed_planned() {
        let mut pos = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        pos.tranches_planned = Some(4);
        pos.tranches_used = Some(5);
        let config = PortfolioConfig { account: None, positions: vec![pos] };
        let err = config.validate().unwrap_err();
        assert!(err.contains("tranches_used"), "unexpected error: {err}");
    }

    #[test]
    fn an_anchor_without_a_date_is_rejected() {
        // An undated anchor cannot be audited, and after a real tranche is
        // bought it cannot be reset without guessing whether it is still the
        // one in effect. This is the exact mechanism that would leave the lock
        // permanently open.
        let mut pos = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        pos.pnl_anchor_pct = Some(-12.9);
        let config = PortfolioConfig { account: None, positions: vec![pos] };
        let err = config.validate().unwrap_err();
        assert!(err.contains("pnl_anchor_date"), "unexpected error: {err}");
    }

    #[test]
    fn an_anchor_newer_than_the_reading_is_rejected() {
        use chrono::NaiveDate;
        let mut pos = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        pos.pnl_anchor_pct = Some(-12.9);
        pos.pnl_anchor_date = Some(NaiveDate::from_ymd_opt(2026, 12, 10).unwrap());
        pos.pnl_as_of_date = Some(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap());
        let config = PortfolioConfig { account: None, positions: vec![pos] };
        let err = config.validate().unwrap_err();
        assert!(err.contains("newer than"), "unexpected error: {err}");
    }

    #[test]
    fn zero_planned_tranches_fails() {
        let mut pos = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        pos.tranches_planned = Some(0);
        pos.tranches_used = Some(0);
        let config = PortfolioConfig { account: None, positions: vec![pos] };
        let err = config.validate().unwrap_err();
        assert!(err.contains("tranches_planned"), "unexpected error: {err}");
    }

    #[test]
    fn remaining_tranches_defaults_to_planned_when_used_absent() {
        let mut pos = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        pos.tranches_planned = Some(4);
        assert_eq!(pos.remaining_tranches(), Some(4));
        pos.tranches_used = Some(3);
        assert_eq!(pos.remaining_tranches(), Some(1));
        pos.tranches_used = Some(9);
        assert_eq!(pos.remaining_tranches(), Some(0), "saturates, never negative");
    }

    #[test]
    fn unconfigured_plan_reports_no_remaining_budget() {
        let pos = position("F1", MappingQuality::Exact, "000300", "", 1.0);
        assert_eq!(pos.remaining_tranches(), None);
    }

    /// The role split is a deliberate decision (2026-12-10). 创业板 004744 was
    /// placed in `sector_trend` despite being a broad index: its component
    /// concentration and drawdown depth match sector funds, and labelling it
    /// core would strip its trailing-stop protection. That leaves core_value at
    /// the three true broad/dividend holdings (~12% of the book), which is the
    /// real current shape. Locking it here so a future edit cannot silently
    /// re-label the book without a visible test failure.
    #[test]
    fn real_portfolio_role_split_is_locked() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("config")
            .join("portfolio.toml");
        let raw = std::fs::read_to_string(&path).unwrap();
        let config: PortfolioConfig = toml::from_str(&raw).unwrap();
        let enabled: Vec<&Position> = config.positions.iter().filter(|p| p.enabled).collect();

        let core: Vec<&&Position> = enabled
            .iter()
            .filter(|p| p.role == Some(PositionRole::CoreValue))
            .collect();
        let trend: Vec<&&Position> = enabled
            .iter()
            .filter(|p| p.role == Some(PositionRole::SectorTrend))
            .collect();
        assert_eq!(core.len(), 3, "core_value should be the 3 broad/dividend holdings");
        assert_eq!(trend.len(), 16, "everything else is sector_trend");

        let core_weight: f64 = core.iter().filter_map(|p| p.weight).sum();
        assert!(
            (core_weight - 7.96).abs() < 0.2,
            "core_value weight should stay ~7.96% of TOTAL assets (it was 12.19% on the old equity-normalised base), got {core_weight}"
        );
        let unclassified = enabled.iter().filter(|p| p.role.is_none()).count();
        assert_eq!(unclassified, 0, "every enabled holding must carry a role");
    }

    /// Cross-check against the screenshot's own arithmetic: total holding P&L
    /// -25,461.12 on cost 102,323.74 is -24.88%. If a weight or a
    /// `holding_pnl_pct` is mistyped, this number drifts immediately.
    #[test]
    fn real_portfolio_equity_return_matches_the_screenshot() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("config")
            .join("portfolio.toml");
        let raw = std::fs::read_to_string(&path).unwrap();
        let config: PortfolioConfig = toml::from_str(&raw).unwrap();
        let ret = config.equity_return_pct().expect("holding_pnl_pct required");
        assert!(
            (ret - (-24.88)).abs() < 0.1,
            "equity book should return ~-24.88% (cost-weighted), got {ret:.4}%"
        );
    }

    #[test]
    fn role_parses_from_snake_case_and_defaults_to_none() {
        let raw = r#"
[[positions]]
fund_code = "A"
fund_name = "a"
asset_type = "ETF_LINK"
underlying_symbol = "000300"
mapping_quality = "EXACT"
cost_basis = 1.0
role = "core_value"

[[positions]]
fund_code = "B"
fund_name = "b"
asset_type = "ETF_LINK"
underlying_symbol = "399006"
mapping_quality = "EXACT"
cost_basis = 1.0
role = "sector_trend"

[[positions]]
fund_code = "C"
fund_name = "c"
asset_type = "ETF_LINK"
underlying_symbol = "000510"
mapping_quality = "EXACT"
cost_basis = 1.0
"#;
        let config: PortfolioConfig = toml::from_str(raw).unwrap();
        assert_eq!(config.positions[0].role, Some(PositionRole::CoreValue));
        assert_eq!(config.positions[1].role, Some(PositionRole::SectorTrend));
        assert_eq!(config.positions[2].role, None, "omitted role stays unclassified");
    }
}

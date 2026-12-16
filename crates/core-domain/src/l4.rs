//! L4 focus-symbol scenario matrix (deterministic, no LLM).
//!
//! Answers "what should I do today" for the three position classes
//! (empty / light / heavy) without requiring an exact position sync. See
//! `docs/l4-scenario-matrix-design.md`.
//!
//! Boundaries: no new scoring indicator, does not touch `final_score`, no LLM
//! decision (ADR-105 / ADR-106).

use crate::{PositionRole, SignalLabel, StrategyState};

/// Position class. `Unknown` = held but weight not synced; still emits all
/// three scenarios so the checklist works without bookkeeping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionClass {
    Empty,
    Light,
    Heavy,
    Unknown,
}

impl PositionClass {
    pub fn from_weight(weight: Option<f64>) -> Self {
        match weight {
            None => Self::Unknown,
            Some(w) if w <= 0.0 => Self::Empty,
            Some(w) if w < 10.0 => Self::Light,
            Some(_) => Self::Heavy,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Empty => "空仓",
            Self::Light => "轻仓",
            Self::Heavy => "重仓",
            Self::Unknown => "仓位未知",
        }
    }
}

pub struct ScenarioInput<'a> {
    pub symbol: &'a str,
    pub name: &'a str,
    pub score: f64,
    pub label: SignalLabel,
    pub state: Option<&'a StrategyState>,
    pub class: PositionClass,
    /// Unrealised P&L in percent, when a price is available.
    pub pnl_pct: Option<f64>,
    /// Remaining entry slots under the current T2 state; `None` = unconstrained.
    pub slots_left: Option<usize>,

    // --- role / pacing layer -------------------------------------------
    // Every field below defaults to "absent" in callers that predate the
    // role split. When `role` is `None` the whole layer is inert and
    // `build_scenario` reproduces the pre-role output byte for byte.
    /// Which exit/add rule set governs this holding.
    pub role: Option<PositionRole>,
    /// Remaining tranche budget (`planned - used`), `None` = no plan configured.
    pub tranches_left: Option<u32>,
    /// Calendar days since the last add; `None` = unknown.
    pub last_add_days: Option<i64>,
    /// Declared lower bound on `last_add_days` (e.g. 90 for "built at least
    /// 3 months ago"). Sufficient for the interval leg; ignored when an exact
    /// `last_add_days` is present.
    pub last_add_at_least_days: Option<i64>,
    /// P&L anchor for the drop-step leg; `None` = not yet anchored.
    pub pnl_anchor_pct: Option<f64>,
    /// Whether `last_add_days` and `pnl_pct` rest on a real, verified date and
    /// a same-unit reference price. When false, every derived trigger degrades
    /// to a conditional reminder instead of firing on a fabricated baseline.
    pub baseline_verified: bool,
    /// Drawdown from the holding-period peak, in percent (positive number).
    pub drawdown_pct: Option<f64>,
}

/// Minimum calendar days between two adds for the same holding.
///
/// Deliberately expressed in calendar days, not trading days: the config only
/// carries a date, and a calendar rule is the stricter of the two across
/// holidays, which is the safe direction for a pacing lock.
pub const STEP_LOCK_DAYS: i64 = 10;

/// Minimum additional drop, in percent, before the next `core_value` tranche
/// unlocks. Measured against `pnl_anchor_pct`, which is captured forward, so
/// this needs no historical purchase price.
pub const DROP_STEP_PCT: f64 = 8.0;

/// Staged take-profit ladder: (gain threshold %, action). Evaluated top-down,
/// first crossed rung wins. The intent is "never guess the top" — bank a slice
/// each time a rung is crossed.
pub const TAKE_PROFIT_LADDER: &[(f64, &str)] = &[
    (40.0, "兑现 1/3 剩余"),
    (25.0, "兑现 1/3"),
    (15.0, "兑现 1/5"),
];

/// Trailing-stop giveback from the holding-period peak, in percent.
pub const TRAIL_GIVEBACK_PCT: f64 = 8.0;
/// Tightened giveback applied to `sector_trend` while the state is `DeRisk`.
///
/// This is a parameter change, never a sell order: the state machine may make
/// the exit line stricter, but it must not trade the position itself. See
/// `StatePolicy` — the state machine scores -3.04% lifetime alpha as a direct
/// trading signal (241 switches/yr), so its only legitimate levers are gating
/// new entries and adjusting parameters.
pub const TRAIL_GIVEBACK_PCT_DERISK: f64 = 6.0;

/// Deep-loss threshold for `sector_trend`.
///
/// Below this the only prescribed action is "do not add, trim into a bounce".
/// This is the rule the first pass was missing: every other exit in the matrix
/// needs a *gain* to fire, so a -42% position had no instruction at all except
/// "hold". On the 2026-12-10 book four HK tech/internet funds sat at -25% to
/// -42%, which is exactly this region.
pub const DEEP_LOSS_PCT: f64 = -25.0;
/// Bounce level at which the deep-loss trim is prescribed.
///
/// Deliberately above the loss threshold: the point is to sell into a rally
/// rather than wait for break-even, because break-even may never come.
pub const DEEP_LOSS_TRIM_BOUNCE_PCT: f64 = -20.0;

/// Pacing verdict for a left-side add.
#[derive(Debug, Clone, PartialEq)]
pub enum AddPacing {
    /// The lock is open; adding is allowed (still subject to state slots).
    Open,
    /// Blocked, with the human-readable reason.
    Locked(String),
    /// Cannot be judged because the baseline is unverified.
    Unjudgeable,
}

/// Evaluate the add pacing lock for a `core_value` holding.
///
/// The three legs are independent, and each needs a *different kind* of
/// evidence. Conflating them behind one `baseline_verified` flag was the
/// reason the lock stayed silent: the strictest requirement (an exact purchase
/// date) gated the cheapest verdict (an interval lower bound).
///
/// 1. Budget — a fact about the book, no series needed.
/// 2. Interval — a *lower bound* in days is sufficient. If the user says the
///    book was built at least 3 months ago, 90 >= 10 settles it.
/// 3. Drop step — needs an anchor, but the anchor may be set *forward* from
///    today's reading, so no historical price is required.
pub fn add_pacing(input: &ScenarioInput<'_>) -> AddPacing {
    if let Some(0) = input.tranches_left {
        return AddPacing::Locked("笔数已用尽（子弹为零）".to_string());
    }

    // Interval leg: accept either an exact gap or a declared lower bound.
    // A lower bound below the window proves nothing, so it reads as locked;
    // a lower bound above the window settles it outright.
    let interval_satisfied = match (input.last_add_days, input.last_add_at_least_days) {
        // An exact gap dominates when present.
        (Some(days), _) => Some(days >= STEP_LOCK_DAYS),
        (None, Some(at_least)) => {
            if at_least >= STEP_LOCK_DAYS {
                Some(true)
            } else {
                // "I added within the last N days" with N < window: locked.
                Some(false)
            }
        }
        (None, None) => None,
    };

    match interval_satisfied {
        Some(false) => {
            return AddPacing::Locked(format!(
                "距上次加仓不足 {} 天（未到间隔锁）",
                STEP_LOCK_DAYS
            ))
        }
        None => return AddPacing::Unjudgeable,
        Some(true) => {}
    }

    // Drop-step leg: anchored forward. `pnl_anchor_pct` is captured once; the
    // next tranche unlocks only when the current reading is at least
    // DROP_STEP_PCT below it. Without an anchor the honest verdict is "cannot
    // judge", never "unlocked".
    match (input.pnl_pct, input.pnl_anchor_pct) {
        (Some(now), Some(anchor)) => {
            let target = anchor - DROP_STEP_PCT;
            if now <= target {
                AddPacing::Open
            } else {
                AddPacing::Locked(format!(
                    "跌幅未达 {:.0}%：锚定 {:.1}%，需跌至 {:.1}%（现 {:.1}%）",
                    DROP_STEP_PCT, anchor, target, now
                ))
            }
        }
        _ => AddPacing::Unjudgeable,
    }
}

/// First crossed rung of the take-profit ladder for a gain in percent.
pub fn take_profit_rung(pnl_pct: f64) -> Option<&'static str> {
    TAKE_PROFIT_LADDER
        .iter()
        .find(|(threshold, _)| pnl_pct >= *threshold)
        .map(|(_, action)| *action)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScenarioRow {
    pub symbol: String,
    pub headline: String,
    pub empty: String,
    pub light: String,
    pub heavy: String,
    pub guard: Option<String>,
}

fn beat(label: &SignalLabel) -> u8 {
    match label {
        SignalLabel::StrongBuy | SignalLabel::Buy => 2,
        SignalLabel::Watch | SignalLabel::Hold => 1,
        SignalLabel::Reduce | SignalLabel::Sell => 0,
    }
}

pub fn build_scenario(input: &ScenarioInput<'_>) -> ScenarioRow {
    let beat_value = beat(&input.label);
    let (base_empty, base_light, base_heavy) = match beat_value {
        2 => (
            "可开仓：单日 ≤1/3 额度，分批",
            "可补至目标，单日 ≤1/3",
            "不加仓（已到位），偏离 >10pp 才微调",
        ),
        1 => ("观望，不新开", "持有不动（降档不强卖）", "持有，不加"),
        0 => {
            if matches!(input.label, SignalLabel::Sell) {
                ("回避", "满 7 天后减半", "满 7 天后分批减至目标")
            } else {
                ("回避", "持有观察；转 SELL 且满 7 天才减", "满 7 天后分批减至目标")
            }
        }
        _ => unreachable!(),
    };

    // Slots exhausted under the current state: no new entries at all.
    let (base_empty, base_light) = match input.slots_left {
        Some(0) if beat_value == 2 => ("观望（名额已满）", "持有，不加"),
        _ => (base_empty, base_light),
    };

    let mut empty = base_empty.to_string();
    let mut light = base_light.to_string();
    let heavy = base_heavy.to_string();

    // --- role layer -----------------------------------------------------
    // Inert unless `role` is set, so unclassified portfolios keep the exact
    // pre-role output. The role only rewrites the *execution* advice; it never
    // touches `final_score` or the state machine.
    if let Some(role) = input.role {
        match role {
            PositionRole::SectorTrend => {
                // A sector bet only gets money behind a confirmed trend. Averaging
                // down into a falling sector is what the user described as
                // "catching a falling knife" — forbidden outright, not warned.
                if beat_value == 2 {
                    let underwater = input.pnl_pct.map(|p| p < 0.0).unwrap_or(false);
                    if underwater {
                        empty = "禁止左侧接飞刀（趋势仓只买确认）".to_string();
                        light = "不补：趋势仓不摊薄".to_string();
                    } else {
                        empty = "可开仓：确认后一笔到位，不摊薄".to_string();
                        light = "可补至目标：单日 ≤1/2".to_string();
                    }
                }
            }
            PositionRole::CoreValue => {
                // The lock controls the add suggestion itself: when closed the
                // cell must read "locked", not "add". This is the whole point —
                // a suggestion the user can ignore is not a lock.
                if beat_value == 2 {
                    match add_pacing(input) {
                        AddPacing::Locked(reason) => {
                            empty = format!("锁未开：{}", reason);
                            light = format!("锁未开：{}", reason);
                        }
                        AddPacing::Unjudgeable => {
                            // Unknown must NOT mean permitted. A discipline
                            // system defaults to the closed gate: if the
                            // system cannot prove the drop step was met, the
                            // tranche stays shut and says what is missing.
                            empty = "锁未开（间隔/锚点未设定，默认禁止新开）".to_string();
                            light = "锁未开（间隔/锚点未设定，默认禁止补仓）".to_string();
                        }
                        AddPacing::Open => {}
                    }
                }
            }
        }
    }

    // P&L units: `cost_basis` is a fund NAV while mapped prices are index
    // points or ETF quotes, so they are NOT comparable. Only an explicit,
    // same-unit `pnl_pct` may trigger a real check; otherwise emit a
    // conditional reminder instead of pretending to know the P&L.
    let guard = if input.role.is_none() {
        match (input.pnl_pct, beat_value) {
            (Some(p), b) if p <= -15.0 && b <= 1 => {
                Some("浮亏 ≤ -15%：禁止左侧补仓摊薄".to_string())
            }
            (Some(p), 0) if p >= 25.0 => Some("浮盈 ≥ +25%：优先分批兑现".to_string()),
            (None, 0) => Some("若浮亏 ≤ -15% 禁补；若浮盈 ≥ +25% 优先兑现".to_string()),
            (None, 1) => Some("若浮亏 ≤ -15% 禁补".to_string()),
            _ => None,
        }
    } else {
        let mut parts: Vec<String> = Vec::new();

        // P&L-based triggers read the app's own holding return, so they are
        // valid whether or not the purchase date is verified. Only the *step
        // interval* and the *peak drawdown* need a real baseline.
        if let Some(p) = input.pnl_pct {
            if let Some(action) = take_profit_rung(p) {
                parts.push(format!("浮盈 {:.0}% 已跨档：{}", p, action));
            }
        }

        match input.role {
            Some(PositionRole::SectorTrend) => {
                let deep_loss = input.pnl_pct.map(|p| p <= DEEP_LOSS_PCT).unwrap_or(false);
                let derisk = matches!(input.state, Some(StrategyState::DeRisk));
                if deep_loss {
                    let p = input.pnl_pct.unwrap_or(0.0);
                    parts.push(format!(
                        "深套 {:.0}% ≤ {:.0}%：禁止摊薄；反弹至 {:.0}% 减 1/3（不等回本）",
                        p, DEEP_LOSS_PCT, DEEP_LOSS_TRIM_BOUNCE_PCT
                    ));
                    // No trailing-stop line here on purpose: there is no gain to
                    // protect, and printing "移动止盈线 6%" beside "禁止摊薄"
                    // reads as two contradictory instructions on one position.
                } else {
                    let giveback = if derisk {
                        TRAIL_GIVEBACK_PCT_DERISK
                    } else {
                        TRAIL_GIVEBACK_PCT
                    };
                    let profitable = input.pnl_pct.map(|p| p > 0.0).unwrap_or(false);
                    match input.drawdown_pct {
                        Some(dd) if profitable && dd >= giveback => parts.push(format!(
                            "自高点回撤 {:.1}% ≥ {:.0}%：触发移动止盈，减半{}",
                            dd,
                            giveback,
                            if derisk { "（DeRisk 已收紧）" } else { "" }
                        )),
                        Some(dd) => parts.push(format!(
                            "移动止盈线 {:.0}%（当前回撤 {:.1}%）{}",
                            giveback,
                            dd,
                            if derisk { " · DeRisk 已收紧" } else { "" }
                        )),
                        // A trailing stop protects *profit*, so on a loss it is
                        // not "waiting for data" — it is inapplicable. Saying
                        // "baseline unverified" beside a -42% holding implies a
                        // purchase date would unlock it; it would not.
                        None if !profitable => parts.push(format!(
                            "移动止盈 {:.0}%{}：浮亏中不启用（转盈后按自高点回撤计）",
                            giveback,
                            if derisk { " · DeRisk 已收紧" } else { "" }
                        )),
                        None if input.baseline_verified => parts.push(format!(
                            "移动止盈线 {:.0}%{}（待净值接入）",
                            giveback,
                            if derisk { " · DeRisk 已收紧" } else { "" }
                        )),
                        None => parts.push(format!(
                            "移动止盈线 {:.0}%{}：持仓期高点需真实买入日",
                            giveback,
                            if derisk { " · DeRisk 已收紧" } else { "" }
                        )),
                    }
                }
            }
            Some(PositionRole::CoreValue) => {
                match add_pacing(input) {
                    AddPacing::Locked(reason) => parts.push(format!("加仓锁：{}", reason)),
                    AddPacing::Open => {
                        // The lock being open is a one-shot permission, not a
                        // standing state. Without this instruction the old
                        // anchor stays in place and the same tranche reads as
                        // "unlocked" every day until the market moves.
                        parts.push(format!(
                            "加仓锁：开（间隔 ≥{} 天）；补 1 笔后须重置锚点为新收益率 + tranches_used+1 + 间隔归零",
                            STEP_LOCK_DAYS
                        ))
                    }
                    AddPacing::Unjudgeable => parts.push(
                        "加仓锁：间隔已可判，但跌幅锚点未设定（下次录入时锚定一次即生效）"
                            .to_string(),
                    ),
                }
                // A loss on a core holding is an *observation* trigger, not
                // an exit: it asks "is the thesis still intact", it does not
                // sell. The user's weakness is refusing to add on the way
                // down; a hard stop would convert that into cutting on the
                // way down, the opposite failure.
                if let Some(p) = input.pnl_pct {
                    if p <= -15.0 {
                        parts.push(format!(
                            "浮亏 {:.0}% ≤ -15%：触发逻辑复核（不自动减仓，查主题/经理是否漂移）",
                            p
                        ));
                    }
                }
                parts.push("核心仓无价格止损（跌不割，只按阶梯退）".to_string());
            }
            None => {}
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("；"))
        }
    };

    // State is shown once in the top section; repeating it on every row only
    // adds noise to the LLM context.
    let headline = format!(
        "{}（{}）— {:?} {:.1}",
        input.name, input.symbol, input.label, input.score
    );

    ScenarioRow {
        symbol: input.symbol.to_string(),
        headline,
        empty: empty.to_string(),
        light: light.to_string(),
        heavy: heavy.to_string(),
        guard,
    }
}

pub fn render_markdown(rows: &[ScenarioRow]) -> String {
    let mut out = String::new();
    for row in rows {
        out.push_str(&format!("{}\n", row.headline));
        out.push_str(&format!("  空仓：{}\n", row.empty));
        out.push_str(&format!("  轻仓：{}\n", row.light));
        out.push_str(&format!("  重仓：{}\n", row.heavy));
        if let Some(guard) = &row.guard {
            out.push_str(&format!("  护栏：{}\n", guard));
        }
    }
    out
}

/// Focus selection: (1) held names on Reduce/Sell, (2) Buy+ Top N, padded by
/// the best Watch names, (3) remaining held + monitor-only, capped.
pub struct FocusCandidate {
    pub symbol: String,
    pub label: SignalLabel,
    pub score: f64,
    pub held: bool,
    pub monitor_only: bool,
}

pub fn focus_symbols(candidates: &mut Vec<FocusCandidate>, limit: usize) -> Vec<String> {
    candidates.sort_by(|a, b| {
        let rank = |c: &FocusCandidate| {
            if c.held && matches!(c.label, SignalLabel::Reduce | SignalLabel::Sell) {
                0
            } else if beat(&c.label) == 2 {
                1
            } else if matches!(c.label, SignalLabel::Watch) {
                2
            } else if c.held || c.monitor_only {
                3
            } else {
                4
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.symbol.cmp(&b.symbol))
    });

    let mut out: Vec<String> = Vec::new();
    for candidate in candidates.iter() {
        if out.len() >= limit {
            break;
        }
        // Stage 2 caps Buy+ at Top 3 unless the candidate is held or monitored.
        if beat(&candidate.label) == 2 {
            let buys = out
                .iter()
                .filter(|symbol| {
                    candidates
                        .iter()
                        .any(|c| &c.symbol == *symbol && beat(&c.label) == 2 && !c.held)
                })
                .count();
            if buys >= 3 && !candidate.held && !candidate.monitor_only {
                continue;
            }
        }
        if !out.contains(&candidate.symbol) {
            out.push(candidate.symbol.clone());
        }
    }
    out
}

pub struct WeightedHolding {
    pub code: String,
    pub weight: f64,
    pub theme: String,
    pub hk: bool,
    pub days_held: Option<i64>,
}

/// Hard checks: single 20%, theme 30%, HK aggregate 40% (info line), 7-day fee.
pub fn check_constraints(
    holdings: &[WeightedHolding],
    single_cap: f64,
    theme_cap: f64,
    hk_cap: f64,
    fee_days: i64,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut theme_totals: std::collections::BTreeMap<&str, f64> = Default::default();
    let mut hk_total = 0.0;
    for h in holdings {
        if h.weight > single_cap + 1e-9 {
            out.push(format!("单只超限：{} {:.1}% > {:.0}%", h.code, h.weight, single_cap));
        }
        *theme_totals.entry(h.theme.as_str()).or_insert(0.0) += h.weight;
        if h.hk {
            hk_total += h.weight;
        }
        if let Some(days) = h.days_held {
            if days < fee_days {
                out.push(format!("费率锁：{} 持有 {} 天 < {} 天", h.code, days, fee_days));
            }
        }
    }
    for (theme, total) in theme_totals {
        if total > theme_cap + 1e-9 {
            out.push(format!("主题超限：{} {:.1}% > {:.0}%", theme, total, theme_cap));
        }
    }
    if hk_total > hk_cap + 1e-9 {
        out.push(format!(
            "港股总暴露提示：{:.1}% > {:.0}%（合并 HK_TECH + HK_MED 等）",
            hk_total, hk_cap
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(label: SignalLabel, class: PositionClass) -> ScenarioInput<'a> {
        ScenarioInput {
            symbol: "000698",
            name: "科创100",
            score: 25.6,
            label,
            state: None,
            class,
            pnl_pct: None,
            slots_left: None,
            role: None,
            tranches_left: None,
            last_add_days: None,
            last_add_at_least_days: None,
            pnl_anchor_pct: None,
            baseline_verified: false,
            drawdown_pct: None,
        }
    }

    fn core<'a>(label: SignalLabel) -> ScenarioInput<'a> {
        ScenarioInput {
            role: Some(PositionRole::CoreValue),
            baseline_verified: true,
            tranches_left: Some(3),
            last_add_days: Some(30),
            // Anchored at -5%; the current reading has to reach -13% to unlock.
            pnl_anchor_pct: Some(-5.0),
            pnl_pct: Some(-5.0),
            ..input(label, PositionClass::Light)
        }
    }

    fn trend<'a>(label: SignalLabel) -> ScenarioInput<'a> {
        ScenarioInput {
            role: Some(PositionRole::SectorTrend),
            baseline_verified: true,
            ..input(label, PositionClass::Light)
        }
    }

    #[test]
    fn classify_by_weight() {
        assert_eq!(PositionClass::from_weight(None), PositionClass::Unknown);
        assert_eq!(PositionClass::from_weight(Some(0.0)), PositionClass::Empty);
        assert_eq!(PositionClass::from_weight(Some(9.9)), PositionClass::Light);
        assert_eq!(PositionClass::from_weight(Some(10.0)), PositionClass::Heavy);
    }

    #[test]
    fn buy_row_covers_three_classes() {
        let row = build_scenario(&input(SignalLabel::Buy, PositionClass::Empty));
        assert!(row.empty.contains("可开仓"));
        assert!(row.light.contains("可补"));
        assert!(row.heavy.contains("不加仓"));
    }

    #[test]
    fn neutral_row_covers_three_classes() {
        let row = build_scenario(&input(SignalLabel::Watch, PositionClass::Light));
        assert_eq!(row.empty, "观望，不新开");
        assert!(row.light.contains("持有不动"));
        assert_eq!(row.heavy, "持有，不加");
    }

    #[test]
    fn reduce_and_sell_rows_differ() {
        let reduce = build_scenario(&input(SignalLabel::Reduce, PositionClass::Light));
        let sell = build_scenario(&input(SignalLabel::Sell, PositionClass::Light));
        assert!(reduce.light.contains("持有观察"));
        assert!(sell.light.contains("满 7 天后减半"));
        assert_eq!(reduce.empty, sell.empty);
    }

    #[test]
    fn exhausted_slots_block_new_entries() {
        let mut i = input(SignalLabel::StrongBuy, PositionClass::Empty);
        i.slots_left = Some(0);
        let row = build_scenario(&i);
        assert!(row.empty.contains("名额已满"));
        assert!(row.light.contains("持有"));
    }

    #[test]
    fn guard_blocks_left_side_averaging_down() {
        let mut i = input(SignalLabel::Watch, PositionClass::Heavy);
        i.pnl_pct = Some(-16.0);
        assert!(build_scenario(&i).guard.unwrap().contains("禁止左侧补仓"));
    }

    #[test]
    fn guard_flags_profit_taking_on_weak_signal() {
        let mut i = input(SignalLabel::Reduce, PositionClass::Heavy);
        i.pnl_pct = Some(30.0);
        assert!(build_scenario(&i).guard.unwrap().contains("优先分批兑现"));
    }

    #[test]
    fn focus_prioritises_held_reduce_then_buys_then_watch() {
        let mut candidates = vec![
            FocusCandidate { symbol: "W1".into(), label: SignalLabel::Watch, score: 55.0, held: false, monitor_only: false },
            FocusCandidate { symbol: "B1".into(), label: SignalLabel::Buy, score: 70.0, held: false, monitor_only: false },
            FocusCandidate { symbol: "R1".into(), label: SignalLabel::Reduce, score: 30.0, held: true, monitor_only: false },
            FocusCandidate { symbol: "B2".into(), label: SignalLabel::StrongBuy, score: 85.0, held: false, monitor_only: false },
        ];
        let picked = focus_symbols(&mut candidates, 10);
        assert_eq!(picked[0], "R1");
        assert_eq!(picked[1], "B2");
        assert_eq!(picked[2], "B1");
    }

    #[test]
    fn focus_caps_buys_at_three() {
        let mut candidates: Vec<FocusCandidate> = (0..6)
            .map(|i| FocusCandidate {
                symbol: format!("B{i}"),
                label: SignalLabel::Buy,
                score: 90.0 - i as f64,
                held: false,
                monitor_only: false,
            })
            .collect();
        let picked = focus_symbols(&mut candidates, 10);
        assert_eq!(picked.len(), 3, "unheld Buy+ capped at three: {picked:?}");
    }

    #[test]
    fn focus_respects_limit() {
        let mut candidates: Vec<FocusCandidate> = (0..20)
            .map(|i| FocusCandidate {
                symbol: format!("S{i}"),
                label: SignalLabel::Hold,
                score: 40.0,
                held: true,
                monitor_only: false,
            })
            .collect();
        assert_eq!(focus_symbols(&mut candidates, 10).len(), 10);
    }

    #[test]
    fn constraints_flag_single_theme_hk_and_fee_lock() {
        let holdings = vec![
            WeightedHolding { code: "HK1".into(), weight: 22.0, theme: "HK_TECH".into(), hk: true, days_held: Some(3) },
            WeightedHolding { code: "HK2".into(), weight: 12.0, theme: "HK_TECH".into(), hk: true, days_held: Some(40) },
            WeightedHolding { code: "HK3".into(), weight: 9.0, theme: "HK_MED".into(), hk: true, days_held: Some(60) },
        ];
        let out = check_constraints(&holdings, 20.0, 30.0, 40.0, 7);
        assert!(out.iter().any(|m| m.contains("单只超限：HK1")));
        assert!(out.iter().any(|m| m.contains("主题超限：HK_TECH")));
        assert!(out.iter().any(|m| m.contains("港股总暴露提示")));
        assert!(out.iter().any(|m| m.contains("费率锁：HK1")));
    }

    #[test]
    fn guard_is_conditional_when_pnl_unknown() {
        let row = build_scenario(&input(SignalLabel::Reduce, PositionClass::Heavy));
        let guard = row.guard.expect("reduce without pnl must carry a conditional reminder");
        assert!(guard.contains("若浮亏"));
        assert!(guard.contains("若浮盈"));

        let buy = build_scenario(&input(SignalLabel::Buy, PositionClass::Empty));
        assert!(buy.guard.is_none());
    }

    #[test]
    fn headline_does_not_repeat_state() {
        let row = build_scenario(&input(SignalLabel::Reduce, PositionClass::Light));
        assert!(!row.headline.contains("DE_RISK"), "state belongs to the header: {}", row.headline);
    }

    #[test]
    fn markdown_renders_four_lines_per_symbol() {
        let row = build_scenario(&input(SignalLabel::Buy, PositionClass::Heavy));
        let text = render_markdown(&[row]);
        assert_eq!(text.lines().count(), 4);
        assert!(text.contains("空仓：") && text.contains("重仓："));
    }

    // --- role layer ----------------------------------------------------

    #[test]
    fn unclassified_role_reproduces_pre_role_output() {
        let legacy = build_scenario(&input(SignalLabel::Buy, PositionClass::Light));
        let mut unclassified = input(SignalLabel::Buy, PositionClass::Light);
        unclassified.role = None;
        unclassified.tranches_left = Some(0);
        unclassified.last_add_days = Some(0);
        let row = build_scenario(&unclassified);
        assert_eq!(row.light, legacy.light, "pacing must stay inert without a role");
        assert!(row.guard.is_none(), "no guard for an unclassified Buy row");
    }

    #[test]
    fn core_value_add_is_locked_when_tranches_exhausted() {
        let mut i = core(SignalLabel::Buy);
        i.tranches_left = Some(0);
        let row = build_scenario(&i);
        assert!(row.empty.contains("锁未开"), "empty cell: {}", row.empty);
        assert!(row.empty.contains("笔数已用尽"), "empty cell: {}", row.empty);
        assert!(row.light.contains("锁未开"));
        let guard = row.guard.unwrap();
        assert!(guard.contains("加仓锁"), "guard: {guard}");
    }

    #[test]
    fn core_value_add_is_locked_inside_the_interval() {
        let mut i = core(SignalLabel::Buy);
        i.last_add_days = Some(3);
        let row = build_scenario(&i);
        assert!(row.light.contains("锁未开"), "light cell: {}", row.light);
        assert!(row.light.contains("不足 10 天"), "light cell: {}", row.light);
    }

    #[test]
    fn core_value_add_opens_past_the_interval() {
        let mut i = core(SignalLabel::Buy);
        i.last_add_days = Some(STEP_LOCK_DAYS);
        // Both legs satisfied: interval reached and the drop step cleared
        // (anchor -5% -> target -13%).
        i.pnl_pct = Some(-13.0);
        let row = build_scenario(&i);
        assert_eq!(row.light, "可补至目标，单日 ≤1/3", "boundary day must open the lock");
        let guard = row.guard.unwrap();
        assert!(guard.contains("加仓锁：开"));
        assert!(
            guard.contains("补 1 笔后须重置锚点"),
            "an open lock must not read as a standing permission: {guard}"
        );
    }

    #[test]
    fn declared_lower_bound_settles_the_interval_without_a_date() {
        // "Built at least 3 months ago" is enough for the interval leg: 90 > 10.
        // No purchase date is needed, and the verdict must not be Unjudgeable.
        let mut i = core(SignalLabel::Buy);
        i.last_add_days = None;
        i.last_add_at_least_days = Some(90);
        i.pnl_pct = Some(-20.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("加仓锁：开"), "guard: {guard}");
    }

    #[test]
    fn a_short_lower_bound_still_locks() {
        // "I added within the last 3 days" is a bound *below* the window, so it
        // proves the interval is NOT satisfied.
        let mut i = core(SignalLabel::Buy);
        i.last_add_days = None;
        i.last_add_at_least_days = Some(3);
        i.pnl_pct = Some(-20.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("加仓锁：距上次加仓不足"), "guard: {guard}");
    }

    #[test]
    fn interval_satisfied_but_no_anchor_never_opens() {
        // The drop-step leg needs an anchor. With none, the honest verdict is
        // "cannot judge", never "unlocked" — otherwise a missing baseline would
        // silently become permission to buy.
        let mut i = core(SignalLabel::Buy);
        i.pnl_anchor_pct = None;
        let row = build_scenario(&i);
        let guard = row.guard.unwrap();
        assert!(guard.contains("锚点未设定"), "guard: {guard}");
        assert!(!guard.contains("加仓锁：开"), "must not open: {guard}");
    }

    #[test]
    fn the_drop_step_is_measured_from_the_anchor_not_from_cost() {
        // Anchored at -5%, currently -12%: 7pp is short of the 8pp step.
        let mut i = core(SignalLabel::Buy);
        i.pnl_pct = Some(-12.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("跌幅未达 8%"), "guard: {guard}");
        assert!(guard.contains("需跌至 -13.0%"), "guard: {guard}");
    }

    #[test]
    fn missing_interval_evidence_locks_by_default() {
        // Unknown is not permission. With neither an exact gap nor a declared
        // lower bound, the gate stays closed and names the missing input.
        let mut i = core(SignalLabel::Buy);
        i.last_add_days = None;
        i.last_add_at_least_days = None;
        i.tranches_left = Some(2);
        let row = build_scenario(&i);
        assert!(row.light.contains("锁未开"), "light cell: {}", row.light);
        assert!(row.light.contains("默认禁止"), "light cell: {}", row.light);
        assert!(row.guard.unwrap().contains("锚点未设定"));
    }

    #[test]
    fn zero_budget_locks_even_without_a_verified_baseline() {
        // The whole book is 100% deployed, so no tranche exists. That is a fact
        // about the book, not a price computation — it must lock today, before
        // any purchase_date is back-filled.
        let mut i = core(SignalLabel::Buy);
        i.baseline_verified = false;
        i.tranches_left = Some(0);
        let row = build_scenario(&i);
        assert!(row.light.contains("锁未开"), "light cell: {}", row.light);
        assert!(row.light.contains("笔数已用尽"), "light cell: {}", row.light);
    }

    #[test]
    fn sector_trend_forbids_averaging_into_a_loss() {
        let mut i = trend(SignalLabel::Buy);
        i.pnl_pct = Some(-6.0);
        let row = build_scenario(&i);
        assert!(row.empty.contains("禁止左侧接飞刀"), "empty cell: {}", row.empty);
        assert!(row.light.contains("不摊薄"), "light cell: {}", row.light);
    }

    #[test]
    fn sector_trend_allows_a_confirmed_add_when_profitable() {
        let mut i = trend(SignalLabel::Buy);
        i.pnl_pct = Some(4.0);
        let row = build_scenario(&i);
        assert!(row.light.contains("可补至目标"), "light cell: {}", row.light);
    }

    #[test]
    fn take_profit_ladder_picks_the_highest_crossed_rung() {
        assert_eq!(take_profit_rung(5.0), None);
        assert_eq!(take_profit_rung(15.0), Some("兑现 1/5"));
        assert_eq!(take_profit_rung(24.9), Some("兑现 1/5"));
        assert_eq!(take_profit_rung(25.0), Some("兑现 1/3"));
        assert_eq!(take_profit_rung(60.0), Some("兑现 1/3 剩余"));
    }

    #[test]
    fn core_value_fires_the_ladder_but_never_a_price_stop() {
        let mut i = core(SignalLabel::Hold);
        i.pnl_pct = Some(30.0);
        let row = build_scenario(&i);
        let guard = row.guard.unwrap();
        assert!(guard.contains("已跨档"), "guard: {guard}");
        assert!(guard.contains("核心仓无价格止损"), "guard: {guard}");
        assert!(!guard.contains("减半"), "a core holding must never be halved on price: {guard}");
    }

    #[test]
    fn sector_trend_trailing_stop_fires_from_the_peak() {
        let mut i = trend(SignalLabel::Hold);
        i.pnl_pct = Some(20.0);
        i.drawdown_pct = Some(9.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("触发移动止盈"), "guard: {guard}");
        assert!(guard.contains("减半"), "guard: {guard}");
    }

    #[test]
    fn derisk_tightens_the_trail_but_does_not_sell() {        let derisk = StrategyState::DeRisk;
        let mut i = trend(SignalLabel::Hold);
        i.state = Some(&derisk);
        i.pnl_pct = Some(20.0);
        i.drawdown_pct = Some(7.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("6%"), "DeRisk must tighten the line to 6%: {guard}");
        assert!(guard.contains("DeRisk 已收紧"), "guard: {guard}");
        assert!(guard.contains("触发移动止盈"), "7% clear breaches the tightened 6% line: {guard}");

        // Same inputs without DeRisk: the 8% line is not breached, no sell.
        let mut calm = trend(SignalLabel::Hold);
        calm.pnl_pct = Some(20.0);
        calm.drawdown_pct = Some(7.0);
        let guard = build_scenario(&calm).guard.unwrap();
        assert!(!guard.contains("触发移动止盈"), "must not sell below 8%: {guard}");
    }

    #[test]
    fn core_value_deep_loss_triggers_a_review_not_a_sale() {
        let mut i = core(SignalLabel::Hold);
        i.pnl_pct = Some(-18.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("触发逻辑复核"), "guard: {guard}");
        assert!(guard.contains("不自动减仓"), "guard: {guard}");
        assert!(!guard.contains("减半"), "a core loss must never sell: {guard}");
        assert!(!guard.contains("清仓"), "a core loss must never liquidate: {guard}");
    }

    #[test]
    fn core_value_shallow_loss_skips_the_review() {
        let mut i = core(SignalLabel::Hold);
        i.pnl_pct = Some(-9.0);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(!guard.contains("触发逻辑复核"), "guard: {guard}");
    }

    #[test]
    fn sector_trend_deep_loss_prescribes_a_trim_not_a_hold() {
        let mut i = trend(SignalLabel::Hold);
        i.pnl_pct = Some(-42.18);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("深套"), "guard: {guard}");
        assert!(guard.contains("禁止摊薄"), "guard: {guard}");
        assert!(guard.contains("反弹至 -20% 减 1/3"), "guard: {guard}");
        assert!(!guard.contains("触发移动止盈"), "no gain, so no trail: {guard}");
        assert!(
            !guard.contains("移动止盈线"),
            "a deep-loss row must not also print a trailing line: {guard}"
        );
    }

    #[test]
    fn deep_loss_fires_without_a_verified_baseline() {
        // holding_pnl_pct is read from the fund app, so it needs no
        // purchase-date verification. A deep-loss instruction must never be
        // suppressed just because the buy date is still a placeholder.
        let mut i = trend(SignalLabel::Hold);
        i.baseline_verified = false;
        i.pnl_pct = Some(-38.47);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("深套"), "guard: {guard}");
    }

    #[test]
    fn a_loss_is_not_a_missing_baseline() {
        // On a losing position a trailing stop is inapplicable, not pending.
        // Labelling it "baseline unverified" would imply a purchase date
        // unlocks it — it does not.
        let mut i = trend(SignalLabel::Hold);
        i.pnl_pct = Some(-5.0);
        i.baseline_verified = false;
        let guard = build_scenario(&i).guard.unwrap();
        assert!(guard.contains("浮亏中不启用"), "guard: {guard}");
        assert!(!guard.contains("基线未验证"), "guard: {guard}");
        assert!(!guard.contains("真实买入日"), "guard: {guard}");
    }

    #[test]
    fn shallow_sector_loss_does_not_trigger_the_deep_loss_rule() {
        let mut i = trend(SignalLabel::Hold);
        i.pnl_pct = Some(-5.01);
        let guard = build_scenario(&i).guard.unwrap();
        assert!(!guard.contains("深套"), "guard: {guard}");
    }
}

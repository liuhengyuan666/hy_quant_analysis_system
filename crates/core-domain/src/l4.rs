//! L4 focus-symbol scenario matrix (deterministic, no LLM).
//!
//! Answers "what should I do today" for the three position classes
//! (empty / light / heavy) without requiring an exact position sync. See
//! `docs/l4-scenario-matrix-design.md`.
//!
//! Boundaries: no new scoring indicator, does not touch `final_score`, no LLM
//! decision (ADR-105 / ADR-106).

use crate::{SignalLabel, StrategyState};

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
    let (empty, light, heavy) = match beat(&input.label) {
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
    let (empty, light) = match input.slots_left {
        Some(0) if beat(&input.label) == 2 => ("观望（名额已满）", "持有，不加"),
        _ => (empty, light),
    };

    // P&L units: `cost_basis` is a fund NAV while mapped prices are index
    // points or ETF quotes, so they are NOT comparable. Only an explicit,
    // same-unit `pnl_pct` may trigger a real check; otherwise emit a
    // conditional reminder instead of pretending to know the P&L.
    let guard = match (input.pnl_pct, beat(&input.label)) {
        (Some(p), b) if p <= -15.0 && b <= 1 => {
            Some("浮亏 ≤ -15%：禁止左侧补仓摊薄".to_string())
        }
        (Some(p), 0) if p >= 25.0 => Some("浮盈 ≥ +25%：优先分批兑现".to_string()),
        (None, 0) => Some("若浮亏 ≤ -15% 禁补；若浮盈 ≥ +25% 优先兑现".to_string()),
        (None, 1) => Some("若浮亏 ≤ -15% 禁补".to_string()),
        _ => None,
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
        if beat(&candidate.label) == 2
            && out.iter().filter(|s| s.as_str() != candidate.symbol).count() >= 0
        {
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
}

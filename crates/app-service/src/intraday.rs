//! 14:30 discipline check — read-only, no writes, no pipeline.
//!
//! The daily report answers "what is the script". This answers the much smaller,
//! much more dangerous question asked between 14:20 and 14:50: *is anything
//! actually triggered right now, or am I about to invent a reason to trade?*
//!
//! Hard rules, by design:
//!
//! 1. **No writes, no refresh.** Only `portfolio.toml`, the already-frozen
//!    nightly signals/state and a live quote request. Nothing is persisted and
//!    `market-refresh` is never invoked, so a mid-session run cannot inject a
//!    half-built bar into ClickHouse.
//! 2. **Only two checks.** Core holdings against the tranche unlock line, trend
//!    holdings against the take-profit ladder / turn-to-profit / deep loss, plus
//!    any standing `SELL`/`REDUCE` label from the frozen script. No new
//!    indicator, no re-scoring, no opinion.
//! 3. **Never degrade to 0%.** A failed or partial quote fetch aborts with
//!    `行情未就绪`. Reporting "no trigger" on missing data is the one failure
//!    mode this tool must not have.

use crate::AppContext;
use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use core_domain::l4::{take_profit_rung, DEEP_LOSS_PCT, DROP_STEP_PCT};
use core_domain::{AnalysisScope, PositionRole, SignalLabel};
use execution_engine::live_quotes::fetch_live_quotes;
use market_store::StorageConfig;
use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

/// Default quote timeout. Fourteen-thirty is a short window; a hung request
/// must fail loudly rather than stall until the close.
pub const QUOTE_TIMEOUT: Duration = Duration::from_secs(8);

/// Core holdings: a loss this deep asks "is the thesis intact", not "sell".
pub const CORE_REVIEW_PCT: f64 = -15.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerKind {
    /// Core tranche lock opened (anchor − 8pp).
    CoreUnlock,
    /// Core holding crossed the -15% thesis re-check line.
    CoreThesisReview,
    /// Trend holding crossed a take-profit rung today.
    TakeProfit,
    /// Trend holding turned profitable, so the trailing stop becomes live.
    TurnProfitable,
    /// Trend holding crossed -25%.
    DeepLoss,
    SellSignal,
    ReduceSignal,
}

impl TriggerKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::CoreUnlock => "加仓锁开",
            Self::CoreThesisReview => "逻辑复核",
            Self::TakeProfit => "止盈跨档",
            Self::TurnProfitable => "转盈",
            Self::DeepLoss => "跌穿深套线",
            Self::SellSignal => "SELL",
            Self::ReduceSignal => "REDUCE",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TriggerHit {
    pub fund_code: String,
    pub fund_name: String,
    pub role: Option<PositionRole>,
    /// Live day change of the mapped symbol, in percent.
    pub today_pct: f64,
    /// Estimated holding return after today's move, in percent.
    pub live_pnl_pct: Option<f64>,
    pub kind: TriggerKind,
    pub detail: String,
}

/// Why a standing fact is being reported. Grouping happens in the renderer:
/// eight deep-loss holdings are one line, not eight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    DeepLossStanding,
    UnlockStanding,
    ReviewStanding,
    MissingAnchor,
    MissingPnl,
    Unclassified,
    ProxyBasis,
}

#[derive(Debug, Clone)]
pub struct Note {
    pub kind: NoteKind,
    pub text: String,
    /// Live P&L for the standing kinds, so grouped lines can show a range
    /// instead of eight separate numbers.
    pub value: Option<f64>,
}

/// Everything the pure evaluation needs for one holding.
#[derive(Debug, Clone)]
pub struct PositionSnapshot<'a> {
    pub fund_code: &'a str,
    pub fund_name: &'a str,
    pub role: Option<PositionRole>,
    /// Live day change of the mapped symbol, in percent.
    pub today_pct: f64,
    /// Holding return from the fund app, as of the frozen snapshot date.
    pub holding_pnl_pct: Option<f64>,
    pub pnl_anchor_pct: Option<f64>,
    /// Label from the night-before script. `SELL`/`REDUCE` stand until acted on.
    pub signal_label: Option<SignalLabel>,
}

#[derive(Debug, Clone, Default)]
pub struct Evaluation {
    pub hits: Vec<TriggerHit>,
    /// Standing facts that are not today's events.
    pub notes: Vec<Note>,
    pub live_pnl_pct: Option<f64>,
}

/// Estimated holding return after today's move.
///
/// Compounding, not addition: the anchor is a holding return, and a −20%
/// holding moving −2% is −21.6%, not −22%. Both inputs are percent, so the
/// result is percent.
pub fn live_pnl_pct(holding_pnl_pct: f64, today_pct: f64) -> f64 {
    ((1.0 + holding_pnl_pct / 100.0) * (1.0 + today_pct / 100.0) - 1.0) * 100.0
}

/// The tranche unlock line for a core holding: anchor minus one 8pp drop step.
pub fn core_unlock_line(anchor_pct: f64) -> f64 {
    anchor_pct - DROP_STEP_PCT
}

/// Evaluate one holding. Only *today's* crossings become triggers; anything
/// already true last night is a note, so the headline stays honest.
pub fn evaluate_position(snapshot: &PositionSnapshot<'_>) -> Evaluation {
    let mut hits = Vec::new();
    let mut notes = Vec::new();

    let hit = |kind: TriggerKind, detail: String, live: Option<f64>| TriggerHit {
        fund_code: snapshot.fund_code.to_string(),
        fund_name: snapshot.fund_name.to_string(),
        role: snapshot.role,
        today_pct: snapshot.today_pct,
        live_pnl_pct: live,
        kind,
        detail,
    };

    // A frozen SELL/REDUCE label is an instruction the user already owes,
    // independent of today's tick. It is reported even without a P&L estimate.
    match snapshot.signal_label {
        Some(SignalLabel::Sell) => hits.push(hit(
            TriggerKind::SellSignal,
            "昨晚冻结剧本为 SELL：按 L4「满 7 天后分批减至目标」执行".to_string(),
            None,
        )),
        Some(SignalLabel::Reduce) => hits.push(hit(
            TriggerKind::ReduceSignal,
            "昨晚冻结剧本为 REDUCE：按 L4 减半档执行".to_string(),
            None,
        )),
        _ => {}
    }

    let live = snapshot
        .holding_pnl_pct
        .map(|h| live_pnl_pct(h, snapshot.today_pct));
    let Some(live) = live else {
        notes.push(Note {
            kind: NoteKind::MissingPnl,
            value: None,
            text: format!(
                "{} {}：缺持有收益率（holding_pnl_pct），只按冻结标签校验",
                snapshot.fund_code, snapshot.fund_name
            ),
        });
        return Evaluation {
            hits,
            notes,
            live_pnl_pct: None,
        };
    };
    let prev = snapshot.holding_pnl_pct.unwrap_or(live);

    match snapshot.role {
        Some(PositionRole::CoreValue) => {
            match snapshot.pnl_anchor_pct {
                Some(anchor) => {
                    let line = core_unlock_line(anchor);
                    if live <= line {
                        if prev > line {
                            hits.push(hit(
                                TriggerKind::CoreUnlock,
                                format!(
                                    "实时 {:.2}% 今日跌穿解锁线 {:.2}%（锚点 {:.2}% − {:.0}pp）：锁开，可补 1 笔；补后必须重置锚点 + tranches_used+1 + 间隔归零",
                                    live, line, anchor, DROP_STEP_PCT
                                ),
                                Some(live),
                            ));
                        } else {
                            notes.push(Note {
                                kind: NoteKind::UnlockStanding,
                                value: Some(live),
                                text: format!(
                                    "{} {}：仍在解锁区（实时 {:.2}% ≤ 线 {:.2}%）",
                                    snapshot.fund_code, snapshot.fund_name, live, line
                                ),
                            });
                        }
                    }
                }
                None => notes.push(Note {
                    kind: NoteKind::MissingAnchor,
                    value: None,
                    text: format!(
                        "{} {}：核心仓缺锚点（pnl_anchor_pct），解锁线无法计算",
                        snapshot.fund_code, snapshot.fund_name
                    ),
                }),
            }
            if live <= CORE_REVIEW_PCT {
                if prev > CORE_REVIEW_PCT {
                    hits.push(hit(
                        TriggerKind::CoreThesisReview,
                        format!(
                            "实时 {:.2}% 今日跌穿 {:.0}%：触发逻辑复核（不自动减仓，查主题/经理是否漂移）",
                            live, CORE_REVIEW_PCT
                        ),
                        Some(live),
                    ));
                } else {
                    notes.push(Note {
                        kind: NoteKind::ReviewStanding,
                        value: Some(live),
                        text: format!(
                            "{} {}：浮亏 {:.2}% 已在 {:.0}% 复核线下方，逻辑复核仍待办",
                            snapshot.fund_code, snapshot.fund_name, live, CORE_REVIEW_PCT
                        ),
                    });
                }
            }
        }
        Some(PositionRole::SectorTrend) => {
            let prev_rung = take_profit_rung(prev);
            if let Some(action) = take_profit_rung(live) {
                if prev_rung != Some(action) {
                    hits.push(hit(
                        TriggerKind::TakeProfit,
                        format!("实时 {:.2}% 今日跨档（昨 {:+.2}%）：{}", live, prev, action),
                        Some(live),
                    ));
                }
            }
            if prev <= 0.0 && live > 0.0 {
                hits.push(hit(
                    TriggerKind::TurnProfitable,
                    format!(
                        "今日由亏转盈（{:+.2}% → {:+.2}%）：移动止盈开始生效，先记下今日高点再谈兑现",
                        prev, live
                    ),
                    Some(live),
                ));
            }
            if live <= DEEP_LOSS_PCT {
                if prev > DEEP_LOSS_PCT {
                    hits.push(hit(
                        TriggerKind::DeepLoss,
                        format!(
                            "实时 {:.2}% 今日跌穿 {:.0}%：禁止摊薄；反弹至 {:.0}% 减 1/3（不等回本）",
                            live, DEEP_LOSS_PCT, core_domain::l4::DEEP_LOSS_TRIM_BOUNCE_PCT
                        ),
                        Some(live),
                    ));
                } else {
                    notes.push(Note {
                        kind: NoteKind::DeepLossStanding,
                        value: Some(live),
                        text: format!(
                            "{} {}：深套 {:.2}%，禁止摊薄；反弹至 {:.0}% 减 1/3",
                            snapshot.fund_code,
                            snapshot.fund_name,
                            live,
                            core_domain::l4::DEEP_LOSS_TRIM_BOUNCE_PCT
                        ),
                    });
                }
            }
        }
        None => notes.push(Note {
            kind: NoteKind::Unclassified,
            value: None,
            text: format!(
                "{} {}：role 未分类，本次只按冻结标签校验",
                snapshot.fund_code, snapshot.fund_name
            ),
        }),
    }

    Evaluation {
        hits,
        notes,
        live_pnl_pct: Some(live),
    }
}

/// Headroom from the nearest core unlock line, for the all-clear line.
#[derive(Debug, Clone)]
pub struct CoreLine {
    pub fund_code: String,
    pub fund_name: String,
    pub live_pnl_pct: f64,
    pub unlock_line_pct: f64,
}

impl CoreLine {
    pub fn headroom_pp(&self) -> f64 {
        self.live_pnl_pct - self.unlock_line_pct
    }
}

#[derive(Debug, Clone)]
pub struct IntradayCheckReport {
    pub scope: AnalysisScope,
    /// Venue timestamp of the quote the numbers came from.
    pub quote_as_of: String,
    pub session_date: Option<NaiveDate>,
    pub signal_date: Option<NaiveDate>,
    pub positions_total: usize,
    pub positions_checked: usize,
    /// Holdings with no live mapping or no P&L estimate: never silently 0%.
    pub unchecked: Vec<String>,
    pub hits: Vec<TriggerHit>,
    pub notes: Vec<Note>,
    pub core_lines: Vec<CoreLine>,
}

impl IntradayCheckReport {
    pub fn is_clear(&self) -> bool {
        self.hits.is_empty()
    }
}

/// Today is not a session at all: weekend, or a configured CN holiday.
///
/// This is deliberately a *typed* error rather than one more `anyhow` string.
/// The caller is a scheduled task, and a scheduler that cannot tell "nothing to
/// do today" from "the feed failed" will learn to ignore both — which is the
/// silent-skip failure this tool exists to prevent, one level up.
#[derive(Debug)]
pub struct NotApplicable(pub String);

impl std::fmt::Display for NotApplicable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotApplicable {}

/// Calendar gate, decided before any network call.
///
/// On a Saturday there is nothing to judge, and asking the quote endpoint would
/// only manufacture a misleading "stale quote" error that looks like a feed
/// outage. The calendar settles it for free and says so in its own words.
fn session_gate(
    calendar: &core_domain::calendar::TradingCalendar,
    today: NaiveDate,
) -> Result<()> {
    if calendar.is_trading_day(&core_domain::Market::Cn, today) {
        return Ok(());
    }
    Err(NotApplicable(format!(
        "非交易日：{today} 不是 A 股交易日（周末或休市），不做盘中判定"
    ))
    .into())
}

fn shanghai_today() -> NaiveDate {
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("+08:00");
    chrono::Utc::now().with_timezone(&offset).date_naive()
}

/// Symbol whose live quote approximates this fund.
///
/// `underlying_symbol` (EXACT) is the fund's market identity; `proxy_symbol` is
/// a style reference only, so it is used for an *estimate* and labelled as such
/// by the caller — never treated as economic identity.
fn live_symbol(position: &core_domain::Position) -> Option<(&str, &'static str)> {
    if !position.underlying_symbol.trim().is_empty() {
        return Some((position.underlying_symbol.trim(), "EXACT"));
    }
    if !position.proxy_symbol.trim().is_empty() {
        return Some((position.proxy_symbol.trim(), "PROXY"));
    }
    None
}

impl AppContext {
    /// Read-only 14:30 check. Never writes to ClickHouse and never refreshes.
    pub fn intraday_check(&self, scope: AnalysisScope) -> Result<IntradayCheckReport> {
        let portfolio = StorageConfig::project_root()
            .ok()
            .and_then(|root| {
                std::fs::read_to_string(root.join("config").join("portfolio.toml")).ok()
            })
            .and_then(|raw| toml::from_str::<core_domain::PortfolioConfig>(&raw).ok())
            .ok_or_else(|| anyhow!("组合配置不可用：读取或解析 config/portfolio.toml 失败"))?;

        let enabled: Vec<&core_domain::Position> =
            portfolio.positions.iter().filter(|p| p.enabled).collect();
        if enabled.is_empty() {
            return Err(anyhow!("组合配置为空：没有 enabled 持仓"));
        }

        // One request for every distinct mapped symbol.
        let mut symbols: Vec<String> = Vec::new();
        let mut symbol_basis: HashMap<String, &'static str> = HashMap::new();
        let mut mapping: BTreeMap<String, String> = BTreeMap::new();
        let mut no_mapping: Vec<String> = Vec::new();
        for position in &enabled {
            match live_symbol(position) {
                Some((symbol, basis)) => {
                    mapping.insert(position.fund_code.clone(), symbol.to_string());
                    symbol_basis.insert(symbol.to_string(), basis);
                    if !symbols.iter().any(|s| s == symbol) {
                        symbols.push(symbol.to_string());
                    }
                }
                None => no_mapping.push(format!(
                    "{} {}：无 underlying/proxy 映射，无法估算实时浮盈亏",
                    position.fund_code, position.fund_name
                )),
            }
        }

        // Calendar first: a non-trading day needs no quote at all.
        let today = shanghai_today();
        session_gate(&self.calendar, today)?;

        let batch = fetch_live_quotes(&symbols, QUOTE_TIMEOUT)
            .map_err(|error| anyhow!("行情未就绪：{error}"))?;
        if !batch.missing.is_empty() {
            return Err(anyhow!(
                "行情未就绪：{} / {} 个映射标的无有效报价（{}），不按 0% 涨跌参与判定",
                batch.missing.len(),
                symbols.len(),
                batch.missing.join(", ")
            ));
        }

        // Freshness: a quote dated yesterday is not an intraday reading. Now
        // that the calendar has confirmed today *is* a session, this can no
        // longer be a disguised "market closed" — it is a real feed problem.
        let stale: Vec<String> = batch
            .quotes
            .values()
            .filter(|quote| quote.session_date != Some(today))
            .map(|quote| format!("{}（{}）", quote.symbol, quote.as_of))
            .collect();
        if !stale.is_empty() {
            let newest = batch
                .quotes
                .values()
                .filter_map(|quote| quote.session_date)
                .max();
            return Err(anyhow!(
                "行情未就绪：今天是 {today}（A 股交易日），但交易所时点最新只到 {}（{}）。行情源没有给出今日数据，不做盘中判定",
                newest.map(|d| d.to_string()).unwrap_or_else(|| "未知".to_string()),
                stale.join(", ")
            ));
        }

        // Frozen script: the last published signal date on or before today.
        let signal_date = market_store::fetch_latest_signal_snapshot_date_for_scope_on_or_before(
            &self.storage,
            scope,
            today,
        )?;
        let signals = match signal_date {
            Some(date) => market_store::fetch_signal_snapshots_for_date_with_scope(
                &self.storage,
                date,
                scope,
            )?,
            None => Vec::new(),
        };
        let labels: HashMap<&str, SignalLabel> = signals
            .iter()
            .map(|s| (s.symbol.as_str(), s.signal_label.clone()))
            .collect();

        let mut hits = Vec::new();
        let mut notes = Vec::new();
        let mut core_lines = Vec::new();
        let mut unchecked = no_mapping;
        let mut positions_checked = 0usize;

        for position in &enabled {
            let Some(symbol) = mapping.get(&position.fund_code) else {
                continue;
            };
            let Some(quote) = batch.quotes.get(symbol) else {
                // Unreachable after the missing check; kept explicit rather than
                // defaulting to a neutral quote.
                return Err(anyhow!("行情未就绪：{} 无报价", symbol));
            };
            if position.holding_pnl_pct.is_none() {
                unchecked.push(format!(
                    "{} {}：缺 holding_pnl_pct，无法估算实时浮盈亏",
                    position.fund_code, position.fund_name
                ));
            }
            let label = labels.get(symbol.as_str()).cloned();
            let snapshot = PositionSnapshot {
                fund_code: &position.fund_code,
                fund_name: &position.fund_name,
                role: position.role,
                today_pct: quote.change_pct,
                holding_pnl_pct: position.holding_pnl_pct,
                pnl_anchor_pct: position.pnl_anchor_pct,
                signal_label: label,
            };
            let evaluation = evaluate_position(&snapshot);
            positions_checked += 1;
            if position.role == Some(PositionRole::CoreValue) {
                if let (Some(anchor), Some(live)) =
                    (position.pnl_anchor_pct, evaluation.live_pnl_pct)
                {
                    core_lines.push(CoreLine {
                        fund_code: position.fund_code.clone(),
                        fund_name: position.fund_name.clone(),
                        live_pnl_pct: live,
                        unlock_line_pct: core_unlock_line(anchor),
                    });
                }
            }
            if symbol_basis.get(symbol) == Some(&"PROXY") {
                notes.push(Note {
                    kind: NoteKind::ProxyBasis,
                    value: None,
                    text: format!(
                        "{} {}：实时估算依据为 PROXY {}，仅作近似参考",
                        position.fund_code, position.fund_name, symbol
                    ),
                });
            }
            hits.extend(evaluation.hits);
            notes.extend(evaluation.notes);
        }

        // Newest / most actionable first: SELL and core unlocks outrank a rung.
        hits.sort_by_key(|hit| match hit.kind {
            TriggerKind::SellSignal => 0,
            TriggerKind::ReduceSignal => 1,
            TriggerKind::CoreUnlock => 2,
            TriggerKind::CoreThesisReview => 3,
            TriggerKind::DeepLoss => 4,
            TriggerKind::TakeProfit => 5,
            TriggerKind::TurnProfitable => 6,
        });
        core_lines.sort_by(|a, b| a.headroom_pp().total_cmp(&b.headroom_pp()));

        let quote_as_of = batch
            .quotes
            .values()
            .map(|quote| quote.as_of.clone())
            .max()
            .unwrap_or_default();

        Ok(IntradayCheckReport {
            scope,
            quote_as_of,
            session_date: Some(today),
            signal_date,
            positions_total: enabled.len(),
            positions_checked,
            unchecked,
            hits,
            notes,
            core_lines,
        })
    }
}

/// Collapse standing notes into one line per kind.
///
/// The point of this screen is that it fits in one look. Eight deep-loss rows
/// repeated verbatim would be noise, and noise is what invites improvisation.
fn group_notes(notes: &[Note]) -> Vec<String> {
    let mut out = Vec::new();
    let groups = [
        (
            NoteKind::DeepLossStanding,
            "深套持续",
            "禁止摊薄、反弹至 -20% 减 1/3",
        ),
        (
            NoteKind::UnlockStanding,
            "仍在解锁区",
            "锁已开但非今日新增，补仓需自行确认后重置锚点",
        ),
        (
            NoteKind::ReviewStanding,
            "逻辑复核待办",
            "查主题/基金经理是否漂移",
        ),
    ];
    for (kind, label, advice) in groups {
        let group: Vec<&Note> = notes.iter().filter(|note| note.kind == kind).collect();
        if group.is_empty() {
            continue;
        }
        if group.len() == 1 {
            out.push(group[0].text.clone());
            continue;
        }
        let names: Vec<String> = group
            .iter()
            .take(3)
            .map(|note| {
                note.text
                    .split('：')
                    .next()
                    .unwrap_or(note.text.as_str())
                    .to_string()
            })
            .collect();
        let values: Vec<f64> = group.iter().filter_map(|note| note.value).collect();
        let range = if values.is_empty() {
            String::new()
        } else {
            let low = values.iter().cloned().fold(f64::INFINITY, f64::min);
            let high = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            format!("最深 {:.2}%，最浅 {:.2}%", low, high)
        };
        out.push(format!(
            "{} {} 只{}：{}（{} 等）",
            label,
            group.len(),
            if range.is_empty() {
                String::new()
            } else {
                format!("（{range}）")
            },
            advice,
            names.join("、")
        ));
    }
    for note in notes {
        if matches!(
            note.kind,
            NoteKind::MissingPnl
                | NoteKind::MissingAnchor
                | NoteKind::Unclassified
                | NoteKind::ProxyBasis
        ) {
            out.push(note.text.clone());
        }
    }
    out
}

/// One-screen rendering: the verdict on line one, evidence underneath.
pub fn render_intraday_check(report: &IntradayCheckReport) -> String {
    let mut out = String::new();
    if report.is_clear() {
        out.push_str("盘中校验完成：无触发条件，今日不动\n");
    } else {
        out.push_str(&format!(
            "盘中校验：{} 项触发 — 只处理这些，不要临时加戏\n",
            report.hits.len()
        ));
    }
    out.push_str(&format!(
        "（行情时点 {} · 校验 {}/{} 只 · 冻结剧本 {}）\n",
        if report.quote_as_of.is_empty() {
            "未知".to_string()
        } else {
            report.quote_as_of.clone()
        },
        report.positions_checked,
        report.positions_total,
        report
            .signal_date
            .map(|d| d.to_string())
            .unwrap_or_else(|| "缺失".to_string()),
    ));

    if !report.hits.is_empty() {
        out.push('\n');
        for hit in &report.hits {
            let pnl = hit
                .live_pnl_pct
                .map(|p| format!(" → 实时 {:+.2}%", p))
                .unwrap_or_default();
            out.push_str(&format!(
                "- [{}] {} {} 当日 {:+.2}%{}\n    {}\n",
                hit.kind.label(),
                hit.fund_code,
                hit.fund_name,
                hit.today_pct,
                pnl,
                hit.detail
            ));
        }
    }

    if !report.core_lines.is_empty() {
        out.push_str("\n核心仓距解锁线：");
        let parts: Vec<String> = report
            .core_lines
            .iter()
            .map(|line| {
                format!(
                    "{} {:+.2}%（线 {:+.2}%，余 {:.2}pp）",
                    line.fund_name,
                    line.live_pnl_pct,
                    line.unlock_line_pct,
                    line.headroom_pp()
                )
            })
            .collect();
        out.push_str(&parts.join("；"));
        out.push('\n');
    }

    if !report.unchecked.is_empty() {
        out.push_str("\n未纳入实时判定：\n");
        for item in &report.unchecked {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !report.notes.is_empty() {
        out.push_str("\n备注（非今日新增）：\n");
        for line in group_notes(&report.notes) {
            out.push_str(&format!("- {line}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(
        role: Option<PositionRole>,
        holding: Option<f64>,
        anchor: Option<f64>,
        today: f64,
    ) -> PositionSnapshot<'static> {
        PositionSnapshot {
            fund_code: "000001",
            fund_name: "测试仓",
            role,
            today_pct: today,
            holding_pnl_pct: holding,
            pnl_anchor_pct: anchor,
            signal_label: None,
        }
    }

    #[test]
    fn live_pnl_compounds_instead_of_adding() {
        // -20% then -2% is -21.6%, not -22%.
        assert!((live_pnl_pct(-20.0, -2.0) - (-21.6)).abs() < 1e-9);
        assert!((live_pnl_pct(0.0, 1.5) - 1.5).abs() < 1e-9);
    }

    #[test]
    fn core_unlock_fires_only_on_todays_crossing() {
        let first = evaluate_position(&snapshot(
            Some(PositionRole::CoreValue),
            Some(-19.5),
            Some(-12.91),
            -2.0,
        ));
        assert_eq!(first.hits.len(), 1);
        assert_eq!(first.hits[0].kind, TriggerKind::CoreUnlock);
        assert!(first.hits[0].detail.contains("-20.91%"));

        // Already below the line last night: a note, not a new trigger.
        let standing = evaluate_position(&snapshot(
            Some(PositionRole::CoreValue),
            Some(-21.5),
            Some(-12.91),
            -0.5,
        ));
        assert!(standing.hits.is_empty());
        assert!(standing.notes.iter().any(|n| n.text.contains("仍在解锁区")));
    }

    #[test]
    fn core_never_emits_a_sell_trigger() {
        // A core holding at -40% still may not produce a price stop.
        let deep = evaluate_position(&snapshot(
            Some(PositionRole::CoreValue),
            Some(-40.0),
            Some(-12.91),
            0.0,
        ));
        assert!(deep.hits.is_empty());
        assert!(deep
            .notes
            .iter()
            .any(|n| n.text.contains("逻辑复核") || n.text.contains("解锁区")));
    }

    #[test]
    fn trend_take_profit_fires_once_per_rung() {
        let crossing = evaluate_position(&snapshot(
            Some(PositionRole::SectorTrend),
            Some(14.0),
            None,
            1.2,
        ));
        assert_eq!(crossing.hits.len(), 1);
        assert_eq!(crossing.hits[0].kind, TriggerKind::TakeProfit);
        assert!(crossing.hits[0].detail.contains("兑现 1/5"));

        // Same rung as last night: already reported, must not repeat.
        let repeating = evaluate_position(&snapshot(
            Some(PositionRole::SectorTrend),
            Some(16.0),
            None,
            1.0,
        ));
        assert!(repeating.hits.is_empty());
    }

    #[test]
    fn trend_turn_to_profit_and_deep_loss() {
        let turn = evaluate_position(&snapshot(
            Some(PositionRole::SectorTrend),
            Some(-0.5),
            None,
            1.2,
        ));
        assert_eq!(turn.hits.len(), 1);
        assert_eq!(turn.hits[0].kind, TriggerKind::TurnProfitable);

        let deep = evaluate_position(&snapshot(
            Some(PositionRole::SectorTrend),
            Some(-24.0),
            None,
            -1.5,
        ));
        assert_eq!(deep.hits.len(), 1);
        assert_eq!(deep.hits[0].kind, TriggerKind::DeepLoss);

        let staying = evaluate_position(&snapshot(
            Some(PositionRole::SectorTrend),
            Some(-36.0),
            None,
            0.5,
        ));
        assert!(staying.hits.is_empty());
        assert!(staying.notes.iter().any(|n| n.text.contains("深套")));
    }

    #[test]
    fn frozen_sell_label_fires_without_a_pnl_estimate() {
        let mut input = snapshot(None, None, None, 0.0);
        input.signal_label = Some(SignalLabel::Sell);
        let evaluation = evaluate_position(&input);
        assert_eq!(evaluation.hits.len(), 1);
        assert_eq!(evaluation.hits[0].kind, TriggerKind::SellSignal);
        assert!(evaluation.live_pnl_pct.is_none());
    }

    #[test]
    fn missing_pnl_is_reported_not_assumed() {
        let evaluation =
            evaluate_position(&snapshot(Some(PositionRole::SectorTrend), None, None, 2.0));
        assert!(evaluation.hits.is_empty());
        assert!(evaluation
            .notes
            .iter()
            .any(|n| n.text.contains("缺持有收益率")));
    }

    #[test]
    fn clear_report_puts_the_verdict_on_line_one() {
        let report = IntradayCheckReport {
            scope: AnalysisScope::Cn,
            quote_as_of: "2026-12-11 14:30:12".to_string(),
            session_date: NaiveDate::from_ymd_opt(2026, 12, 11),
            signal_date: NaiveDate::from_ymd_opt(2026, 12, 10),
            positions_total: 19,
            positions_checked: 19,
            unchecked: Vec::new(),
            hits: Vec::new(),
            notes: Vec::new(),
            core_lines: vec![CoreLine {
                fund_code: "006131".to_string(),
                fund_name: "华泰柏瑞沪深300ETF".to_string(),
                live_pnl_pct: -13.0,
                unlock_line_pct: -20.91,
            }],
        };
        let rendered = render_intraday_check(&report);
        let first = rendered.lines().next().unwrap();
        assert_eq!(first, "盘中校验完成：无触发条件，今日不动");
        assert!(rendered.contains("余 7.91pp"));
    }

    /// A weekend must be reported as "nothing to do", not as a feed failure.
    /// Every scheduled run on a Saturday would otherwise look like an outage.
    #[test]
    fn weekend_is_not_applicable_not_unverified() {
        let calendar = core_domain::calendar::TradingCalendar::default();
        let saturday = NaiveDate::from_ymd_opt(2026, 12, 12).unwrap();
        let error = session_gate(&calendar, saturday).unwrap_err();
        assert!(
            error.downcast_ref::<NotApplicable>().is_some(),
            "expected NotApplicable, got {error}"
        );
        assert!(error.to_string().contains("非交易日"));
    }

    #[test]
    fn plain_weekday_passes_the_gate() {
        let calendar = core_domain::calendar::TradingCalendar::default();
        let monday = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        assert!(session_gate(&calendar, monday).is_ok());
    }

    #[test]
    fn configured_holiday_is_not_applicable() {
        let mut holidays = std::collections::HashSet::new();
        holidays.insert(NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        let calendar =
            core_domain::calendar::TradingCalendar::new(holidays, Default::default());
        let monday = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
        let error = session_gate(&calendar, monday).unwrap_err();
        assert!(error.downcast_ref::<NotApplicable>().is_some());
    }
}

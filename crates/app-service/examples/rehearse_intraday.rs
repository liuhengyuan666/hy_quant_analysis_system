//! Rehearse the 14:30 check offline: "what would a −2% day trigger right now?"
//!
//! Reads only `config/portfolio.toml`, never the network and never ClickHouse.
//! The output is explicitly labelled as a rehearsal — it must not be mistaken
//! for a real 14:30 verdict.
//!
//! ```bash
//! cargo run -p app-service --example rehearse_intraday -- -2.0
//! ```

use app_service::intraday::{
    core_unlock_line, evaluate_position, render_intraday_check, CoreLine, IntradayCheckReport,
    PositionSnapshot,
};
use core_domain::PortfolioConfig;
use market_store::StorageConfig;

fn main() -> anyhow::Result<()> {
    let pct: f64 = std::env::args()
        .nth(1)
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(-2.0);
    let root = StorageConfig::project_root()?;
    let raw = std::fs::read_to_string(root.join("config").join("portfolio.toml"))?;
    let portfolio: PortfolioConfig = toml::from_str(&raw)?;

    let mut hits = Vec::new();
    let mut notes = Vec::new();
    let mut core_lines = Vec::new();
    let mut checked = 0usize;
    let mut unchecked = Vec::new();

    for position in portfolio.positions.iter().filter(|p| p.enabled) {
        if position.holding_pnl_pct.is_none() {
            unchecked.push(format!(
                "{} {}：缺 holding_pnl_pct",
                position.fund_code, position.fund_name
            ));
            continue;
        }
        let snapshot = PositionSnapshot {
            fund_code: &position.fund_code,
            fund_name: &position.fund_name,
            role: position.role,
            today_pct: pct,
            holding_pnl_pct: position.holding_pnl_pct,
            pnl_anchor_pct: position.pnl_anchor_pct,
            signal_label: None,
        };
        let evaluation = evaluate_position(&snapshot);
        checked += 1;
        if let (Some(anchor), Some(live)) = (position.pnl_anchor_pct, evaluation.live_pnl_pct) {
            if position.role == Some(core_domain::PositionRole::CoreValue) {
                core_lines.push(CoreLine {
                    fund_code: position.fund_code.clone(),
                    fund_name: position.fund_name.clone(),
                    live_pnl_pct: live,
                    unlock_line_pct: core_unlock_line(anchor),
                });
            }
        }
        hits.extend(evaluation.hits);
        notes.extend(evaluation.notes);
    }

    let report = IntradayCheckReport {
        scope: core_domain::AnalysisScope::Global,
        quote_as_of: format!("演练：全部标的假设当日 {pct:+.2}%"),
        session_date: None,
        signal_date: None,
        positions_total: checked + unchecked.len(),
        positions_checked: checked,
        unchecked,
        hits,
        notes,
        core_lines,
    };
    println!("【演练·非实盘】冻结标签不参与，仅校验价格触发条件\n");
    print!("{}", render_intraday_check(&report));
    Ok(())
}

use anyhow::Result;
use app_service::AppContext;
use crate::ReportScopeArg;

pub fn handle_run_backtest(
    context: &AppContext,
    initial_capital: f64,
    max_holdings: usize,
    fee_rate: f64,
    slippage_rate: f64,
    scope: ReportScopeArg,
    use_state_sizing: bool,
    state_policy: core_domain::StatePolicy,
    max_drawdown: Option<f64>,
    from: Option<chrono::NaiveDate>,
    to: Option<chrono::NaiveDate>,
) -> Result<()> {
    let result = context.run_backtest(
        initial_capital,
        max_holdings,
        fee_rate,
        slippage_rate,
        scope.into(),
        use_state_sizing,
        state_policy,
        max_drawdown,
        Some((from, to)),
    )?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

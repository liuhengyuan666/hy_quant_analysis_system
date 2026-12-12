use anyhow::Result;
use app_service::intraday::render_intraday_check;
use app_service::{AppContext, ReportScope};

/// 14:30 check. The only job is to answer "did anything actually trigger".
///
/// Exit status is part of the contract: 0 means "the check ran and there is
/// nothing to do", 2 means "the check could not run". Anything that treats a
/// failed check as a clean one would be worse than not running it at all.
pub fn handle_intraday_check(context: &AppContext, scope: ReportScope) -> Result<()> {
    match context.intraday_check(scope) {
        Ok(report) => {
            print!("{}", render_intraday_check(&report));
            Ok(())
        }
        Err(error) => {
            eprintln!("{error}");
            eprintln!("本次校验未完成：今天的结论是「未校验」，不是「无触发」。");
            std::process::exit(2);
        }
    }
}

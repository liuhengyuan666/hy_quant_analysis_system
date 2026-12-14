use anyhow::{Context as _, Result};
use app_service::intraday::{render_intraday_check, IntradayCheckReport, NotApplicable};
use app_service::{AppContext, ReportScope};
use std::path::{Path, PathBuf};

/// Intraday discipline check. The only job is to answer "did anything actually
/// trigger".
///
/// The exit status is the contract, because the caller is a scheduler and a
/// scheduler can only react to numbers:
///
/// - `0`  checked, nothing to do
/// - `2`  could not check (feed down, config unreadable) — needs a human
/// - `3`  checked, something triggered — attention
/// - `4`  not applicable (weekend / holiday) — nothing was supposed to happen
///
/// Collapsing 2, 3 and 4 into one non-zero code would teach the scheduler to
/// ignore all three, and that is how a discipline gate turns into decoration.
pub fn handle_intraday_check(
    context: &AppContext,
    scope: ReportScope,
    log_dir: Option<PathBuf>,
) -> Result<()> {
    match context.intraday_check(scope) {
        Ok(report) => {
            let rendered = render_intraday_check(&report);
            print!("{rendered}");
            let (verdict, code) = clean_or_triggered(report.is_clear());
            record(log_dir.as_deref(), scope, verdict, code, &rendered, Some(&report))?;
            if code == 0 {
                Ok(())
            } else {
                std::process::exit(code);
            }
        }
        Err(error) => {
            if error.downcast_ref::<NotApplicable>().is_some() {
                let rendered = format!(
                    "{error}\n本次校验不适用：今天本来就没有盘中结论可做。\n"
                );
                print!("{rendered}");
                record(log_dir.as_deref(), scope, "not-applicable", 4, &rendered, None)?;
                std::process::exit(4);
            }
            let rendered = format!(
                "{error}\n本次校验未完成：今天的结论是「未校验」，不是「无触发」。\n"
            );
            eprint!("{rendered}");
            record(log_dir.as_deref(), scope, "unverified", 2, &rendered, None)?;
            std::process::exit(2);
        }
    }
}

/// The verdict string and the exit code are one fact in two encodings.
///
/// They used to be two independent arguments to `record`, and a triggered run
/// wrote `# result: triggered (exit 0)` in its own header. That header is what
/// the 14:37 phone relay reads to decide how much to forward, so it dutifully
/// sent one line and dropped the hit list. Deriving both from the same boolean
/// is not tidiness — it is the only way they cannot disagree again.
fn clean_or_triggered(clear: bool) -> (&'static str, i32) {
    if clear {
        ("clean", 0)
    } else {
        ("triggered", 3)
    }
}

fn shanghai_stamp() -> (String, String) {
    let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("+08:00");
    let now = chrono::Utc::now().with_timezone(&offset);
    (
        now.format("%Y-%m-%d").to_string(),
        now.format("%Y-%m-%d %H:%M:%S").to_string(),
    )
}

/// Build time of this executable.
///
/// A release binary is only refreshed by `cargo build --release`; `cargo check`
/// leaves it untouched. Recording the build time is what makes a stale binary
/// visible instead of silently grading today with last week's thresholds.
fn binary_built() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
        .map(|time| {
            let offset = chrono::FixedOffset::east_opt(8 * 3600).expect("+08:00");
            chrono::DateTime::<chrono::Utc>::from(time)
                .with_timezone(&offset)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "未知".to_string())
}

/// Write the dated artifact plus `latest.txt`.
///
/// Done from inside the program rather than by the scheduler, so the file is
/// UTF-8 by construction and the first line is exactly the first line.
fn record(
    log_dir: Option<&Path>,
    scope: ReportScope,
    verdict: &str,
    code: i32,
    body: &str,
    report: Option<&IntradayCheckReport>,
) -> Result<()> {
    let Some(dir) = log_dir else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)
        .with_context(|| format!("无法创建日志目录 {}", dir.display()))?;
    let (date, stamp) = shanghai_stamp();
    let scope_text = match scope {
        ReportScope::Global => "global",
        ReportScope::Cn => "cn",
        ReportScope::Hk => "hk",
    };
    let mut header = format!(
        "# intraday-check {stamp}\n# result: {verdict} (exit {code})\n# scope: {scope_text}\n# binary built {}\n",
        binary_built()
    );
    if let Some(report) = report {
        header.push_str(&format!(
            "# checked: {}/{} 只 · 行情时点 {}\n",
            report.positions_checked, report.positions_total, report.quote_as_of
        ));
    }
    std::fs::write(dir.join(format!("{date}.txt")), format!("{header}\n{body}"))?;

    let first_line = body
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("(无输出)");
    std::fs::write(dir.join("latest.txt"), format!("{first_line}\n"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header's `(exit N)` is not decoration: the 14:37 phone relay parses
    /// it to choose between "one line" and "the whole hit list". A triggered
    /// run once recorded `(exit 0)` there, and the relay forwarded a bare
    /// "13 项触发" with nothing to act on.
    #[test]
    fn triggered_artifact_records_exit_3_in_its_header() {
        let (verdict, code) = clean_or_triggered(false);
        assert_eq!((verdict, code), ("triggered", 3));

        let dir = std::env::temp_dir().join(format!("intraday-header-{}", std::process::id()));
        record(
            Some(dir.as_path()),
            ReportScope::Global,
            verdict,
            code,
            "结论行\n明细行\n",
            None,
        )
        .expect("record");

        let artifact = std::fs::read_dir(&dir)
            .expect("dir")
            .filter_map(|entry| entry.ok())
            .find(|entry| entry.file_name() != "latest.txt")
            .expect("dated artifact");
        let text = std::fs::read_to_string(artifact.path()).expect("read");
        assert!(text.contains("# result: triggered (exit 3)"), "{text}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

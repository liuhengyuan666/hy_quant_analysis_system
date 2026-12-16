use anyhow::{Context as _, Result};
use app_service::intraday::{render_intraday_check, IntradayCheckReport, NotApplicable};
use app_service::{AppContext, ReportScope};
use chrono::{DateTime, FixedOffset, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use std::io::Write as _;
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
    let code = perform_check(context, scope, log_dir.as_deref(), true)?;
    if code == 0 {
        Ok(())
    } else {
        std::process::exit(code);
    }
}

/// Run the check once, write the artifact, and *return* the contract code.
///
/// Split out of `handle_intraday_check` so the resident session can reuse the
/// exact same verdict → exit-code mapping without an intermediate process.
/// `echo` is false for the detached session: it has no console to show the
/// text on, and the artifact already carries the whole rendered verdict.
fn perform_check(
    context: &AppContext,
    scope: ReportScope,
    log_dir: Option<&Path>,
    echo: bool,
) -> Result<i32> {
    match context.intraday_check(scope) {
        Ok(report) => {
            let rendered = render_intraday_check(&report);
            if echo {
                print!("{rendered}");
            }
            let (verdict, code) = clean_or_triggered(report.is_clear());
            record(log_dir, scope, verdict, code, &rendered, Some(&report))?;
            Ok(code)
        }
        Err(error) => {
            if error.downcast_ref::<NotApplicable>().is_some() {
                let rendered = format!(
                    "{error}\n本次校验不适用：今天本来就没有盘中结论可做。\n"
                );
                if echo {
                    print!("{rendered}");
                }
                record(log_dir, scope, "not-applicable", 4, &rendered, None)?;
                Ok(4)
            } else {
                let rendered = format!(
                    "{error}\n本次校验未完成：今天的结论是「未校验」，不是「无触发」。\n"
                );
                if echo {
                    eprint!("{rendered}");
                }
                record(log_dir, scope, "unverified", 2, &rendered, None)?;
                Ok(2)
            }
        }
    }
}

/// The trigger time of the resident session must be inside the same window
/// the wrapper enforces; an artifact stamped before 14:20 is refused by the
/// phone relay, so waiting for an out-of-window `--at` would only produce one.
fn parse_at(raw: &str) -> Result<NaiveTime> {
    let raw = raw.trim();
    NaiveTime::parse_from_str(raw, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(raw, "%H:%M"))
        .with_context(|| format!("无法解析 --at {raw:?}（格式 HH:MM 或 HH:MM:SS）"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionPhase {
    /// Before the target instant: sleep until it.
    Wait,
    /// Target reached (or missed but still inside the window): check now.
    Run,
    /// The window is over: leave today's artifact alone.
    MissedWindow,
}

fn session_phase(
    now: DateTime<FixedOffset>,
    target: DateTime<FixedOffset>,
    window_start_minute: u32,
    window_end_minute: u32,
) -> SessionPhase {
    if now < target {
        return SessionPhase::Wait;
    }
    let minute = now.hour() * 60 + now.minute();
    if minute >= window_start_minute && minute <= window_end_minute {
        SessionPhase::Run
    } else {
        SessionPhase::MissedWindow
    }
}

fn verdict_name(code: i32) -> &'static str {
    match code {
        0 => "clean",
        2 => "unverified",
        3 => "triggered",
        4 => "not-applicable",
        _ => "unknown",
    }
}

fn append_session_log(dir: Option<&Path>, line: &str) {
    let Some(dir) = dir else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("session.log"))
    {
        let _ = writeln!(file, "{line}");
    }
}

/// Resident pre-close session: launched at 14:00, sleeps until `--at`
/// (Shanghai, default 14:30), then runs the same read-only check and writes
/// the same dated artifact.
///
/// The timer lives in the program so the 14:00 launcher (a WorkBuddy
/// one-time automation, which must end its turn) does not have to stay alive
/// until 14:30. Sleep is done in short slices and re-reads the wall clock, so
/// a suspend that overshoots the target either runs late inside the window or
/// records `missed-window` without touching a prior artifact.
pub fn handle_intraday_session(
    context: &AppContext,
    scope: ReportScope,
    at: &str,
    log_dir: Option<PathBuf>,
    window_start_minute: u32,
    window_end_minute: u32,
) -> Result<()> {
    let offset = shanghai_offset();
    let now = Utc::now().with_timezone(&offset);
    let today = now.date_naive();
    let target_time = parse_at(at)?;
    let target_minute = target_time.hour() * 60 + target_time.minute();
    if window_start_minute > window_end_minute
        || target_minute < window_start_minute
        || target_minute > window_end_minute
    {
        anyhow::bail!(
            "--at {at} 不在校验窗口内（{window_start_minute}..={window_end_minute} 分钟），拒绝启动"
        );
    }
    let target = offset
        .from_local_datetime(&NaiveDateTime::new(today, target_time))
        .single()
        .context("无法解析目标时点")?;
    let dir = log_dir.as_deref();
    let stamp = |dt: DateTime<FixedOffset>| dt.format("%Y-%m-%d %H:%M:%S").to_string();

    // A non-trading day has nothing to wait for. Produce the same
    // not-applicable artifact an immediate check would, then leave.
    if !context
        .calendar
        .is_trading_day(&core_domain::Market::Cn, today)
    {
        append_session_log(
            dir,
            &format!(
                "{} | not-applicable | {} is not a CN trading day, not waiting",
                stamp(now),
                today
            ),
        );
        let code = perform_check(context, scope, dir, false)?;
        append_session_log(
            dir,
            &format!(
                "{} | done | code={code} verdict={}",
                stamp(Utc::now().with_timezone(&offset)),
                verdict_name(code)
            ),
        );
        return exit_with(code);
    }

    match session_phase(now, target, window_start_minute, window_end_minute) {
        SessionPhase::MissedWindow => {
            append_session_log(
                dir,
                &format!(
                    "{} | missed-window | started at {} past window {:02}:{:02}-{:02}:{:02}; artifact left untouched",
                    stamp(now),
                    stamp(now),
                    window_start_minute / 60,
                    window_start_minute % 60,
                    window_end_minute / 60,
                    window_end_minute % 60
                ),
            );
            return Ok(());
        }
        SessionPhase::Wait => {
            append_session_log(
                dir,
                &format!(
                    "{} | armed | pid={} target={} scope={} window={:02}:{:02}-{:02}:{:02}",
                    stamp(now),
                    std::process::id(),
                    stamp(target),
                    scope_text(scope),
                    window_start_minute / 60,
                    window_start_minute % 60,
                    window_end_minute / 60,
                    window_end_minute % 60
                ),
            );
            loop {
                let current = Utc::now().with_timezone(&offset);
                if current >= target {
                    break;
                }
                let remaining = target - current;
                let slice = remaining
                    .min(chrono::Duration::seconds(15))
                    .to_std()
                    .unwrap_or(std::time::Duration::from_secs(1));
                std::thread::sleep(slice);
            }
        }
        SessionPhase::Run => {}
    }

    let fired_at = Utc::now().with_timezone(&offset);
    // A suspend can carry the process past the window without ever observing
    // the target; re-check before touching today's artifact.
    if session_phase(fired_at, target, window_start_minute, window_end_minute)
        == SessionPhase::MissedWindow
    {
        append_session_log(
            dir,
            &format!(
                "{} | missed-window | woke past window after target {}; artifact left untouched",
                stamp(fired_at),
                stamp(target)
            ),
        );
        return Ok(());
    }
    append_session_log(
        dir,
        &format!(
            "{} | fire | target={} late_ms={}",
            stamp(fired_at),
            stamp(target),
            (fired_at - target).num_milliseconds().max(0)
        ),
    );

    let code = match perform_check(context, scope, dir, false) {
        Ok(code) => code,
        Err(error) => {
            append_session_log(
                dir,
                &format!("{} | error | {error:#}", stamp(Utc::now().with_timezone(&offset))),
            );
            return Err(error);
        }
    };
    append_session_log(
        dir,
        &format!(
            "{} | done | code={code} verdict={}",
            stamp(Utc::now().with_timezone(&offset)),
            verdict_name(code)
        ),
    );
    exit_with(code)
}

fn exit_with(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        std::process::exit(code);
    }
}

fn shanghai_offset() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).expect("+08:00")
}

fn scope_text(scope: ReportScope) -> &'static str {
    match scope {
        ReportScope::Global => "global",
        ReportScope::Cn => "cn",
        ReportScope::Hk => "hk",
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
    let mut header = format!(
        "# intraday-check {stamp}\n# result: {verdict} (exit {code})\n# scope: {}\n# binary built {}\n",
        scope_text(scope),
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

    #[test]
    fn parse_at_accepts_minutes_and_seconds_and_rejects_garbage() {
        assert_eq!(
            parse_at("14:30").unwrap(),
            NaiveTime::from_hms_opt(14, 30, 0).unwrap()
        );
        assert_eq!(
            parse_at(" 14:30:05 ").unwrap(),
            NaiveTime::from_hms_opt(14, 30, 5).unwrap()
        );
        assert!(parse_at("25:00").is_err());
        assert!(parse_at("").is_err());
    }

    #[test]
    fn session_waits_then_runs_inside_window_and_skips_after_it() {
        let offset = shanghai_offset();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
        let at = |h: u32, m: u32| {
            offset
                .from_local_datetime(&NaiveDateTime::new(
                    today,
                    NaiveTime::from_hms_opt(h, m, 0).unwrap(),
                ))
                .unwrap()
        };
        let target = at(14, 30);
        assert_eq!(
            session_phase(at(14, 0), target, 860, 905),
            SessionPhase::Wait
        );
        assert_eq!(
            session_phase(at(14, 30), target, 860, 905),
            SessionPhase::Run
        );
        // A late start inside the window still runs: a 14:32 snapshot is usable.
        assert_eq!(
            session_phase(at(14, 34), target, 860, 905),
            SessionPhase::Run
        );
        // Woke after the window: never stamp a verdict that is no longer actionable.
        assert_eq!(
            session_phase(at(15, 6), target, 860, 905),
            SessionPhase::MissedWindow
        );
    }
}

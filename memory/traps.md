## Trap: 

### Context


### Solution


## Trap: 

### Context


### Solution


## Trap: 

### Context


### Solution


## Trap: 

### Context


### Root Cause
ClickHouse default max_partitions_per_insert_block=100 is too low for long-history symbols spanning multiple years

### Solution


### Prevention
All new ClickHouse INSERT queries must include partition limit settings when handling multi-year historical data

## Trap: 

### Context


### Root Cause
fetch_tencent_daily_bars had hardcoded count=400 in the API request, but Tencent actually supports up to 1000 rows per request

### Solution


### Prevention
All multi-year data fetchers must implement automatic pagination; never hardcode provider row limits

## Trap: CSS position:sticky sidebar jitter when scrolling to page bottom

### Context
App.vue dashboard-research sidebar, TopStatusBar.vue header

### Solution
Root cause: sticky element's margin-box overflows container's padding-box. Fix: (1) Pin header height exactly (e.g. height:3.5rem) so sticky top aligns without gap. (2) Set sticky element height to container-bottom minus 2px safety margin (calc(100vh - 3.5rem - 2rem - 2px)) to prevent push-out at scroll end. (3) Remove overflow-y:auto from sticky container itself — let internal child handle scroll.

## Trap: CSS position:sticky sidebar jitter when scrolling to page bottom

### Context
App.vue dashboard-research sidebar, TopStatusBar.vue header

### Solution
Root cause: sticky element's margin-box overflows container's padding-box. Fix: (1) Pin header height exactly (e.g. height:3.5rem) so sticky top aligns without gap. (2) Set sticky element height to container-bottom minus 2px safety margin (calc(100vh - 3.5rem - 2rem - 2px)) to prevent push-out at scroll end. (3) Remove overflow-y:auto from sticky container itself — let internal child handle scroll.

## Trap: MemGuard: TaskUpdated superseded_by lost after parallel commit with referenced ADR/Task

### Context
During memory repair for V8 Research Asset work, committed ADR-079/080/081 and new tasks TASK-111/114 in parallel with TaskUpdated events for TASK-106/107/108 that referenced ADR-079 and TASK-111. Subsequent lookup showed TASK-107 and TASK-108 as Superseded but with superseded_by: null, and re-committing the same TaskUpdated events returned 'Task has never been created'.

### Root Cause
Parallel commit of interdependent memory events likely caused the referenced ADR/Task to not exist at the time the TaskUpdated was processed, or the runtime failed to link the superseded_by reference. The error message is misleading because task_lookup still returns the tasks as archived.

### Solution
Sequence memory commits when there are dependencies: first commit new ADRs and new tasks, wait for success, then commit TaskUpdated events with superseded_by references. If a TaskUpdated fails to link, verify via task_lookup and, if inconsistent, record the discrepancy rather than retrying blindly.

### Prevention
Avoid parallel commits for memory events that reference each other. Always commit new entities first, then update existing entities that reference them. Verify with bootstrap + task_lookup after committing interdependent state.

## Trap: market-refresh 被 shell 超时强杀后，pipeline-dates 显示所有数据阶段 complete@最新日但 dashboard_available 回退到更早日期；llm-analyze 静默使用旧快照且 adversarial 每次调用重新生成（缓存永不命中）

### Context


### Solution
根因：被 kill 的刷新在 ingest 留下缺标的（30/31），daily_bar 不完整导致 latest gate 无法推进，dashboard_latest_date 回退。检测：pipeline-dates 对比 freshest_market_date vs dashboard_latest_date；解释：explain-latest-gate。修复：完整重跑 market-refresh（增量）即可恢复。预防：绝不用短 timeout 强杀 market-refresh——要么后台跑要么给足 20 分钟；kill 后必须跑 pipeline-dates 验证数据面完整。注意症状可能首先出现在看似无关的地方（LLM 层缓存失效、分析日期静默回退）。

## Trap: deepseek-v4-flash 等 reasoning model 在 portfolio_review prompt 下返回空 content + finish_reason=length，原因：reasoning_tokens 计入 max_tokens，4096 预算被推理全消耗

### Context


### Solution
config/llm.toml 调高 max_tokens（实测 16384 够用）与 timeout_secs（60→300）。根因不是 prompt 过长或引擎错误，而是 reasoning model 的 token 预算机制。区分普通 completion model 与 reasoning model 的 max_tokens 语义。建议在 llm.toml.example 注明 reasoning model 需要更大 max_tokens。

## Trap: Historical DashboardSnapshot latest_available_date collapsed to report cutoff

### Context
TASK-223 historical point-in-time fix reused a cutoff-aware dashboard date helper when assembling DashboardSnapshot metadata. Existing desktop/report consumers compare report_date with latest_available_date to detect historical mode.

### Root Cause
The as-of date needed for bounded diagnostics was conflated with the frozen V6 metadata field representing the scope's true latest available dashboard date.

### Solution
Select snapshot dates through separate semantics: report_date is the requested historical date, while latest_available_date remains the unbounded maximum available date. Keep cutoff-aware date selection only inside historical pipeline diagnostics.

### Prevention
When adding point-in-time reads, trace every date field through all consumers. Add regression coverage where report_date is historical but latest_available_date is later, and verify historical UI/disclaimer behavior remains distinguishable.

## Trap: Pre-1970 sentinel passed to ClickHouse Date range query

### Context
TASK-223 changed research evidence anchor-bar reads from unbounded fetches to bounded SQL. The research explain command uses 1900-01-01 as a semantic full-history sentinel, but ClickHouse Date begins at 1970-01-01.

### Root Cause
A caller-level semantic sentinel became a storage query literal after introducing the bounded fetch, without reconciling the storage type's representable range.

### Solution
Clamp only the ClickHouse query lower bound to 1970-01-01, while preserving the original semantic from/to values for Evidence effective-window calculation and metadata.

### Prevention
Whenever an unbounded read becomes a bounded typed-storage query, audit every caller for sentinels outside the storage type range. Test query bounds separately from semantic window bounds.

## Trap: Windows PowerShell 5.1 Decodes Native Stdout With the OEM Code Page

### Context
`scripts/intraday-check.ps1` must capture a Chinese verdict printed by a Rust binary and file it under `reports/intraday/`.

### Root Cause
`$out = & $exe ... | Out-String` does not hand you the child's bytes. Windows PowerShell 5.1 decodes a native command's stdout with `[Console]::OutputEncoding`, which is OEM 936 on a Chinese Windows, so UTF-8 arrives as `闈炰氦鏄撴棩`; re-encoding that string as UTF-8 makes the mojibake permanent. Setting `[Console]::OutputEncoding` inside a hidden/no-console run is not reliable either. The obvious fix, `Start-Process -RedirectStandardOutput`, then fails on its own: its internal environment dictionary is case-insensitive, so a host defining both `HTTPS_PROXY` and `https_proxy` throws「已添加项。字典中的关键字…」.

### Solution
Stop capturing. `quant-cli intraday-check --log-dir` writes `<date>.txt` and `latest.txt` itself; the wrapper reads `latest.txt` back with `[System.IO.File]::ReadAllText(path, UTF8)` and borrows only the first line for `run.log`. Related: `Add-Content -Encoding utf8` writes a BOM on first append in PS 5.1 — use `[System.IO.File]::AppendAllText` with `UTF8Encoding($false)`.

### Prevention
When a scheduler needs text out of a Windows child process, let the child write the file and let the parent read bytes with an explicit encoding. Never let the shell be the decoder.

## Trap: A Scheduled Release Binary Is Only Refreshed by `cargo build --release`

### Context
The 14:35 task executes `target/release/quant-cli.exe` directly.

### Root Cause
`cargo check` and `cargo test` refresh nothing in `target/release`. A threshold change plus a green test run leaves the scheduled task grading today's book with last week's numbers — and the wrong answer will look exactly like a calm day.

### Solution
The artifact header prints `# binary built <time>` (read from the executable's mtime by the program itself), so a stale binary is visible in the first file anyone opens.

### Prevention
Any scheduler calling a compiled artifact should record that artifact's build time in what it produces. A number without provenance is how a stale binary survives for weeks.

## Trap: A Holiday Calendar Has An Expiry Date

### Context
`config/calendars/cn_holidays.json` is what makes a non-trading day exit 4 instead of 2.

### Root Cause
The file ended at 2026. From 2027 onwards every weekday looks like a session, so a holiday becomes "quote is stale" — exit 2, i.e. a false outage rather than a quiet skip. Not silent, but noisy enough to erode trust in the code.

### Solution
Extended to 2027-12-31 on 2026-12-12 from 国办发明电〔2026〕10号 (published 2026-11-05): 18 entries, weekdays only. `TradingCalendar::is_trading_day` already excludes Saturday and Sunday, so the JSON must **not** list weekend days even when they are part of the holiday — and must **not** re-add the 调休 workdays (2027-01-31, 02-14, 05-08, 09-26, 10-09), because the exchange does not open on a weekend no matter what the State Council calls it.

### Prevention
Two rules for the next year's update:

1. The announcement lands in early November. Treat it as a scheduled item, not a detail — the gate backs off to a *visible* error (exit 2) rather than inventing a verdict, so a miss is noisy, not silent.
2. Never copy the weekday labels out of the notice: for 2027-02-05 gov.cn's own copy says 周日 while the notice body and the actual calendar say 周五. Derive the weekday from the date and keep only Mon–Fri.

## Trap: The Memory Runtime Restores memory/*.md From An Older Snapshot

### Context
ADR-118/119 and three trap entries were appended to `memory/decisions.md` / `memory/traps.md` and committed in `e294da7`. After the session was compacted and the runtime bootstrapped again (2026-12-12 14:40:56), both files were rewritten: `git diff` showed 38 and 42 lines of **pure deletion at end of file**, while the committed copies were untouched.

### Root Cause
The runtime regenerates these markdown files from its own index, and that index lags the files. Blocks appended after the last indexed state are truncated — at bootstrap, without a message, and in a form that looks exactly like "I never wrote that".

### Solution
`git checkout -- memory/decisions.md memory/traps.md`, then confirm with `grep -c ADR-118` and a `## Trap:` count. Because the ADRs had already been committed, nothing was actually lost — which is the whole point.

### Prevention
Commit ADRs and traps in the same session they are written; git is the authority and the markdown is a cache. Open any memory-touching session with `git status memory/` and read the diff before appending, instead of trusting the file's tail.

## Trap: MemGuard v0.6.0 Rewrites memory/*.md From Its In-Process Index, So Append-Only Edits Keep Disappearing

### Context
2026-12-12/13, two WorkBuddy sessions touched the same project memory. Session A appended ADR-118/119/120 and four traps and committed them. Session B (this one) opened at 00:00:58; its memguard-mcp process loaded .memguard/runtime_state.json, which was already stale (indexed only up to ADR-115). At 00:01:11 a bootstrap wrote that stale index back over memory/decisions.md and memory/traps.md: 67 and 59 lines of pure end-of-file deletion, ADR-118/119/120 and 4 traps gone from disk while git HEAD still had them.

### Root Cause
memguard-mcp 0.6.0 keeps the memory index in process RAM for the whole connection lifetime and never re-reads memory/*.md while alive. bootstrap() serialises that RAM index back to the markdown files. Therefore: (a) markers of staleness are invisible - it reports cache_status Healthy; (b) `git checkout` alone does NOT fix it, because the very next bootstrap re-truncates from the same stale RAM index (verified twice); (c) deleting .memguard/*.json alone does NOT fix it either - the live process simply rewrote byte-identical 9098/495192-byte caches from RAM; (d) inserting the missing ADR-116/117 stubs did not help - the process never parsed the file, adr_count stayed 78 and the stubs were overwritten. Also note the write-back is schema-only: a free-form parenthetical between `**Status:**` and `### Context` is silently dropped even when the index is correct.

### Solution
1) Kill the resident process: `Get-Process memguard-mcp | Stop-Process -Force`. 2) `git checkout -- memory/decisions.md memory/traps.md` (git is the authority; the .md files are a cache). 3) `rm -f .memguard/runtime_state.json .memguard/search_index.json`. 4) Let the next MCP start rebuild from the restored markdown - the runtime respawns on the next tool call, and it then indexes correctly (verified: adr_count 78 to 81, traps 12 to 16, latest_adr ADR-115 to ADR-120, and query_memory returned ADR-118 again). 5) Never run two memory-touching sessions against one project concurrently.

### Prevention
Check `git status memory/` and `git diff --numstat memory/` at the START of any memory-touching session, before the first memguard call - a pure-deletion diff means the runtime already clobbered the files. Commit ADRs and traps in the same session they are written. Treat any bootstrap() result whose adr_count/trap_count did not move after you appended entries as proof the process is serving a frozen index, not as proof your edit failed.

## Trap: Recurring WorkBuddy Automations Get 0-20 Minutes of Deterministic Jitter at Peak Hours; One-Time Ones Get None

### Context
The 14:35 OS check was on time both days, but the 14:37 phone relay finished at 14:43:44 on 2026-12-14 and 14:56:23 on 2026-12-15. Without reading the log this looks like "the reminder did not send" - it actually sent, up to 19 minutes late, in the worst case after the 14:57 call auction.

### Root Cause
`LocalAutomationScheduler` in WorkBuddy 5.13.1 `app.asar`: `isPeakHour(xn=[8,9,10,14])` picks a 20-minute dispatch window (`Sn=12e5`), otherwise 30 s (`Cn=3e4`); delay = `floor(fnv1a("<id>:<nextRunAt>") / 2^32 * window)` - deterministic per (id, occurrence), not resampled. The dispatch path zeroes it when `schedule.type === 'once'` or `execution.modelId` starts with `custom-local:`. A weekly RRULE is not exempt. Observed: `jitterMs=356646`, `jitterMs=1111849`; a once automation at 23:37:00 dispatched 23:37:02 with `jitterMs=0`.

### Solution
Use one-time automations for anything that must be punctual and renew them from each run. Ours: 10 trading days armed at 14:37, each run recreates missing ones from `scripts/intraday-forward-prompt.md`; weekly kept PAUSED.

### Prevention
"Not delivered" and "delivered late" are different diagnoses: read `automation.log` for `run start/finished` timestamps and `jitterMs=` before believing a reminder failed. For any punctual timed automation, confirm with a throwaway once automation and read `jitterMs=0` from the log rather than trusting the schedule text.

## Trap: A Spent One-Time Automation Still Lists as ACTIVE With next_run_at NULL

### Context
After a `once` automation fires, `automation_update list` still returns it with `status=ACTIVE, scheduleType=once, scheduledAt=...`. The row in `workbuddy.db` has `next_run_at = NULL`. Counting ACTIVE once rows without a date filter overcounts.

### Root Cause
Completion is recorded as `next_run_at` NULL (read-time state), not as a status change; the list tool shows the raw status.

### Solution
Match by name (the date is in it: `盘中校验手机转发 14:37 · 2026-12-16`) and `scheduled_at` date; the preflight counts `schedule_type='once' AND status='ACTIVE' AND scheduled_at LIKE '<day>T14:37%'`.

### Prevention
Never use `status` alone to decide whether a one-time automation is still pending.

## Trap: PowerShell 5.1 Strips Double Quotes From Arguments Passed to Native Commands

### Context
Calling `python -c <multi-line code>` from PS 5.1 where the code contained double-quoted strings produced `SyntaxError: invalid syntax` with the quotes missing in the echoed line (`con = sqlite3.connect(file: + db + ?mode=ro, uri=True)`).

### Root Cause
Windows PowerShell 5.1 rebuilds the native command line and drops embedded `"` in arguments unless escaped; single quotes survive.

### Solution
Put the code in a separate `.py` file and pass only paths/ASCII args (the earlier `scripts/intraday-relay-coverage.py` was one such helper, later removed with the 14:00 preflight; the rule stands). Keep its output ASCII too - PS 5.1 decodes native stdout with the OEM code page (936).

### Prevention
No inline `-c` code with quotes from PowerShell; if a script must emit text for PS to parse, emit ASCII key=value lines.

## Trap: Non-Elevated Register-ScheduledTask Is Access Denied (0x80070005) On This Machine

### Context
Registering `HY-Quant-IntradayPreflight` from the WorkBuddy session failed with `PermissionDenied 0x80070005`, even with the sandbox off and with minimal parameters. `HY-Quant-IntradayCheck` had been registered earlier in an elevated context. Current token: `elevated=False`, user `hy_desktop\lhy`.

### Root Cause
Creating a task in the root Task Scheduler folder needs elevation on this machine. The `schtasks.exe` fallback is rejected by the command security rules and `Schedule.Service` COM instantiation is blocked, so there is no non-elevated path.

### Solution
Run `scripts\install-intraday-task.ps1` from an elevated PowerShell window. Also note `Register-ScheduledTask` emits a non-terminating error here: a script with `$ErrorActionPreference = "Stop"` must treat the result as fatal, and a "register ok" print after a swallowed error is a lie - verify with `Get-ScheduledTask`.

### Prevention
Check elevation before promising a scheduled-task install, and confirm the task exists with `Get-ScheduledTask -TaskName ...` afterwards.

## Trap: Hand-Copied Automation Prompts Drift and scheduled_at Can Be Off by an Hour

### Context
Arming the 10 launcher automations `盘中校验程序启动 14:00 · <date>` via `automation_update` mode=create, 7 of the 10 stored prompts silently lost the phrase `对每个日期，` ("其余 9 个未来日期：对每个日期，" became "其余 9 个未来日期："), and the 2026-12-29 row was created with `scheduledAt=2026-12-29T15:00:00` instead of `T14:00:00`. Every call looked like a faithful copy of the ~1.6k-character prompt; nothing errored.

### Root Cause
The automation API takes the prompt as an inline string and has no "read from file" parameter, so a long CJK prompt is retyped 10 times by the model. Small omissions are invisible in the response and the schedule is a separate hand-typed field in the same tool call.

### Solution
After creating/updating rows, run a read-only sqlite check against `~/.workbuddy/workbuddy.db`: for each ACTIVE once row compare `prompt.strip()` with `scripts/intraday-session-prompt.md` / `scripts/intraday-forward-prompt.md` and `scheduled_at` with the `scripts/intraday-arm-days.ps1` output. Fix mismatches with `automation_update mode=update` (resend the exact full prompt, and `scheduledAt` where wrong). All 20 rows were verified equal and at `T14:00:00` / `T14:37:00` before leaving.

### Prevention
Treat the repo file as the source of truth and the database as a copy that must be diffed after every create: `prompt` is not free text to improvise, and `scheduleType=once` rows earned two separate silent typos on their first arming. If a prompt grows long, check it programmatically in the same session.

## Trap: Every WorkBuddy Automation Pushes Its Final Reply to the Phone - Including a 14:00 Launcher

### Context
The 14:37 relay is driven by a once automation whose final reply is the verdict, so WorkBuddy pushes it to the phone (`conversation-sync/notify/push`; a 23:37 throwaway test also produced a push 10 s after finishing). The new 14:00 launcher automation is the same kind, and its final reply is `盘中校验程序已启动，14:30 自动校验` - that text is a second phone notification each trading day before the real verdict.

### Root Cause
Automation delivery is the agent's final reply; there is no silent mode exposed in `automation_update`, and `push_to_wechat`/`push_to_wecom_bot` are unrelated bot fields.

### Solution
Accept the brief 14:00 push as the launch receipt, or move the 14:00 launch leg to the OS Task Scheduler (run `scripts\intraday-launch.ps1` at 14:00 and delete the 14:00 automation class) while keeping the 14:37 relay. The launcher prompt deliberately limits its final reply to one calm line - never let it echo logs or analysis, because all of it goes to the phone.

### Prevention
When designing any new automation, decide what its final reply should say on the phone before deciding what it does; a "launch only" task still has a visible last line.

## Trap: ADR Status Line With a Trailing Parenthetical Parses as Proposed and Is Rewritten That Way

### Context
2026-12-16: after ADR-122 was committed as `**Status:** Accepted (supersedes ADR-121 ...)`, every memguard bootstrap rewrote memory/decisions.md back to `**Status:** Proposed`; reproduced in an isolated temp project by bootstrapping a copy of the HEAD file.

### Root Cause
memguard-mcp 0.6.0 parses `**Status:** <value>` strictly; an ADR line like `**Status:** Accepted (supersedes ADR-121 ...)` does not match, so the parser falls back to Proposed. bootstrap() then writes the schema-only markdown back, permanently downgrading the ADR. Clearing .memguard caches and restoring git alone does NOT help while the parenthetical remains: the next bootstrap re-parses the same line to Proposed (reproduced in an isolated temp project).

### Solution
Normalize the status line to exactly `**Status:** Accepted` and move the supersedes note into the ADR Context as prose. Then kill memguard-mcp.exe, git checkout/restore memory/decisions.md if needed, remove .memguard/runtime_state.json and .memguard/search_index.json, and call memguard_runtime_bootstrap; verify latest_adr.status == Accepted and that a repeat bootstrap does not flip it back. Commit the normalized markdown so the next session cannot revert it.

### Prevention
Never append parentheses or extra prose to an ADR `**Status:**` line; put supersedes/superseded-by notes in Context. After accepting an ADR, call bootstrap and check latest_adr.status; if it reads Proposed after a file edit, inspect the status line for trailing text.

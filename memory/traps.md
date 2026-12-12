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

## Trap: Degrading an Intraday Quote to 0% Turns a Broken Feed into "No Trigger"

### Context
The 14:30 checker exists to answer "is anything triggered right now". Its caller is the user's own impatience, not a pipeline that can retry later.

### Root Cause
Every other consumer in this repo treats a partial or failed quote response as "nothing to say" (empty map, neutral 0%). Reusing that convention here would make an outage indistinguishable from a calm day: the single worst outcome for a discipline tool, because it silently grants permission to trade.

### Solution
`execution_engine::live_quotes` returns an explicit `missing` list, refuses symbols whose price is 0 (suspended / not opened), normalises the venue timestamp (`20261211161409` and `2026/12/11 16:08:58`) into a real session date, and the caller aborts with exit code 2 and the text "今天的结论是未校验，不是无触发" when the session date is not today.

### Prevention
When a new tool's job is to *permit* or *forbid* an action, never let its data layer borrow a convention designed for best-effort reporting. Test the failure path (missing symbol, stale session date, suspended price) as a first-class assertion, not as an afterthought.

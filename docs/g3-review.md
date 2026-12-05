# G3 开发评审：状态门语义统一

- **日期**：2026-12-05
- **范围**：消除「回测 ≠ 生产」——把状态门映射收敛为单一真相源，并让实盘建议层与回测共用同一套开仓规则
- **状态**：代码完成、测试全绿、未提交，等确认

---

## 1. 问题（为什么要做）

开发前，同一组数字存在于三处，且语义不同：

| 位置 | 内容 | 语义 |
|---|---|---|
| `backtest-engine::state_limits` | 0/1/2/3 只 + 0/20/60/100/30% | 只限制**新开仓名额**与买入预算，**从不因降档卖出已有持仓** |
| `core_domain::StrategyState::recommended_position_pct` | 0/20/60/100/30 | 报告展示用的目标仓位 |
| `app-service::analyze_preclose` | `NoTrade` 直接返回空 | 二元清仓式硬门，且完全忽略其余四档 |

结果：245 次回测全部 `use_strategy_state=false`（无门），而每日建议走强门；且实盘比回测更抖。这就是"评分记在 A 策略、每天跟 B 策略"的根因。

---

## 2. 改动

### 2.1 新增单一真相源

`crates/core-domain/src/state_policy.rs`（新文件，218 行）

```rust
pub struct StateLimits { pub max_holdings: usize, pub exposure: f64 }
pub enum GateProfile { NoGate, Weak, Strong }
pub struct StatePolicy { profile: GateProfile }
impl StatePolicy {
    pub fn limits(self, state: &StrategyState, configured_max: usize) -> StateLimits
    pub fn exposure_pct(self, state: &StrategyState) -> f64
}
impl Default for StatePolicy { /* Weak (T2) */ }
```

三档数值（`configured_max` 始终是上界）：

| 状态 | T1 无门 | **T2 弱门（默认）** | T3 强门（历史） |
|---|---|---|---|
| NoTrade | 3 只 / 100% | **1 只 / 25%** | 0 只 / 0% |
| LeftProbe | 3 / 100% | **2 / 50%** | 1 / 20% |
| ConfirmAdd | 3 / 100% | **3 / 85%** | 2 / 60% |
| FullTrend | 3 / 100% | **3 / 100%** | 3 / 100% |
| DeRisk | 3 / 100% | **2 / 55%** | 1 / 30% |

放 `core-domain` 的理由：`StrategyState` 已在此，`PortfolioConfig` 也有先例；模块头注释明确声明"这是执行参数，不是市场状态抽象、不是评分指标，ADR-105 不适用"。

### 2.2 三处调用点收敛

| 文件 | 改动 |
|---|---|
| `crates/backtest-engine/src/lib.rs` | `BacktestConfig` 增加 `state_policy`（`#[serde(default)]`，旧 JSON 兼容）；删除 `state_limits()`；改为 `config.state_policy.limits(...)`；抽出 `planned_entry_slots()`；`format_config_summary` 追加 `state_policy=...` |
| `crates/core-domain/src/lib.rs` | `recommended_position_pct()` 改为委托 `StatePolicy::default().exposure_pct()`，不再硬编码 |
| `crates/app-service/src/lib.rs` | `analyze_preclose` 删除 `NoTrade → 返回空`；改为按 `final_score` 排序后 `truncate(limits.max_holdings)`；`run_backtest` 增加 `state_policy` 参数 |
| `apps/cli/src/main.rs`、`commands/backtest.rs` | 新增 `--state-policy t1|t2|t3`（默认 `t2`） |

### 2.3 你特别要求核对的那条语义

**"状态降档时对已有持仓的处置"** —— 已固定为：**降档只减少新开仓名额，不卖出任何已有持仓；退出仅由该标的自身的 `Reduce`/`Sell` 信号触发。**

- 回测：`slots = planned_entry_slots(max_holdings, positions.len(), drawdown_triggered)`，卖出分支只看 `exit_signal(signal_label)`，与 state 无关。
- 实盘：`analyze_preclose` 只产出候选，不持有仓、不卖出，因此天然不会因降档而清仓；降档仅影响候选数量。
- 这解释了为什么回测持仓中位数是 76–81 天，而不是状态切换的 3.9 天。

---

## 3. 等价性证据（重构前后逐位一致）

用重构后的代码重跑三档（`--use-state-sizing`，CN）：

| 档 | 重构前 run | 重构后 run | CAGR | MaxDD | Sharpe | 交易 |
|---|---|---|---|---|---|---|
| T2 | `bt-20261204194414` | `bt-20261205032314` | 0.08916800709242967 | 0.2751439459736006 | 0.5797001639451737 | 173 |
| T3 | `bt-20261204194234` | `bt-20261205032344` | 0.05759076624848336 | 0.2751439459736006 | 0.41188711775399506 | 164 |
| T1 | `bt-20261204163745` | `bt-20261205032423` | 0.08205034872983608 | 0.2751818733685012 | 0.5143364590573576 | 189 |

**三档的 CAGR / MaxDD / Sharpe / 交易笔数全部逐位相同**，证明重构是纯语义收敛、零行为漂移。

`config_summary` 现在可区分档位：

```
bt-20261205032314  ... use_strategy_state=true, state_policy=t2-weak,  drawdown_limit_pct=none
bt-20261205032344  ... use_strategy_state=true, state_policy=t3-strong, drawdown_limit_pct=none
bt-20261205032423  ... use_strategy_state=true, state_policy=t1-no-gate, drawdown_limit_pct=none
```

> 这一条本身修掉了一个观测缺陷：此前 245 条 run 的 `config_summary` 完全相同，无法分辨用了哪档门。

---

## 4. 测试

- `cargo test --workspace`：**452 passed / 0 failed**（G3 前为 440）
- 新增 12 个测试：
  - `core-domain::state_policy`：默认档、三档数值、`configured_max` 上界、名称往返、百分比换算（7 个）
  - `backtest-engine::g3_policy_tests`：默认档、`config_summary` 暴露档位、无门时保持旧格式、**降档不liquidate**、回撤触发只挡新开仓（5 个）

---

## 5. 风险与需要你知道的副作用

1. **`recommended_position_pct()` 返回值变了**：由 0/20/60/100/30 变为 25/50/85/100/55。新计算出的 `strategy_state` 行会写入新值，而 **2026-12-04 及之前的历史行仍是旧值**。在 L0.1（append-only + 版本化）完成前，查询会看到新旧混杂——这是预期的中间态，不做掩盖。
2. **实盘 `analyze_preclose` 行为变了**：`NO_TRADE` 不再返回空，而是返回 1 只评分最高的候选（25% 目标仓位）。未做运行时验证（需要行情时段与网络），目前只有编译级与单元级保证。
3. **默认档是 T2**（按你的决定）。若某天要退回 T3，回测可用 `--state-policy t3`；实盘暂未暴露开关，后续可在 `AppContext` 配置或 `config/` 中加。
4. **`.memguard/search_index.json` 显示被修改**：MemGuard 工具自动写入，非本次代码改动，提交时应排除。
5. **实盘名额仍写死 3**：`analyze_preclose` 用 `const LIVE_MAX_HOLDINGS: usize = 3`，与回测默认 `max_holdings=3` 一致。若将来用 `--max-holdings 5` 跑回测，两者会再次分叉。属已知残差，建议在 L0.1 之后把该值纳入同一份配置。
6. 未做：按 scope 分档配置（按你的要求，暂不精调）、L0.1 append-only、L0.4/L0.5、L4。

---

## 6. 建议的提交拆分（等确认）

```
1) fix(tests): align execution-replay with ADR-104 decision names
   - builder.rs 补 consensus
   - MockOutcomeResolver / 断言 BuyNow→Increase, Wait→Maintain

2) refactor(state-policy): single source of truth for gate semantics
   - core-domain::state_policy (T1/T2/T3)
   - backtest-engine 删除 state_limits，config_summary 暴露档位
   - analyze_preclose 改为 policy cap，不再清仓式返回空
   - StrategyState::recommended_position_pct 委托 policy
   - CLI --state-policy，默认 t2
```

回滚方式：删除 `state_policy.rs`、`git checkout` 上述 5 个文件即可，无数据迁移。

---

## 7. 下一步

1. 你确认本 review → 按上面两笔拆分提交（或按你的偏好合并）。
2. 进入 L0.1：三张核心表 append-only + `computed_at`/`version`，解决历史被覆写（也是本次 `recommended_position_pct` 新旧混杂的根治手段）。
3. L0.4/L0.5 → L4。
